"""
Weather: the two Rust Lambdas that add a conditions estimate to each climb (app/rust/crates/climb-weather-lambda).
- WeatherAcquireFn (no VPC, internet): fetches public HRRR, SNODAS and SNOTEL files into the weather cache
  bucket. Its queue messages carry a time window only, never a user, climb or position, and its role can reach
  only the cache bucket.
- WeatherEnrichFn (isolated VPC subnets, no NAT, S3 and DynamoDB gateway endpoints only): reads a climb's stored
  profile and the cache, writes the snapshot under weather-context/ in the data bucket and sets the climb item's
  weather_json (an IAM condition allows no other attribute).
The processor and the API queue both (api_stack.py); a daily schedule caches SNODAS and SNOTEL. The code is
prebuilt (app/build/rust-lambda, from app/scripts/build_rust_lambda.sh): no Docker needed.
"""

from pathlib import Path
from aws_cdk import CfnOutput, Duration, Fn, RemovalPolicy, Stack
from aws_cdk import aws_ec2 as ec2
from aws_cdk import aws_events as events
from aws_cdk import aws_events_targets as targets
from aws_cdk import aws_iam as iam
from aws_cdk import aws_lambda as lambda_
from aws_cdk import aws_lambda_event_sources as sources
from aws_cdk import aws_logs as logs
from aws_cdk import aws_s3 as s3
from aws_cdk import aws_sqs as sqs
from aws_cdk import custom_resources as cr
from constructs import Construct
from .config import ClimbConfig
from .data_stack import ClimbDataStack

RUST_BUNDLE = Path(__file__).resolve().parents[2] / "build" / "rust-lambda"
CACHE_PREFIX = "weather-cache/*"


def weather_build(bundle=RUST_BUNDLE):
    """The weather build the Rust bundle was made from (weather-v1+<10 hex>, build_rust_lambda.sh)."""
    return (Path(bundle) / "weather-build.txt").read_text().strip()


