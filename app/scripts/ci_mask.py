#!/usr/bin/env python3
"""
Mask an environment's identifiers in GitHub Actions logs. Prints only ::add-mask:: lines.

    app/.venv/bin/python app/scripts/ci_mask.py <env> [--profile climb-ci]

Actions logs of a public repository are public, and GitHub masks only whole secrets: a value taken from a
secret (the account in the environments JSON) or read at run time (stack outputs, physical resource IDs)
would show in clear. This registers each of them as a mask, so the runner replaces it with *** in every
later step of the job.

Without --profile it masks the environments file's identifying values: the account, hosted zone,
certificate, and the environment's strings (sign-in prefix, emails), but not its domain. With --profile
it also reads the environment's five Climb stacks (read-only) and masks their stack IDs, every output but
the public ones, and every physical resource ID. It refuses to run outside GitHub Actions.
"""
import argparse
import os
import sys
from pathlib import Path
from urllib.parse import urlparse

sys.dont_write_bytecode = True

import boto3  # noqa: E402
from botocore.exceptions import BotoCoreError, ClientError  # noqa: E402

APP = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP / "infra"))

from climb_infra.config import read_environments  # noqa: E402

STACKS = ("ClimbDataStack", "ClimbAuthStack", "ClimbWeatherStack", "ClimbApiStack", "ClimbWebStack")
PUBLIC_OUTPUTS = {"SiteUrl", "AnalyzerBuild", "WeatherBuild", "IdentityProviders", "AllowEmailSignIn", "MaxUsers"}
FIRST_LABEL_OUTPUTS = {"ApiOrigin", "HostedUiUrl"}   # their first DNS label is an ID on its own
MIN_LEN = 6


def strings(value):
    if isinstance(value, str):
        return [value]
    if isinstance(value, list):
        return [v for v in value if isinstance(v, str)]
    return []


def derived(value, first_label=False):
    """The value plus the parts of it that identify something on their own."""
    out = {value}
    host = urlparse(value).hostname if value.startswith("https://") else None
    if host:
        out.add(host)
    elif first_label and "." in value and "/" not in value:
        host = value
    if first_label and host:
        out.add(host.split(".")[0])
    for sep in ("/", ":"):
        tail = value.rstrip(sep).rsplit(sep, 1)[-1]
        if tail != value:
            out.add(tail)
    return out


def from_file(climb, env):
    vals = set()
    for key in ("account", "hostedZoneId", "certificateArn"):
        for v in strings(climb.get(key)):
            vals |= derived(v)
    for key, value in climb["environments"][env].items():
        if key not in ("domain", "identityProviders"):
            for v in strings(value):
                vals |= derived(v)
    return vals


def from_stacks(profile, region, env):
    """Masks from the environment's stacks, plus the public output values (never masked)."""
    cfn = boto3.session.Session(profile_name=profile, region_name=region).client("cloudformation")
    vals, public = set(), set()
    for name in (f"{s}-{env}" for s in STACKS):
        try:
            stack = cfn.describe_stacks(StackName=name)["Stacks"][0]
        except ClientError as e:
            if "does not exist" in str(e):
                continue
            raise
        vals |= derived(stack["StackId"])
        for o in stack.get("Outputs", []):
            if o["OutputKey"] in PUBLIC_OUTPUTS:
                public.add(o["OutputValue"])
            else:
                vals |= derived(o["OutputValue"], o["OutputKey"] in FIRST_LABEL_OUTPUTS)
        for r in cfn.describe_stack_resources(StackName=name)["StackResources"]:
            if r.get("PhysicalResourceId"):
                vals |= derived(r["PhysicalResourceId"])
    return vals, public


def escape(value):
    """Workflow-command data escaping, so the runner masks the value itself."""
    return value.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.strip().split("\n\n")[0],
                                epilog="\n\n".join(__doc__.strip().split("\n\n")[1:]),
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("env")
    p.add_argument("--profile", help="AWS profile that may describe the environment's Climb stacks")
    a = p.parse_args(argv)
    if os.environ.get("GITHUB_ACTIONS") != "true":
        print("error: ci_mask.py only runs in GitHub Actions (it prints workflow commands)", file=sys.stderr)
        return 2
    try:
        climb = read_environments()
    except ValueError:
        print("error: could not read the environments file", file=sys.stderr)
        return 1
    if a.env not in climb["environments"]:
        print(f"error: the environments file has no environment {a.env!r}", file=sys.stderr)
        return 1
    domain = climb["environments"][a.env].get("domain", "")
    keep = {domain, f"https://{domain}"}
    vals = from_file(climb, a.env)
    if a.profile:
        try:
            more, public = from_stacks(a.profile, climb["region"], a.env)
        except (BotoCoreError, ClientError) as e:
            print(f"error: could not read the {a.env} stacks ({type(e).__name__})", file=sys.stderr)
            return 1
        vals |= more
        keep |= public
    masks = set()
    for v in vals:
        for part in v.strip().splitlines():
            part = part.strip()
            if len(part) >= MIN_LEN and not any(part in k for k in keep):
                masks.add(part)
    for m in sorted(masks):
        print(f"::add-mask::{escape(m)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
