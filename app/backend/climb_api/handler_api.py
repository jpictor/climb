"""
Lambda handler for the HTTP API (payload format 2.0, Cognito JWT authorizer).

The caller's identity is the `sub` claim, and their groups the cognito:groups
claim, of the token API Gateway's JWT authorizer already validated; nothing in
the request body or path can override them.
"""

import base64
import json
import logging
import os

import boto3

from .http import dispatch, parse_groups
from .lambda_jobs import LambdaJobs
from .service import ClimbService
from .storage_aws import AwsStore, CognitoDirectory
from .weather_jobs import WeatherJobs

logging.getLogger().setLevel(logging.INFO)
log = logging.getLogger("climb_api")

_store = AwsStore(os.environ["TABLE_NAME"], os.environ["BUCKET_NAME"])
PROCESSOR = os.environ["PROCESSOR_FUNCTION"]
REANALYZE = os.environ.get("REANALYZE_FUNCTION")
DLQ_URL = os.environ.get("DLQ_URL")
_jobs = LambdaJobs(processor=PROCESSOR, reanalyze=REANALYZE)
_weather = (WeatherJobs(os.environ["ACQUIRE_QUEUE_URL"], os.environ["ENRICH_QUEUE_URL"])
            if os.environ.get("ACQUIRE_QUEUE_URL") and os.environ.get("ENRICH_QUEUE_URL") else None)
# The acquisition and enrichment dead-letter queues, in that order (api_stack.py).
WEATHER_DLQS = dict(zip(("acquire", "enrich"), [u for u in os.environ.get("WEATHER_DLQ_URLS", "").split(",") if u]))


def _depth(url):
    attrs = boto3.client("sqs").get_queue_attributes(QueueUrl=url, AttributeNames=["ApproximateNumberOfMessages"])
    return int(attrs["Attributes"]["ApproximateNumberOfMessages"])


def _dlq_depth():
    return _depth(DLQ_URL)


def _weather_dlq_depths():
    return {name: _depth(url) for name, url in WEATHER_DLQS.items()}


# Resource names for the sysop page's links into the AWS console (set by app/infra/climb_infra/api_stack.py).
_SYSTEM = {k: v for k, v in {
    "environment": os.environ.get("ENV_NAME"),
    "site": os.environ.get("SITE_ORIGIN"),
    "region": os.environ.get("AWS_REGION"),
    "account": os.environ.get("ACCOUNT_ID"),
    "stacks": [s for s in os.environ.get("STACKS", "").split(",") if s],
    "user_pool_id": os.environ.get("USER_POOL_ID"),
    "table": os.environ.get("TABLE_NAME"),
    "data_bucket": os.environ.get("BUCKET_NAME"),
    "site_bucket": os.environ.get("SITE_BUCKET"),
    "processor_function": PROCESSOR,
    "reanalyze_function": REANALYZE,
    "api_function": os.environ.get("AWS_LAMBDA_FUNCTION_NAME"),
    "processor_log_group": os.environ.get("PROCESSOR_LOG_GROUP"),
    "reanalyze_log_group": os.environ.get("REANALYZE_LOG_GROUP"),
    "api_log_group": os.environ.get("API_LOG_GROUP"),
    "access_log_group": os.environ.get("ACCESS_LOG_GROUP"),
    "weather_acquire_log_group": os.environ.get("WEATHER_ACQUIRE_LOG_GROUP"),
    "weather_enrich_log_group": os.environ.get("WEATHER_ENRICH_LOG_GROUP"),
    "alarm_prefix": os.environ.get("ALARM_PREFIX"),
    "dlq_url": DLQ_URL,
    "ses_identity": os.environ.get("SES_IDENTITY"),
}.items() if v}

_service = ClimbService(
    _store, _jobs.reprocess,
    directory=CognitoDirectory(os.environ["USER_POOL_ID"]) if os.environ.get("USER_POOL_ID") else None,
    system=_SYSTEM,
    dlq_depth=_dlq_depth if DLQ_URL else None,
    max_accounts=int(os.environ["MAX_USERS"]) if os.environ.get("MAX_USERS") else None,
    # A site-wide re-analysis can outlast this function's timeout, so it runs in its own function.
    reanalyze_async=(lambda only_outdated: _jobs.reanalyze(only_outdated, "sysop")) if REANALYZE else None,
    weather_jobs=_weather,
    weather_dlq_depths=_weather_dlq_depths if WEATHER_DLQS else None,
    weather_build=os.environ.get("WEATHER_BUILD") or None,
)


def handler(event, context):
    ctx = event.get("requestContext") or {}
    claims = (((ctx.get("authorizer") or {}).get("jwt") or {}).get("claims")) or {}
    user = claims.get("sub")
    groups = parse_groups(claims.get("cognito:groups"))
    method = (ctx.get("http") or {}).get("method", "")
    body = event.get("body") or ""
    raw = base64.b64decode(body) if event.get("isBase64Encoded") else body.encode("utf-8")
    status, payload = dispatch(_service, user, method, event.get("rawPath", ""), raw, groups)
    headers = {"Cache-Control": "no-store"}
    if payload is None:
        return {"statusCode": status, "headers": headers}
    headers["Content-Type"] = "application/json"
    return {"statusCode": status, "headers": headers, "body": json.dumps(payload)}
