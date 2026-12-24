#!/usr/bin/env python3
"""
Store social sign-in credentials for one environment in AWS Secrets Manager
(secret climb/<env>/identity-providers). You type the values at prompts (secrets are
hidden), so they never land in shell history, process lists, chat, or files. Keys
already stored for other providers are kept.

    app/.venv/bin/python app/scripts/set_sign_in_keys.py dev --profile default google facebook

Providers: google, facebook, apple, amazon. Afterwards, list the providers under
"identityProviders" for the environment in app/infra/environments.json, then run deploy.sh and
publish_web.sh.
"""

import argparse
import getpass
import json
import os
import sys
from pathlib import Path

import boto3
from botocore.exceptions import ClientError

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "infra"))

from climb_infra.config import environments_path, read_environments  # noqa: E402

# provider -> (name in the environments file, [(secret key, prompt, kind)]); kind: "id" shown, "secret" hidden, "file" read from a path
PROVIDERS = {
    "google": ("Google", [
        ("google_client_id", "Google client ID", "id"),
        ("google_client_secret", "Google client secret", "secret"),
    ]),
    "facebook": ("Facebook", [
        ("facebook_app_id", "Facebook app ID", "id"),
        ("facebook_app_secret", "Facebook app secret", "secret"),
    ]),
    "apple": ("SignInWithApple", [
        ("apple_services_id", "Apple Services ID (identifier, e.g. com.pictorlabs.climb.signin)", "id"),
        ("apple_team_id", "Apple team ID", "id"),
        ("apple_key_id", "Apple key ID", "id"),
        ("apple_private_key", "Path to the Apple .p8 key file", "file"),
    ]),
    "amazon": ("LoginWithAmazon", [
        ("amazon_client_id", "Amazon client ID", "id"),
        ("amazon_client_secret", "Amazon client secret", "secret"),
    ]),
}


def ask(prompt, kind):
    while True:
        if kind == "secret":
            value = getpass.getpass(f"{prompt} (hidden): ").strip()
        else:
            value = input(f"{prompt}: ").strip()
        if kind == "file" and value:
            path = Path(value).expanduser()
            if not path.is_file():
                print(f"  no file at {path}")
                continue
            value = path.read_text().strip()
            if not value.startswith("-----BEGIN PRIVATE KEY-----"):
                print("  that file doesn't look like an Apple .p8 private key")
                continue
        if value:
            return value
        print("  a value is required")


def merge_into_secret(client, name, env, new_values):
    """Create the secret, or add new_values to it while keeping keys for other providers."""
    try:
        current = json.loads(client.get_secret_value(SecretId=name)["SecretString"] or "{}")
    except ClientError as e:
        if e.response["Error"]["Code"] != "ResourceNotFoundException":
            raise
        client.create_secret(
            Name=name, SecretString=json.dumps(new_values),
            Description=f"Climb {env}: social sign-in client IDs and secrets",
            Tags=[{"Key": "app", "Value": "climb"}, {"Key": "environment", "Value": env}],
        )
        return "created", sorted(new_values)
    current.update(new_values)
    client.put_secret_value(SecretId=name, SecretString=json.dumps(current))
    return "updated", sorted(current)


def main(argv=None):
    p = argparse.ArgumentParser(description="Store social sign-in credentials in Secrets Manager")
    p.add_argument("env", help="environment from app/infra/environments.json, e.g. dev")
    p.add_argument("--profile", required=True, help="AWS profile allowed to write climb/* secrets")
    p.add_argument("providers", nargs="+", choices=sorted(PROVIDERS))
    args = p.parse_args(argv)

    try:
        climb = read_environments()
    except ValueError as e:
        sys.exit(f"error: {e}")
    if args.env not in climb["environments"]:
        sys.exit(f"error: unknown environment {args.env!r}; {environments_path().name} defines "
                 f"{', '.join(sorted(climb['environments']))}")
    if not sys.stdin.isatty():
        sys.exit("error: run this in a terminal; it prompts for the values")

    for var in ("AWS_PROFILE", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN"):
        os.environ.pop(var, None)  # only the named profile may be used
    session = boto3.Session(profile_name=args.profile, region_name=climb["region"])
    account = session.client("sts").get_caller_identity()["Account"]
    if account != climb["account"]:
        sys.exit(f"error: profile {args.profile!r} is account {account}, but the environments file expects {climb['account']}")

    values = {}
    for prov in dict.fromkeys(args.providers):
        print(f"\n{PROVIDERS[prov][0]}")
        for key, prompt, kind in PROVIDERS[prov][1]:
            values[key] = ask(prompt, kind)

    name = f"climb/{args.env}/identity-providers"
    action, keys = merge_into_secret(session.client("secretsmanager"), name, args.env, values)
    names = [PROVIDERS[prov][0] for prov in dict.fromkeys(args.providers)]
    print(f"\n{action.capitalize()} secret {name}; it now holds: {', '.join(keys)}")
    print(f'Next: set "identityProviders" for {args.env} in {environments_path()} to include {json.dumps(names)}, '
          f"then run deploy.sh and publish_web.sh for {args.env}.")


if __name__ == "__main__":
    main()
