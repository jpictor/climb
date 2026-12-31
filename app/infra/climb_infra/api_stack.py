"""
API and processing: HTTP API (Cognito JWT authorizer) -> API Lambda, and
S3 "Object Created" events (via EventBridge) -> processor Lambda. Also the
re-analysis function and the deploy step that starts it, the API's access
log, browser error reports (a public POST that only logs), and the email
alarms.

The Lambda code is a prebuilt directory (app/build/lambda, from
app/scripts/build_lambda.sh): no Docker needed.
"""

import importlib.util
import json
import sys
from pathlib import Path

from aws_cdk import CfnOutput, Duration, RemovalPolicy, Stack
from aws_cdk import aws_apigatewayv2 as apigw
from aws_cdk import aws_apigatewayv2_authorizers as authorizers
from aws_cdk import aws_apigatewayv2_integrations as integrations
from aws_cdk import aws_cloudwatch as cloudwatch
from aws_cdk import aws_cloudwatch_actions as cw_actions
from aws_cdk import aws_events as events
from aws_cdk import aws_events_targets as targets
from aws_cdk import aws_iam as iam
from aws_cdk import aws_lambda as lambda_
from aws_cdk import aws_lambda_destinations as destinations
from aws_cdk import aws_logs as logs
from aws_cdk import aws_sns as sns
from aws_cdk import aws_sns_subscriptions as subs
from aws_cdk import aws_sqs as sqs
from aws_cdk import custom_resources as cr
from constructs import Construct

from .auth_stack import ClimbAuthStack
from .config import ClimbConfig
from .data_stack import ClimbDataStack
from .weather_stack import ClimbWeatherStack

BUNDLE = Path(__file__).resolve().parents[2] / "build" / "lambda"


def analyzer_build(bundle=BUNDLE):
    """
    (build, fingerprint) of the analyzer in the Lambda bundle, as service.ANALYZER_BUILD reads there
    (climb_core.fingerprint, loaded from the bundle without importing the analyzer: no numpy here).
    """
    core = Path(bundle) / "climb_core"
    spec = importlib.util.spec_from_file_location("climb_bundle_fingerprint", core / "fingerprint.py")
    module = importlib.util.module_from_spec(spec)
    write_bytecode = sys.dont_write_bytecode
    sys.dont_write_bytecode = True   # a __pycache__ here would ship in the bundle and change its hash every build
    try:
        spec.loader.exec_module(module)
    finally:
        sys.dont_write_bytecode = write_bytecode
    return module.build_label(core), module.analysis_fingerprint(core)
CLIENT_ERRORS_ROUTE = "POST /api/public/client-errors"
# One JSON line per API request. No IP addresses, user agents or user IDs: the path, status and timings
# are enough to see which requests fail and why (authorizer, integration or the function itself).
ACCESS_LOG_FORMAT = {
    "time": "$context.requestTime", "requestId": "$context.requestId", "method": "$context.httpMethod",
    "path": "$context.path", "status": "$context.status", "bytes": "$context.responseLength",
    "ms": "$context.responseLatency", "integrationMs": "$context.integrationLatency",
    "integrationStatus": "$context.integrationStatus", "integrationError": "$context.integrationErrorMessage",
    "authorizerError": "$context.authorizer.error", "error": "$context.error.message",
}


