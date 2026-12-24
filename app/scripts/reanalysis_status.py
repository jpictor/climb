#!/usr/bin/env python3
"""
How far an environment's re-analysis has got: analyzed climbs on the deployed analyzer build versus
outdated ones, across every account. Counts only; it reads three status fields per climb and changes
nothing.

    app/.venv/bin/python app/scripts/reanalysis_status.py <env> --profile climb-deployer [--wait] [--timeout 900]

The deployed build is the ClimbApiStack-<env> output AnalyzerBuild. The table is read through the CDK
lookup role (read-only; climb-deployer may assume it). With --wait it follows the re-analysis a deploy
started until no climb is queued or processing.

Exit status: 0 when every analyzed climb is on the deployed build; 1 when some aren't (failed, stalled or
never queued: start a re-analysis from the Sysop page); 2 when --wait timed out.
"""

import argparse
import json
import sys
import time
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

import boto3
from boto3.dynamodb.conditions import Attr

APP = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP / "infra"))

from climb_infra.config import environments_path, read_environments  # noqa: E402

STALE_S = 15 * 60   # service.REANALYSIS_STALE_S: a queued re-analysis not done by then counts as lost
GRACE_S = 90        # with --wait, how long outdated climbs may sit unqueued before it stops waiting for them


def climb_config(env):
    try:
        climb = read_environments()
    except ValueError as e:
        sys.exit(f"error: {e}")
    if env not in climb["environments"]:
        sys.exit(f"error: unknown environment {env!r}; {environments_path().name} defines: "
                 f"{', '.join(climb['environments'])}")
    return climb


def deployed_build(session, env):
    outs = session.client("cloudformation").describe_stacks(StackName=f"ClimbApiStack-{env}")["Stacks"][0].get("Outputs", [])
    for o in outs:
        if o["OutputKey"] == "AnalyzerBuild":
            return o["OutputValue"]
    sys.exit(f"error: ClimbApiStack-{env} has no AnalyzerBuild output (deployed before re-analysis on deploy; run deploy.sh)")


def lookup_session(session, account, region):
    """Read-only credentials: the CDK bootstrap lookup role (ReadOnlyAccess)."""
    role = f"arn:aws:iam::{account}:role/cdk-hnb659fds-lookup-role-{account}-{region}"
    c = session.client("sts").assume_role(RoleArn=role, RoleSessionName="climb-reanalysis-status",
                                          DurationSeconds=3600)["Credentials"]
    return boto3.session.Session(aws_access_key_id=c["AccessKeyId"], aws_secret_access_key=c["SecretAccessKey"],
                                 aws_session_token=c["SessionToken"], region_name=region)


def state(item, build, now):
    """
    Where one climb stands, as the Sysop page counts it (service.sysop_overview): a re-analysis by this build
    under way (queued, failed, stalled), else current or waiting (outdated, not queued).
    """
    status = item.get("status")
    if status in ("UPLOADING", "PROCESSING"):
        return status.lower()   # new uploads and single re-analyses; they get the deployed build anyway
    if status not in ("READY", "FAILED"):
        return "other"
    r = json.loads(item.get("reanalysis_json") or "null") or {}
    if r.get("build") == build:
        if r.get("error"):
            return "failed"
        try:
            queued = datetime.strptime(r.get("queued_at") or "", "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
            return "queued" if (now - queued).total_seconds() < STALE_S else "stalled"
        except ValueError:
            pass
    return "current" if item.get("analyzer_build") == build else "waiting"


def counts(table, build):
    """Climbs per state, plus "outdated": analyzed or failed climbs not on this build, whatever their state."""
    kwargs = {"FilterExpression": Attr("sk").begins_with("CLIMB#"),
              "ProjectionExpression": "#st, analyzer_build, reanalysis_json", "ExpressionAttributeNames": {"#st": "status"}}
    now, out = datetime.now(timezone.utc), Counter()
    while True:
        r = table.scan(**kwargs)
        for i in r.get("Items", []):
            out[state(i, build, now)] += 1
            out["outdated"] += i.get("status") in ("READY", "FAILED") and i.get("analyzer_build") != build
        if "LastEvaluatedKey" not in r:
            return out
        kwargs["ExclusiveStartKey"] = r["LastEvaluatedKey"]


def line(c):
    analyzed = c["current"] + c["queued"] + c["failed"] + c["stalled"] + c["waiting"]
    parts = [f"{analyzed - c['outdated']} of {analyzed} analyzed climbs on the build"]
    parts += [f"{c[k]} {k}" for k in ("queued", "failed", "stalled", "waiting", "processing", "uploading") if c[k]]
    return ", ".join(parts)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.strip().split("\n\n")[0],
                                epilog="\n\n".join(__doc__.strip().split("\n\n")[1:]),
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("env")
    p.add_argument("--profile", required=True, help="climb-deployer (reads the stack, assumes the lookup role)")
    p.add_argument("--wait", action="store_true", help="follow the re-analysis until nothing is queued or processing")
    p.add_argument("--timeout", type=int, default=900, help="seconds --wait waits at most (default 900)")
    a = p.parse_args(argv)

    climb = climb_config(a.env)
    region, account = climb["region"], climb["account"]
    session = boto3.session.Session(profile_name=a.profile, region_name=region)
    got = session.client("sts").get_caller_identity()["Account"]
    if got != account:
        sys.exit(f"error: profile {a.profile} is account {got}, but the environments file expects {account}")
    build = deployed_build(session, a.env)
    table = lookup_session(session, account, region).resource("dynamodb").Table(f"climb-{a.env}")
    print(f"{a.env}: analyzer build {build}")

    # The deploy starts the re-analysis just before it finishes, so outdated climbs can show as waiting for a
    # moment before they're queued; --wait gives them GRACE_S to get queued.
    t0 = idle_since = time.time()
    while True:
        c = counts(table, build)
        print(f"  {time.strftime('%H:%M:%S')}  {line(c)}", flush=True)
        if not a.wait:
            break
        if c["queued"]:
            idle_since = time.time()
        elif not c["waiting"] or time.time() - idle_since >= GRACE_S:
            break
        if time.time() - t0 >= a.timeout:
            print(f"timed out after {a.timeout} s with {c['queued']} climbs still queued")
            return 2
        time.sleep(10)
    if c["outdated"]:
        print(f"{c['outdated']} analyzed climb{'s are' if c['outdated'] != 1 else ' is'} not on {build}: "
              + "; ".join(f"{c[k]} {k}" for k in ("queued", "failed", "stalled", "waiting") if c[k])
              + ". Failed ones keep their earlier results (the processor log says why); re-run the rest from the Sysop page.")
        return 1
    print(f"Every analyzed climb is on {build}."
          + (f" {c['failed']} re-run{'s' if c['failed'] != 1 else ''} failed and kept the results they had." if c["failed"] else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
