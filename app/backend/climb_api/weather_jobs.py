"""
A climb's conditions estimate, handed to the weather functions (weather_stack.py) through SQS (AWS only).

Two messages per climb, in this order:
- the acquisition queue gets only a time window, {"version":1,"kind":"window","start_epoch_s","end_epoch_s"}:
  no account, no climb and no position, so the function that reaches the internet never sees user data;
- the enrichment queue gets {"version":1,"user","climb_id"} (plus "previous", the snapshot the climb has now,
  so the enrichment can keep it readable on failure and delete it once a newer one replaces it), delayed by
  ENRICH_DELAY_S so the sources are usually cached by the time it runs.
The Rust side rejects unknown fields (climb_contracts acquisition.rs and compat.rs).
"""
import json
import math

import boto3

ENRICH_DELAY_S = 120
MAX_WINDOW_S = 48 * 3600                 # AcquisitionMessage::Window allows at most 48 h
MIN_EPOCH_S, MAX_EPOCH_S = -62_135_596_800, 253_402_300_799   # climb_contracts time.rs


class WeatherJobs:
    def __init__(self, acquire_url, enrich_url, client=None):
        self.client = client or boto3.client("sqs")
        self.acquire_url = acquire_url
        self.enrich_url = enrich_url

    def queue(self, user, climb_id, start_epoch, end_epoch, previous=None):
        """
        Ask for this climb's estimate. A window the acquisition can't take (longer than 48 h, empty, out of
        range) sends no acquisition message; the enrichment then reports why (WINDOW_TOO_LONG and the like).
        """
        start, end = math.floor(start_epoch), math.ceil(end_epoch)
        if MIN_EPOCH_S <= start < end <= MAX_EPOCH_S and end - start <= MAX_WINDOW_S:
            self._send(self.acquire_url, {"version": 1, "kind": "window", "start_epoch_s": start, "end_epoch_s": end})
        job = {"version": 1, "user": user, "climb_id": climb_id}
        if previous:
            job["previous"] = previous
        self._send(self.enrich_url, job, delay=ENRICH_DELAY_S)

    def _send(self, url, body, delay=0):
        self.client.send_message(QueueUrl=url, MessageBody=json.dumps(body, separators=(",", ":")),
                                 DelaySeconds=delay)
