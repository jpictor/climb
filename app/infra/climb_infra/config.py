"""
Per-environment settings, read from app/infra/environments.json (git-ignored: copy
environments.example.json to start). The CLIMB_ENVIRONMENTS_FILE environment variable overrides the path.
"""

import json
import os
import re
from dataclasses import dataclass
from pathlib import Path

INFRA = Path(__file__).resolve().parents[1]
ENVIRONMENTS_FILE = INFRA / "environments.json"
EXAMPLE_FILE = INFRA / "environments.example.json"
ENVIRONMENTS_ENV_VAR = "CLIMB_ENVIRONMENTS_FILE"

PROVIDERS = ("Google", "Facebook", "SignInWithApple", "LoginWithAmazon")
EMAIL_RE = re.compile(r"^[^@\s]+@[^@\s]+\.[^@\s]+$")
SYSOP_GROUP = "sysop"   # must match SYSOP_GROUP in app/backend/climb_api/http.py
# Sign-in callback of the research CLI (research/climb_lab/config.py, REDIRECT_URI): a one-shot
# server on the researcher's own machine. Cognito allows plain http only for localhost.
RESEARCH_CALLBACK_URL = "http://localhost:53917/callback"


@dataclass(frozen=True)
class ClimbConfig:
    env_name: str
    account: str
    region: str
    hosted_zone_id: str
    zone_name: str
    certificate_arn: str
    domain: str
    cognito_domain_prefix: str
    identity_providers: tuple
    allow_email_sign_in: bool
    retain_data: bool
    ses_from_email: str = ""   # empty: Cognito's built-in sender
    research_client: bool = False   # sign-in client for the research CLI (research/climb-lab)
    sysops: tuple = ()              # emails of existing accounts to put in the sysop group
    max_users: int = 0              # sign-up closes once the user pool holds this many accounts (0: no cap)
    alarm_emails: tuple = ()        # who gets an email when an alarm goes off (each confirms once)
    permissions_boundary_arn: str = ""

    @property
    def site_origin(self):
        return f"https://{self.domain}"

    @property
    def idp_secret_name(self):
        """Secrets Manager secret holding the social sign-in client IDs and secrets."""
        return f"climb/{self.env_name}/identity-providers"

    def name(self, part):
        """Globally unique resource name, e.g. climb-data-dev-111111111111."""
        return f"climb-{part}-{self.env_name}-{self.account}"


def environments_path():
    """$CLIMB_ENVIRONMENTS_FILE when set, else app/infra/environments.json."""
    override = os.environ.get(ENVIRONMENTS_ENV_VAR, "").strip()
    return Path(override).expanduser().resolve() if override else ENVIRONMENTS_FILE


def read_environments():
    """The environments file as a dict: account, region, zone, certificate, and "environments"."""
    path = environments_path()
    if not path.is_file():
        raise ValueError(f"no environments file at {path}. Copy {EXAMPLE_FILE.name} to {ENVIRONMENTS_FILE.name} "
                         f"in {INFRA} and fill in your account, zone, certificate and sites, "
                         f"or point {ENVIRONMENTS_ENV_VAR} at one")
    try:
        root = json.loads(path.read_text())
    except ValueError as e:
        raise ValueError(f"{path} is not valid JSON: {e}") from None
    if not isinstance(root, dict) or not isinstance(root.get("environments"), dict):
        raise ValueError(f'{path} needs an "environments" object (see {EXAMPLE_FILE.name})')
    return root


def load_config(app, env_name):
    root = read_environments()
    envs = root["environments"]
    if env_name not in envs:
        raise ValueError(f"unknown environment {env_name!r}; expected one of {sorted(envs)}")
    e = envs[env_name]
    providers = tuple(e.get("identityProviders") or ())
    bad = [p for p in providers if p not in PROVIDERS]
    if bad:
        raise ValueError(f"unknown identity providers {bad}; supported: {PROVIDERS}")
    if not providers and not e.get("allowEmailSignIn", True):
        raise ValueError("enable at least one identity provider or email sign-in")
    zone = root["zoneName"]
    domain = e["domain"]
    sub = domain[: -len(zone) - 1] if domain.endswith("." + zone) else None
    if not sub or "." in sub:
        # The certificate is a wildcard for the zone (*.<zoneName>), which covers exactly one label.
        raise ValueError(f"{domain} must be a single-level subdomain of {zone} (e.g. climb-dev.{zone}) "
                         f"to be covered by the wildcard certificate")
    ses_from = (e.get("sesFromEmail") or "").strip()
    if ses_from and not ses_from.endswith("@" + zone):
        # The verified SES identity is the zone's domain, so only its addresses can send.
        raise ValueError(f"sesFromEmail {ses_from!r} must be an address at {zone}")
    sysops = tuple(s.strip().lower() for s in (e.get("sysops") or ()))
    bad = [s for s in sysops if not EMAIL_RE.match(s)]
    if bad:
        raise ValueError(f"sysops must be email addresses of existing accounts: {bad}")
    alarm_emails = tuple(s.strip().lower() for s in (e.get("alarmEmails") or ()))
    bad = [s for s in alarm_emails if not EMAIL_RE.match(s)]
    if bad:
        raise ValueError(f"alarmEmails must be email addresses: {bad}")
    max_users = e.get("maxUsers")
    if max_users is not None and (isinstance(max_users, bool) or not isinstance(max_users, int) or max_users < 1):
        raise ValueError(f"maxUsers must be a whole number of at least 1, not {max_users!r} "
                         "(leave it out for no cap)")
    return ClimbConfig(
        env_name=env_name,
        account=root["account"],
        region=root["region"],
        hosted_zone_id=root["hostedZoneId"],
        zone_name=zone,
        certificate_arn=root["certificateArn"],
        domain=domain,
        cognito_domain_prefix=e["cognitoDomainPrefix"],
        identity_providers=providers,
        allow_email_sign_in=bool(e.get("allowEmailSignIn", True)),
        retain_data=bool(e.get("retainData", True)),
        ses_from_email=ses_from,
        research_client=bool(e.get("researchClient", False)),
        sysops=sysops,
        max_users=max_users or 0,
        alarm_emails=alarm_emails,
        permissions_boundary_arn=app.node.try_get_context("permissionsBoundaryArn") or "",
    )
