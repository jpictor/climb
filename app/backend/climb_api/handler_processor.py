"""
Lambda handler that analyzes uploaded GPX files.

Triggered by:
- EventBridge "Object Created" events for raw/<user>/<climb_id>.gpx
- async invokes from the API and the re-analysis function (lambda_jobs.py):
  {"reprocess": [{"user": ..., "climb_id": ...}]}
Each climb it analyzes is then queued for its conditions estimate (weather_jobs.py).
Each climb's status at the start decides how a failure shows (service.process): a READY climb being
re-analyzed keeps its results.
"""

import logging
import os
from urllib.parse import unquote_plus

from .service import ClimbService, check_climb_id, check_user, parse_object_key
from .storage_aws import AwsStore
from .weather_jobs import WeatherJobs

logging.getLogger().setLevel(logging.INFO)
log = logging.getLogger("climb_api")

_store = AwsStore(os.environ["TABLE_NAME"], os.environ["BUCKET_NAME"])
_weather = (WeatherJobs(os.environ["ACQUIRE_QUEUE_URL"], os.environ["ENRICH_QUEUE_URL"])
            if os.environ.get("ACQUIRE_QUEUE_URL") and os.environ.get("ENRICH_QUEUE_URL") else None)
_service = ClimbService(_store, reprocess_async=lambda user, ids: None, weather_jobs=_weather)


def _jobs(event):
    if "reprocess" in event:
        for job in event["reprocess"]:
            try:
                yield check_user(job.get("user")), check_climb_id(job.get("climb_id"))
            except Exception:
                log.warning("ignoring malformed reprocess job: %r", job)
        return
    detail = event.get("detail") or {}
    key = unquote_plus(((detail.get("object") or {}).get("key")) or "")
    bucket = (detail.get("bucket") or {}).get("name")
    if bucket != os.environ["BUCKET_NAME"]:
        log.warning("ignoring event for bucket %r", bucket)
        return
    parsed = parse_object_key(key)
    if not parsed:
        log.warning("ignoring object %r", key)
        return
    yield parsed


def handler(event, context):
    done = 0
    for user, climb_id in _jobs(event):
        summary = _service.process(user, climb_id)
        log.info("processed %s/%s: %s", user, climb_id, "ready" if summary else "not ready")
        done += 1
    return {"processed": done}