class ClimbWeatherStack(Stack):
    def __init__(self, scope: Construct, cid: str, *, cfg: ClimbConfig, data: ClimbDataStack, **kwargs):
        super().__init__(scope, cid, description=f"Climb {cfg.env_name}: weather estimates", **kwargs)
        for name in ("weather-acquire", "weather-enrich"):
            if not (RUST_BUNDLE / name / "bootstrap").exists():
                raise FileNotFoundError(f"{RUST_BUNDLE / name} is missing; run app/scripts/build_rust_lambda.sh first")
        build = self.weather_build = weather_build()
        removal = RemovalPolicy.RETAIN if cfg.retain_data else RemovalPolicy.DESTROY
        # Public source data only, keyed by date, hour and variable (never by route). Everything stays in S3
        # Standard; the rules only clean up: unfinished multipart uploads, and staging copies (tagged by the
        # acquisition function) that a crashed writer left behind.
        self.cache_bucket = s3.Bucket(
            self, "CacheBucket",
            bucket_name=cfg.name("weather-cache"),
            block_public_access=s3.BlockPublicAccess.BLOCK_ALL,
            encryption=s3.BucketEncryption.S3_MANAGED,
            enforce_ssl=True,
            object_ownership=s3.ObjectOwnership.BUCKET_OWNER_ENFORCED,
            lifecycle_rules=[
                s3.LifecycleRule(id="AbortIncompleteUploads",
                                 abort_incomplete_multipart_upload_after=Duration.days(1)),
                s3.LifecycleRule(id="ExpireStaging", tag_filters={"climb-staging": "1"},
                                 expiration=Duration.days(1)),
            ],
            removal_policy=removal,
            auto_delete_objects=not cfg.retain_data,
        )
        # The enrichment function's network: isolated subnets (no NAT, no internet gateway) that reach S3 and
        # DynamoDB through gateway endpoints, and a security group that allows only HTTPS to those two.
        vpc = ec2.Vpc(
            self, "EnrichVpc", max_azs=2, nat_gateways=0,
            subnet_configuration=[ec2.SubnetConfiguration(
                name="Isolated", subnet_type=ec2.SubnetType.PRIVATE_ISOLATED, cidr_mask=24)],
            gateway_endpoints={
                "S3": ec2.GatewayVpcEndpointOptions(service=ec2.GatewayVpcEndpointAwsService.S3),
                "DynamoDb": ec2.GatewayVpcEndpointOptions(service=ec2.GatewayVpcEndpointAwsService.DYNAMODB),
            },
        )
        # The rules are inline (L1): with prefix lists known only at deploy time, the L2 group would add them as
        # separate resources and leave EC2's default allow-all egress rule in place.
        lookup_logs = logs.LogGroup(self, "PrefixListLookupLogs", retention=logs.RetentionDays.ONE_MONTH,
                                    removal_policy=RemovalPolicy.DESTROY)
        sg = ec2.CfnSecurityGroup(
            self, "EnrichSg", vpc_id=vpc.vpc_id, group_description="Weather enrichment: HTTPS to S3 and DynamoDB only",
            security_group_egress=[ec2.CfnSecurityGroup.EgressProperty(
                ip_protocol="tcp", from_port=443, to_port=443, description=f"HTTPS to {service} (gateway endpoint)",
                destination_prefix_list_id=self._prefix_list(service, lookup_logs),
            ) for service in ("s3", "dynamodb")],
        )
        enrich_sg = ec2.SecurityGroup.from_security_group_id(
            self, "EnrichSgRef", sg.attr_group_id, allow_all_outbound=False, mutable=False)

        def queue(qid, visibility, receives):
            dlq = sqs.Queue(self, f"{qid}Dlq", retention_period=Duration.days(14),
                            encryption=sqs.QueueEncryption.SQS_MANAGED, enforce_ssl=True)
            q = sqs.Queue(self, qid, visibility_timeout=visibility, retention_period=Duration.days(4),
                          encryption=sqs.QueueEncryption.SQS_MANAGED, enforce_ssl=True,
                          dead_letter_queue=sqs.DeadLetterQueue(queue=dlq, max_receive_count=receives))
            return q, dlq

        # Acquisition: a fetch can take minutes, so a long visibility timeout; three tries, then the DLQ.
        self.acquire_queue, self.acquire_dlq = queue("AcquireQueue", Duration.minutes(60), 3)
        # Enrichment waits for the cache by redelivery (15 min apart): up to about 3 h, then the DLQ.
        self.enrich_queue, self.enrich_dlq = queue("EnrichQueue", Duration.minutes(15), 12)

        def log_group(name):
            return logs.LogGroup(self, f"{name}Logs", retention=logs.RetentionDays.ONE_MONTH,
                                 removal_policy=RemovalPolicy.DESTROY)

        self.acquire_logs, self.enrich_logs = log_group("WeatherAcquire"), log_group("WeatherEnrich")
        common = dict(runtime=lambda_.Runtime.PROVIDED_AL2023, architecture=lambda_.Architecture.ARM_64,
                      handler="bootstrap")
        self.acquire_fn = lambda_.Function(
            self, "WeatherAcquireFn", description="Caches public weather source data (time windows only)",
            code=lambda_.Code.from_asset(str(RUST_BUNDLE / "weather-acquire")),
            memory_size=1024, timeout=Duration.minutes(10), log_group=self.acquire_logs,
            environment={"CACHE_BUCKET": self.cache_bucket.bucket_name, "WEATHER_BUILD": build}, **common,
        )
        self.acquire_fn.add_event_source(sources.SqsEventSource(
            self.acquire_queue, batch_size=1, max_concurrency=2, report_batch_item_failures=True))
        # Only the cache: read, write (staging tags included) and delete (leases and staging cleanup).
        self.cache_bucket.grant_read_write(self.acquire_fn, CACHE_PREFIX)
        self.cache_bucket.grant_delete(self.acquire_fn, CACHE_PREFIX)
        self.enrich_fn = lambda_.Function(
            self, "WeatherEnrichFn", description="Builds each climb's conditions estimate (no internet)",
            code=lambda_.Code.from_asset(str(RUST_BUNDLE / "weather-enrich")),
            memory_size=2048, timeout=Duration.minutes(5), log_group=self.enrich_logs,
            vpc=vpc, vpc_subnets=ec2.SubnetSelection(subnet_type=ec2.SubnetType.PRIVATE_ISOLATED),
            security_groups=[enrich_sg],
            environment={"DATA_BUCKET": data.bucket.bucket_name, "TABLE_NAME": data.table.table_name,
                         "CACHE_BUCKET": self.cache_bucket.bucket_name, "WEATHER_BUILD": build}, **common,
        )
        self.enrich_fn.add_event_source(sources.SqsEventSource(
            self.enrich_queue, batch_size=1, max_concurrency=2, report_batch_item_failures=True))
        # The read grants include s3:List* on the bucket, so a missing key answers 404, not 403.
        self.cache_bucket.grant_read(self.enrich_fn, CACHE_PREFIX)
        data.bucket.grant_read(self.enrich_fn, "results/*")
        data.bucket.grant_put(self.enrich_fn, "weather-context/*")
        data.bucket.grant_delete(self.enrich_fn, "weather-context/*")
        # The climb item's weather_json and nothing else: no reads, no labels, no other attribute.
        self.enrich_fn.add_to_role_policy(iam.PolicyStatement(
            actions=["dynamodb:UpdateItem"], resources=[data.table.table_arn],
            conditions={"ForAllValues:StringEquals": {"dynamodb:Attributes": ["pk", "sk", "weather_json"]},
                        "StringEqualsIfExists": {"dynamodb:ReturnValues": "NONE"}},
        ))
        # Once a day: SNODAS for the day and SNOTEL for the day before (HRRR is fetched per climb).
        events.Rule(
            self, "WeatherDaily", description="Daily weather source caching",
            schedule=events.Schedule.expression("cron(0 14 * * ? *)"),
            targets=[targets.SqsQueue(self.acquire_queue,
                                      message=events.RuleTargetInput.from_object({"version": 1, "kind": "daily"}))],
        )
        CfnOutput(self, "WeatherBuild", value=build, description="The weather build of the Rust Lambdas")
        CfnOutput(self, "AcquireDlqUrl", value=self.acquire_dlq.queue_url)
        CfnOutput(self, "EnrichDlqUrl", value=self.enrich_dlq.queue_url)

    @property
    def availability_zones(self):
        # The first two zones of the region, resolved at deploy time: no context lookup, so synth needs no
        # AWS access and no cdk.context.json (which would hold the account).
        return [Fn.select(i, Fn.get_azs()) for i in range(2)]

    def _prefix_list(self, service, log_group):
        """The ID of AWS's managed prefix list for a service in this region, read at deploy time."""
        name = f"com.amazonaws.{self.region}.{service}"
        call = cr.AwsSdkCall(
            service="EC2", action="describeManagedPrefixLists",
            parameters={"Filters": [{"Name": "prefix-list-name", "Values": [name]}]},
            physical_resource_id=cr.PhysicalResourceId.of(name),
            output_paths=["PrefixLists.0.PrefixListId"],
        )
        lookup = cr.AwsCustomResource(
            self, f"PrefixList{service.capitalize()}", on_create=call, on_update=call,
            install_latest_aws_sdk=False, log_group=log_group,
            policy=cr.AwsCustomResourcePolicy.from_statements([iam.PolicyStatement(
                actions=["ec2:DescribeManagedPrefixLists"], resources=["*"])]),
        )
        return lookup.get_response_field("PrefixLists.0.PrefixListId")
