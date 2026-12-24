"""
Work handed to the other functions as async Lambda invokes (AWS only).

The processor analyzes climbs ({"reprocess": [{"user", "climb_id"}, ...]}, a few per invoke), and the
re-analysis function queues re-analysis across every account ({"only_outdated", "reason"}). Async invokes
that keep failing end up in the processing dead-letter queue (api_stack.py), which alarms.
"""

import json

import boto3

REPROCESS_BATCH = 5   # climbs per processor invoke: a few seconds each, well inside its 2-minute timeout


class LambdaJobs:
    def __init__(self, processor=None, reanalyze=None, client=None):
        """processor, reanalyze: function names (either may be None when that kind of job isn't sent)."""
        self.client = client or boto3.client("lambda")
        self.processor = processor
        self.reanalyze_function = reanalyze

    def reprocess(self, user, climb_ids):
        """service.process() for these climbs of one account, in the processor."""
        for i in range(0, len(climb_ids), REPROCESS_BATCH):
            jobs = [{"user": user, "climb_id": c} for c in climb_ids[i:i + REPROCESS_BATCH]]
            self._invoke(self.processor, {"reprocess": jobs})

    def reanalyze(self, only_outdated, reason):
        """service.queue_reanalysis() in the re-analysis function."""
        self._invoke(self.reanalyze_function, {"only_outdated": bool(only_outdated), "reason": reason})

    def _invoke(self, function, payload):
        if not function:
            raise RuntimeError("no function configured for this job")
        self.client.invoke(FunctionName=function, InvocationType="Event",
                           Payload=json.dumps(payload).encode("utf-8"))