class ClimbApiStack(Stack):
    def __init__(self, scope: Construct, cid: str, *, cfg: ClimbConfig, data: ClimbDataStack,
                 auth: ClimbAuthStack, weather: ClimbWeatherStack, **kwargs):
        super().__init__(scope, cid, description=f"Climb {cfg.env_name}: API and GPX processing", **kwargs)
        if not (BUNDLE / "climb_api" / "handler_api.py").exists():
            raise FileNotFoundError(f"{BUNDLE} is missing; run app/scripts/build_lambda.sh first")
        code = lambda_.Code.from_asset(str(BUNDLE))
        common = dict(
            runtime=lambda_.Runtime.PYTHON_3_12,
            architecture=lambda_.Architecture.ARM_64,
            code=code,
            environment={"TABLE_NAME": data.table.table_name, "BUCKET_NAME": data.bucket.bucket_name},
        )

        def log_group(name):
            return logs.LogGroup(self, f"{name}Logs", retention=logs.RetentionDays.ONE_MONTH,
                                 removal_policy=RemovalPolicy.DESTROY)

        processor_logs, api_logs, access_logs = log_group("Processor"), log_group("Api"), log_group("ApiAccess")
        reanalyze_logs = log_group("Reanalyze")
        # Where processing jobs go after their retries: uploads (the EventBridge rule below) and the async
        # invokes from the API and the re-analysis function. It alarms (dead-letter-queue).
        dlq = sqs.Queue(self, "ProcessingDlq", retention_period=Duration.days(14),
                        encryption=sqs.QueueEncryption.SQS_MANAGED, enforce_ssl=True)
        failed_jobs = destinations.SqsDestination(dlq)
        self.processor = lambda_.Function(
            self, "ProcessorFn", handler="climb_api.handler_processor.handler",
            description="Analyzes uploaded GPX files", memory_size=1024, timeout=Duration.minutes(2),
            log_group=processor_logs, retry_attempts=2, on_failure=failed_jobs, **common,
        )
        self.api_fn = lambda_.Function(
            self, "ApiFn", handler="climb_api.handler_api.handler",
            description="Climb HTTP API", memory_size=512, timeout=Duration.seconds(20),
            log_group=api_logs, **common,
        )
        self.api_fn.add_environment("PROCESSOR_FUNCTION", self.processor.function_name)
        # Re-analysis across every account (handler_reanalyze.py): finds the outdated climbs and hands them
        # to the processor. Started by each deploy that changes the analyzer (below) and by sysops.
        self.reanalyze_fn = lambda_.Function(
            self, "ReanalyzeFn", handler="climb_api.handler_reanalyze.handler",
            description="Queues re-analysis of climbs across every account", memory_size=512,
            timeout=Duration.minutes(10), log_group=reanalyze_logs, retry_attempts=2, on_failure=failed_jobs,
            **common,
        )
        self.reanalyze_fn.add_environment("PROCESSOR_FUNCTION", self.processor.function_name)
        self.api_fn.add_environment("REANALYZE_FUNCTION", self.reanalyze_fn.function_name)

        # Least privilege: each function gets only the table and the key prefixes it uses.
        data.table.grant_read_write_data(self.api_fn)
        data.table.grant_read_write_data(self.processor)
        # The re-analysis function lists climbs (status fields only) and marks them queued; no files.
        data.table.grant(self.reanalyze_fn, "dynamodb:Scan", "dynamodb:UpdateItem")
        data.bucket.grant_put(self.api_fn, "raw/*")            # presigned upload URLs are signed by this role
        data.bucket.grant_read(self.api_fn, "raw/*")           # ... and the GPX download links
        data.bucket.grant_read(self.api_fn, "results/*")
        data.bucket.grant_delete(self.api_fn, "raw/*")
        data.bucket.grant_delete(self.api_fn, "results/*")
        data.bucket.grant_read(self.processor, "raw/*")
        data.bucket.grant_put(self.processor, "results/*")
        data.bucket.grant_delete(self.processor, "raw/*")
        data.bucket.grant_delete(self.processor, "results/*")
        # Weather (weather_stack.py): both queue a climb's estimate after processing it; the API reads the
        # owner's snapshot, and both remove snapshots with the climb (the account's whole prefix for the API).
        for fn in (self.api_fn, self.processor):
            fn.add_environment("ACQUIRE_QUEUE_URL", weather.acquire_queue.queue_url)
            fn.add_environment("ENRICH_QUEUE_URL", weather.enrich_queue.queue_url)
            weather.acquire_queue.grant_send_messages(fn)
            weather.enrich_queue.grant_send_messages(fn)
        data.bucket.grant_read(self.api_fn, "weather-context/*")
        data.bucket.grant_delete(self.api_fn, "weather-context/*")
        self.api_fn.add_to_role_policy(iam.PolicyStatement(
            actions=["s3:ListBucket"], resources=[data.bucket.bucket_arn],
            conditions={"StringLike": {"s3:prefix": "weather-context/*"}},
        ))
        data.bucket.grant_delete(self.processor, "weather-context/*")
        self.processor.grant_invoke(self.api_fn)
        self.processor.grant_invoke(self.reanalyze_fn)
        self.reanalyze_fn.grant_invoke(self.api_fn)

        events.Rule(
            self, "UploadedRule",
            description="New GPX uploads -> processor",
            event_pattern=events.EventPattern(
                source=["aws.s3"], detail_type=["Object Created"],
                detail={"bucket": {"name": [data.bucket.bucket_name]}, "object": {"key": [{"prefix": "raw/"}]}},
            ),
            targets=[targets.LambdaFunction(self.processor, retry_attempts=2, max_event_age=Duration.hours(2),
                                            dead_letter_queue=dlq)],
        )

        # Sysop page (sysop group only; the API checks the token's groups): counts across accounts, the
        # account list, the dead-letter queue depth, and resource names for links into the AWS console.
        # Read-only additions: no access to other users' tracks beyond what the function already has.
        for key, value in {
            "ENV_NAME": cfg.env_name,
            "SITE_ORIGIN": cfg.site_origin,
            "ACCOUNT_ID": cfg.account,
            "STACKS": ",".join(f"Climb{s}Stack-{cfg.env_name}" for s in ("Data", "Auth", "Weather", "Api", "Web")),
            "USER_POOL_ID": auth.user_pool.user_pool_id,
            "SITE_BUCKET": cfg.name("web"),
            "PROCESSOR_LOG_GROUP": processor_logs.log_group_name,
            "REANALYZE_LOG_GROUP": reanalyze_logs.log_group_name,
            "API_LOG_GROUP": api_logs.log_group_name,
            "ACCESS_LOG_GROUP": access_logs.log_group_name,
            "WEATHER_ACQUIRE_LOG_GROUP": weather.acquire_logs.log_group_name,
            "WEATHER_ENRICH_LOG_GROUP": weather.enrich_logs.log_group_name,
            "ALARM_PREFIX": f"climb-{cfg.env_name}-",
            "DLQ_URL": dlq.queue_url,
            "WEATHER_DLQ_URLS": f"{weather.acquire_dlq.queue_url},{weather.enrich_dlq.queue_url}",
            "WEATHER_BUILD": weather.weather_build,   # the sysop backfill skips climbs already on this build
            "SES_IDENTITY": cfg.zone_name if cfg.ses_from_email else "",
            "MAX_USERS": str(cfg.max_users) if cfg.max_users else "",   # the sign-up cap, shown to sysops
        }.items():
            self.api_fn.add_environment(key, value)
        self.api_fn.add_to_role_policy(iam.PolicyStatement(
            actions=["cognito-idp:ListUsers", "cognito-idp:ListUsersInGroup"],
            resources=[auth.user_pool.user_pool_arn],
        ))
        dlq.grant(self.api_fn, "sqs:GetQueueAttributes")
        weather.acquire_dlq.grant(self.api_fn, "sqs:GetQueueAttributes")
        weather.enrich_dlq.grant(self.api_fn, "sqs:GetQueueAttributes")

        # Tokens from the website, and from the research CLI where that client exists.
        audience = [auth.client.user_pool_client_id]
        if auth.research_client:
            audience.append(auth.research_client.user_pool_client_id)
        jwt = authorizers.HttpJwtAuthorizer(
            "CognitoJwt", jwt_issuer=auth.issuer, jwt_audience=audience,
            identity_source=["$request.header.Authorization"],
        )
        self.http_api = apigw.HttpApi(
            self, "HttpApi", api_name=f"climb-{cfg.env_name}", default_authorizer=jwt,
            create_default_stage=False,
        )
        stage = apigw.HttpStage(
            self, "DefaultStage", http_api=self.http_api, stage_name="$default", auto_deploy=True,
            throttle=apigw.ThrottleSettings(rate_limit=50, burst_limit=100),
        )
        integration = integrations.HttpLambdaIntegration("ApiIntegration", self.api_fn)
        self.http_api.add_routes(path="/api/{proxy+}", methods=[apigw.HttpMethod.ANY], integration=integration)
        # Public profiles are readable without signing in: GET only, and the router serves only its
        # public routes (/api/public/*) there; everything else under /api needs a token.
        self.http_api.add_routes(path="/api/public/{proxy+}", methods=[apigw.HttpMethod.GET],
                                 integration=integration, authorizer=apigw.HttpNoneAuthorizer())
        # Browser error reports: POST without a token, since errors happen before sign-in too. Anyone can
        # call it and each call is a log line, so it gets its own, much lower throttle.
        reports = self.http_api.add_routes(path="/api/public/client-errors", methods=[apigw.HttpMethod.POST],
                                           integration=integration, authorizer=apigw.HttpNoneAuthorizer())
        cfn_stage = stage.node.default_child
        cfn_stage.access_log_settings = apigw.CfnStage.AccessLogSettingsProperty(
            destination_arn=access_logs.log_group_arn, format=json.dumps(ACCESS_LOG_FORMAT, separators=(",", ":")))
        cfn_stage.route_settings = {CLIENT_ERRORS_ROUTE: {"ThrottlingRateLimit": 1, "ThrottlingBurstLimit": 5}}
        for route in reports:   # route settings need the route to exist first
            stage.node.add_dependency(route)
        self.api_domain = f"{self.http_api.api_id}.execute-api.{cfg.region}.amazonaws.com"

        self._alarms(cfg, auth, api_logs, processor_logs, dlq, weather)

        # Re-analysis on deploy. This resource's ID is the analyzer's fingerprint, so a deploy that changes
        # analyzer.py replaces it, and creating it starts the re-analysis function once (an async invoke: the
        # deploy doesn't wait for it). Deploys that leave the analyzer alone don't touch it. It goes after
        # the processor and the re-analysis function, so the jobs run the new code.
        build, fp = analyzer_build()
        start = cr.AwsSdkCall(
            service="Lambda", action="invoke",
            parameters={"FunctionName": self.reanalyze_fn.function_name, "InvocationType": "Event",
                        "Payload": json.dumps({"only_outdated": True, "reason": f"deploy of {build}"})},
            physical_resource_id=cr.PhysicalResourceId.of(f"reanalyze-{fp}"),
            output_paths=["StatusCode"],
        )
        on_deploy = cr.AwsCustomResource(
            self, "ReanalyzeOnDeploy", on_create=start, on_update=start, install_latest_aws_sdk=False,
            policy=cr.AwsCustomResourcePolicy.from_statements([iam.PolicyStatement(
                actions=["lambda:InvokeFunction"], resources=[self.reanalyze_fn.function_arn])]),
            log_group=log_group("ReanalyzeOnDeploy"),
        )
        on_deploy.node.add_dependency(self.processor)
        on_deploy.node.add_dependency(self.reanalyze_fn)

        CfnOutput(self, "ApiOrigin", value=self.api_domain)
        CfnOutput(self, "ProcessorDlqUrl", value=dlq.queue_url)
        CfnOutput(self, "AnalyzerBuild", value=build, description="The analyzer build this deploy re-analyzes to")

    def _alarms(self, cfg, auth, api_logs, processor_logs, dlq, weather):
        """
        Email alarms (alarmEmails in environments.json; each address confirms once from AWS's email). Each fires on
        one event and clears itself. Handled failures don't show in the functions' Errors metrics, so
        they're counted from the logs.
        """
        topic = None
        if cfg.alarm_emails:
            topic = sns.Topic(self, "Alarms", display_name=f"Climb {cfg.env_name} alarms", enforce_ssl=True)
            for email in cfg.alarm_emails:
                topic.add_subscription(subs.EmailSubscription(email))
            # The TLS-only policy replaces SNS's default one, so CloudWatch needs saying it may publish:
            # only this environment's alarms, in this account.
            topic.add_to_resource_policy(iam.PolicyStatement(
                principals=[iam.ServicePrincipal("cloudwatch.amazonaws.com")], actions=["sns:Publish"],
                resources=[topic.topic_arn],
                conditions={"StringEquals": {"aws:SourceAccount": cfg.account},
                            "ArnLike": {"aws:SourceArn": f"arn:aws:cloudwatch:{cfg.region}:{cfg.account}:alarm:climb-{cfg.env_name}-*"}},
            ))
        namespace = f"Climb/{cfg.env_name}"

        def from_logs(fid, group, pattern, metric, minutes=5):
            logs.MetricFilter(self, fid, log_group=group, metric_namespace=namespace, metric_name=metric,
                              filter_pattern=logs.FilterPattern.literal(pattern), metric_value="1")
            return cloudwatch.Metric(namespace=namespace, metric_name=metric, statistic="Sum",
                                     period=Duration.minutes(minutes))

        def alarm(aid, name, metric, what):
            a = cloudwatch.Alarm(
                self, aid, alarm_name=f"climb-{cfg.env_name}-{name}", alarm_description=f"Climb {cfg.env_name}: {what}",
                metric=metric, threshold=1, evaluation_periods=1,
                comparison_operator=cloudwatch.ComparisonOperator.GREATER_THAN_OR_EQUAL_TO_THRESHOLD,
                treat_missing_data=cloudwatch.TreatMissingData.NOT_BREACHING,
            )
            if topic:
                a.add_alarm_action(cw_actions.SnsAction(topic))

        five = Duration.minutes(5)
        alarm("Api5xxAlarm", "api-5xx", self.http_api.metric_server_error(period=five, statistic="Sum"),
              "the API answered with a 5xx. Look for 'unhandled error on' in the API log, and status 5xx in the "
              "API access log.")
        alarm("ProcessorErrorsAlarm", "processor-errors", self.processor.metric_errors(period=five, statistic="Sum"),
              "GPX processing crashed or timed out. Each job (an upload or a re-analysis batch) is retried twice, "
              "then goes to the dead-letter queue.")
        alarm("AnalysisFailuresAlarm", "analysis-failures",
              from_logs("AnalysisFailedFilter", processor_logs, '"analysis failed"', "AnalysisFailures"),
              "the analyzer failed on a track. 'analysis failed for' in the processor log has the traceback, and the "
              "track says it couldn't be processed; 're-analysis failed for' is a climb the new analyzer couldn't "
              "handle, which keeps its previous results (the Sysop page counts them).")
        alarm("DlqAlarm", "dead-letter-queue",
              dlq.metric_approximate_number_of_messages_visible(period=five, statistic="Maximum"),
              "a processing job (an upload, a re-analysis batch, or the re-analysis itself) failed three times and "
              "is in the dead-letter queue (see the Sysop page).")
        alarm("ClientErrorsAlarm", "browser-errors",
              from_logs("ClientErrorFilter", api_logs, '"client-error"', "ClientErrors", minutes=15),
              "a browser reported an error. Look for 'client-error' in the API log.")
        if auth.sign_up_errors:
            alarm("SignUpErrorsAlarm", "sign-up-errors", auth.sign_up_errors,
                  "the sign-up cap check failed, so sign-ups may be failing. See the pre sign-up log.")
        alarm("WeatherAcquireErrorsAlarm", "weather-acquire-errors",
              weather.acquire_fn.metric_errors(period=five, statistic="Sum"),
              "weather source caching crashed or timed out. Each message is tried three times, then goes to the "
              "weather acquisition dead-letter queue.")
        alarm("WeatherEnrichErrorsAlarm", "weather-enrich-errors",
              weather.enrich_fn.metric_errors(period=five, statistic="Sum"),
              "a climb's conditions estimate crashed or timed out. Each job is retried by redelivery, then goes to "
              "the weather enrichment dead-letter queue.")
        alarm("WeatherDlqAlarm", "weather-dead-letter",
              cloudwatch.MathExpression(
                  expression="MAX([acquire, enrich])", period=five, label="weather dead-letter messages",
                  using_metrics={
                      "acquire": weather.acquire_dlq.metric_approximate_number_of_messages_visible(
                          period=five, statistic="Maximum"),
                      "enrich": weather.enrich_dlq.metric_approximate_number_of_messages_visible(
                          period=five, statistic="Maximum"),
                  }),
              "a weather job (source caching or a climb's estimate) is in a weather dead-letter queue (see the "
              "Sysop page).")
        alarm("WeatherFailuresAlarm", "weather-failures",
              from_logs("WeatherFailedFilter", weather.enrich_logs, '"weather failed"', "WeatherFailures"),
              "a climb's conditions estimate failed. 'weather failed' in the weather enrichment log has the code; "
              "an earlier estimate stays readable as stale.")
