"""
Lambda handler that re-analyzes climbs across every account (service.queue_reanalysis): it finds the
outdated climbs, marks them queued and hands them to the processor in batches. Analyzed climbs stay
READY, with their results on show, until the new results replace them.

Invoked asynchronously with {"only_outdated": true|false, "reason": "..."}:
- by the deploy, when the analyzer's fingerprint changed (api_stack.py, ReanalyzeOnDeploy)
- by the API, when a sysop asks (POST /api/sysop/reprocess)
"""

import json
import logging
import os

from .lambda_jobs import LambdaJobs
from .service import ANALYZER_BUILD, ClimbService
from .storage_aws import AwsStore

logging.getLogger().setLevel(logging.INFO)
log = logging.getLogger("climb_api")

_store = AwsStore(os.environ["TABLE_NAME"], os.environ["BUCKET_NAME"])
_jobs = LambdaJobs(processor=os.environ["PROCESSOR_FUNCTION"])
_service = ClimbService(_store, _jobs.reprocess)


def handler(event, context):
    only_outdated = event.get("only_outdated", True)
    if not isinstance(only_outdated, bool):
        only_outdated = True
    reason = str(event.get("reason") or "unknown")[:80]
    log.info("re-analysis with %s requested (%s)", ANALYZER_BUILD, reason)
    result = _service.queue_reanalysis(only_outdated=only_outdated)
    log.info("re-analysis queued: %s", json.dumps(result))
    return result
