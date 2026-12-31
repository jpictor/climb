#!/usr/bin/env python3
"""
Where an environment's conditions estimates (weather) stand: analyzed climbs by estimate state and weather
build, across every account, plus the two weather dead-letter queues and the climb-<env>-weather-* alarms.
Counts only (no IDs, no dates); it reads two fields per climb and changes nothing.
    app/.venv/bin/python app/scripts/weather_status.py <env> --profile climb-deployer [--wait] [--timeout 1800]
The deployed weather build and the dead-letter queues are ClimbWeatherStack-<env> outputs (WeatherBuild,
AcquireDlqUrl, EnrichDlqUrl). The table, queues and alarms are read through the CDK lookup role (read-only;
climb-deployer may assume it). With --wait it follows the estimates until none is queued, waiting for
sources or processing, or until a weather dead-letter queue has messages.
Exit status: 0 when every analyzed climb has an estimate (READY or PARTIAL) or needs none (NOT_APPLICABLE,
OUTSIDE_COVERAGE); 1 when some don't (never requested, failed, stale, still pending, or a dead-letter queue
has messages); 2 when --wait timed out.
"""
import argparse
import json
import sys
import time
from collections import Counter

from boto3.dynamodb.conditions import Attr
import boto3

from reanalysis_status import climb_config, lookup_session

DONE = ("READY", "PARTIAL", "NOT_APPLICABLE", "OUTSIDE_COVERAGE")
PENDING = ("QUEUED", "WAITING_CACHE", "PROCESSING")
ORDER = DONE + PENDING + ("FAILED", "STALE", "NOT_REQUESTED")


def stack_outputs(session, env):
    stack = f"ClimbWeatherStack-{env}"
    try:
        outs = session.client("cloudformation").describe_stacks(StackName=stack)["Stacks"][0].get("Outputs", [])
    except Exception:
        sys.exit(f"error: could not read {stack} (not deployed yet?)")
    return {o["OutputKey"]: o["OutputValue"] for o in outs}


def counts(table):
    """Analyzed climbs per estimate state and per weather build."""
    kwargs = {"FilterExpression": Attr("sk").begins_with("CLIMB#"),
              "ProjectionExpression": "#st, weather_json", "ExpressionAttributeNames": {"#st": "status"}}
    states, builds = Counter(), Counter()
    while True:
        r = table.scan(**kwargs)
        for i in r.get("Items", []):
            if i.get("status") != "READY":
                continue
            w = json.loads(i.get("weather_json") or "null") or {}
            states[w.get("state") or "NOT_REQUESTED"] += 1
            builds[w.get("weather_build") or "none"] += 1
        if "LastEvaluatedKey" not in r:
            return states, builds
        kwargs["ExclusiveStartKey"] = r["LastEvaluatedKey"]


def dlq_depths(sqs, outputs):
    out = {}
    for name, key in (("acquire", "AcquireDlqUrl"), ("enrich", "EnrichDlqUrl")):
        url = outputs.get(key)
        if url:
            attrs = sqs.get_queue_attributes(QueueUrl=url, AttributeNames=["ApproximateNumberOfMessages"])
            out[name] = int(attrs["Attributes"]["ApproximateNumberOfMessages"])
    return out


def alarm_states(cloudwatch, env):
    pages = cloudwatch.get_paginator("describe_alarms").paginate(AlarmNamePrefix=f"climb-{env}-weather-")
    return Counter(a["StateValue"] for page in pages for a in page.get("MetricAlarms", []))


def line(states, dlq):
    total = sum(states.values())
    parts = [f"{sum(states[k] for k in DONE)} of {total} analyzed climbs done"]
    parts += [f"{states[k]} {k}" for k in ORDER if states[k]]
    parts += [f"{name} DLQ {n}" for name, n in dlq.items()]
    return ", ".join(parts)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.strip().split("\n\n")[0],
                                epilog="\n\n".join(__doc__.strip().split("\n\n")[1:]),
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("env")
    p.add_argument("--profile", required=True, help="climb-deployer (reads the stack, assumes the lookup role)")
    p.add_argument("--wait", action="store_true", help="follow the estimates until none is pending")
    p.add_argument("--timeout", type=int, default=1800, help="seconds --wait waits at most (default 1800)")
    a = p.parse_args(argv)
    climb = climb_config(a.env)
    region, account = climb["region"], climb["account"]
    session = boto3.session.Session(profile_name=a.profile, region_name=region)
    if session.client("sts").get_caller_identity()["Account"] != account:
        sys.exit(f"error: profile {a.profile} is not the account the environments file expects")
    outputs = stack_outputs(session, a.env)
    lookup = lookup_session(session, account, region)
    table = lookup.resource("dynamodb").Table(f"climb-{a.env}")
    sqs, cloudwatch = lookup.client("sqs"), lookup.client("cloudwatch")
    print(f"{a.env}: weather build {outputs.get('WeatherBuild') or 'unknown'}")
    t0 = time.time()
    while True:
        states, builds = counts(table)
        dlq = dlq_depths(sqs, outputs)
        print(f"  {time.strftime('%H:%M:%S')}  {line(states, dlq)}", flush=True)
        if not a.wait or not any(states[k] for k in PENDING) or any(dlq.values()):
            break
        if time.time() - t0 >= a.timeout:
            print(f"timed out after {a.timeout} s with {sum(states[k] for k in PENDING)} estimates still pending")
            return 2
        time.sleep(15)
    print("  by weather build: " + ", ".join(f"{n} {b}" for b, n in sorted(builds.items())))
    alarms = alarm_states(cloudwatch, a.env)
    print("  weather alarms: " + (", ".join(f"{n} {s}" for s, n in sorted(alarms.items())) or "none found"))
    missing = sum(n for k, n in states.items() if k not in DONE)
    if missing or any(dlq.values()):
        print(f"{missing} analyzed climb{'s have' if missing != 1 else ' has'} no finished estimate"
              + (f"; {sum(dlq.values())} message(s) in the weather dead-letter queues" if any(dlq.values()) else "")
              + ". The weather enrichment log has the codes; queue the rest from the Sysop backfill.")
        return 1
    print("Every analyzed climb has an estimate or needs none.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
