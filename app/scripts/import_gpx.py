#!/usr/bin/env python3
"""
Sysop tool: import GPX files into one user's account, e.g. a backlog of tracks.

    app/.venv/bin/python app/scripts/import_gpx.py dev --profile <admin-profile> \\
        --email you@example.com test-data/*.gpx

Same path as a website upload: a climb item, then the file at raw/<user>/<id>.gpx, which
triggers the processor. Pack weight comes from the file name (e.g. Mt_Si_40_lbs_Pack.gpx) and
the name from the file name with underscores as spaces. Files already in the account (same
file name) are skipped unless --force.

The admin profile only looks the user up and mints temporary credentials
(sts:GetFederationToken, 15 minutes) limited to that user's items in the table and that
user's raw/ prefix in the bucket. Every write goes through those credentials, so a mistake
can't touch anyone else's data.
"""

import argparse
import json
import sys
import time
from pathlib import Path

import boto3
from botocore.exceptions import ClientError

APP = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP / "backend"))
sys.path.insert(0, str(APP / "infra"))

from climb_api.service import MAX_UPLOAD_BYTES, ClimbService, raw_key  # noqa: E402
from climb_api.storage_aws import AwsStore  # noqa: E402
from climb_core import analyzer  # noqa: E402
from climb_infra.config import environments_path, read_environments  # noqa: E402


def climb_config(env):
    try:
        climb = read_environments()
    except ValueError as e:
        sys.exit(f"error: {e}")
    if env not in climb["environments"]:
        sys.exit(f"error: unknown environment {env!r}; {environments_path().name} defines: "
                 f"{', '.join(climb['environments'])}")
    return climb


def stack_output(cfn, stack, key):
    outs = cfn.describe_stacks(StackName=stack)["Stacks"][0].get("Outputs", [])
    for o in outs:
        if o["OutputKey"] == key:
            return o["OutputValue"]
    sys.exit(f"error: stack {stack} has no output {key}")


def find_user(cognito, pool_id, email):
    users = cognito.list_users(UserPoolId=pool_id, Filter=f'email = "{email}"')["Users"]
    if len(users) != 1:
        sys.exit(f"error: {len(users)} users with email {email} in {pool_id}")
    u = users[0]
    attrs = {a["Name"]: a["Value"] for a in u["Attributes"]}
    if u["UserStatus"] != "CONFIRMED" or not u["Enabled"]:
        sys.exit(f"error: {email} is {u['UserStatus']}{'' if u['Enabled'] else ', disabled'}")
    return attrs["sub"]


def scoped_session(admin, region, account, table, bucket, sub):
    """Temporary credentials that can only read/write this user's items and upload to this user's raw/ prefix."""
    policy = {
        "Version": "2012-10-17",
        "Statement": [
            {"Effect": "Allow", "Action": ["dynamodb:Query", "dynamodb:GetItem", "dynamodb:PutItem", "dynamodb:DeleteItem"],
             "Resource": f"arn:aws:dynamodb:{region}:{account}:table/{table}",
             "Condition": {"ForAllValues:StringEquals": {"dynamodb:LeadingKeys": [f"USER#{sub}"]}}},
            {"Effect": "Allow", "Action": "s3:PutObject", "Resource": f"arn:aws:s3:::{bucket}/raw/{sub}/*"},
        ],
    }
    c = admin.client("sts").get_federation_token(Name="climb-gpx-import", DurationSeconds=900,
                                                 Policy=json.dumps(policy))["Credentials"]
    return boto3.session.Session(aws_access_key_id=c["AccessKeyId"], aws_secret_access_key=c["SecretAccessKey"],
                                 aws_session_token=c["SessionToken"], region_name=region)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.strip().split("\n\n")[0],
                                epilog="\n\n".join(__doc__.strip().split("\n\n")[1:]),
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("env")
    p.add_argument("--profile", required=True, help="admin profile (looks the user up, mints scoped credentials)")
    p.add_argument("--email", required=True, help="the account to import into")
    p.add_argument("--force", action="store_true", help="import files even if that file name is already there")
    p.add_argument("--no-wait", action="store_true", help="don't wait for the analysis")
    p.add_argument("files", nargs="+")
    a = p.parse_args(argv)

    climb = climb_config(a.env)
    region, account = climb["region"], climb["account"]
    admin = boto3.session.Session(profile_name=a.profile, region_name=region)
    got = admin.client("sts").get_caller_identity()["Account"]
    if got != account:
        sys.exit(f"error: profile {a.profile} is account {got}, but the environments file expects {account}")
    pool_id = stack_output(admin.client("cloudformation"), f"ClimbAuthStack-{a.env}", "UserPoolId")
    table, bucket = f"climb-{a.env}", f"climb-data-{a.env}-{account}"
    sub = find_user(admin.client("cognito-idp"), pool_id, a.email)
    print(f"{a.email} -> user {sub} in {a.env} (table {table}, bucket {bucket})")

    store = AwsStore(table, bucket, region=region, session=scoped_session(admin, region, account, table, bucket, sub))
    service = ClimbService(store, reprocess_async=lambda user, ids: None)
    existing = {c["filename"] for c in store.list_climbs(sub)}
    new = []
    for f in a.files:
        path = Path(f)
        if path.suffix.lower() != ".gpx" or not path.is_file():
            print(f"skip {path.name}: not a .gpx file")
            continue
        if path.name in existing and not a.force:
            print(f"skip {path.name}: already in the account")
            continue
        data = path.read_bytes()
        if len(data) > MAX_UPLOAD_BYTES:
            print(f"skip {path.name}: larger than {MAX_UPLOAD_BYTES // 1048576} MB")
            continue
        pack = analyzer.pack_from_name(path.name)
        climb_item = service.create_upload(sub, {"filename": path.name, "label": path.stem.replace("_", " "),
                                                 "pack_weight_lb": pack})["climb"]
        try:
            store.put_object(raw_key(sub, climb_item["id"]), data, "application/gpx+xml")
        except ClientError:
            store.delete_climb(sub, climb_item["id"])  # don't leave an empty "uploading" climb behind
            raise
        new.append(climb_item["id"])
        print(f"imported {path.name}" + (f" ({pack} lb pack)" if pack else ""))

    if not new or a.no_wait:
        print(f"{len(new)} files imported.")
        return 0
    print(f"waiting for {len(new)} climbs to be analyzed…")
    pending, t0 = set(new), time.time()
    while pending and time.time() - t0 < 600:
        time.sleep(5)
        for c in store.list_climbs(sub):
            if c["climb_id"] in pending and c["status"] in ("READY", "FAILED"):
                pending.discard(c["climb_id"])
                print(f"  {c['status'].lower():6s} {c['filename']}" + (f": {c['error']}" if c.get("error") else ""))
    ready = len(new) - len(pending)
    print(f"{ready} of {len(new)} analyzed" + (f"; {len(pending)} still processing" if pending else "") + ".")
    return 0


if __name__ == "__main__":
    sys.exit(main())
