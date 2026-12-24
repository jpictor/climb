"""
Cognito pre sign-up trigger: closes sign-up once the user pool holds MAX_USERS accounts
(maxUsers in app/infra/cdk.json).

Every account counts, whatever its state: confirmed or not, enabled or not. A sign-up that
was never confirmed keeps its place until someone deletes it in the Cognito console (the
Sysop page lists each account's status). Signing up with an email address and a first
sign-in with a social provider are turned away at the cap. Accounts an operator creates
on purpose (AdminCreateUser) are let through, and they count too.

Cognito shows the error on the sign-up page as "PreSignUp failed with error <message>.".
Two sign-ups racing for the last place can both get in: the cap keeps the site small, it
isn't exact.
"""

import os

import boto3

MAX_USERS = int(os.environ["MAX_USERS"])
CAPPED = ("PreSignUp_SignUp", "PreSignUp_ExternalProvider")
FULL = f"Climb is limited to {MAX_USERS} accounts for now, and they're all taken"

_idp = boto3.client("cognito-idp")


def count_accounts(pool_id, stop_at):
    """Accounts in the user pool, counted no further than the first page that reaches stop_at."""
    n, kwargs = 0, {"UserPoolId": pool_id, "Limit": 60, "AttributesToGet": ["sub"]}
    while True:
        r = _idp.list_users(**kwargs)
        n += len(r.get("Users", []))
        if n >= stop_at or not r.get("PaginationToken"):
            return n
        kwargs["PaginationToken"] = r["PaginationToken"]


def handler(event, context):
    if event.get("triggerSource") in CAPPED and count_accounts(event["userPoolId"], MAX_USERS) >= MAX_USERS:
        print(f"sign-up turned away: {MAX_USERS} accounts already")
        raise Exception(FULL)
    return event
