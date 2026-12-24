"""Environments, local paths and the sign-in callback address."""

import os
from pathlib import Path

# Site origin per environment; the API is at <origin>/api and sign-in settings at <origin>/config.json.
# The defaults are the maintainer's sites; CLIMB_LAB_SITE_DEV, CLIMB_LAB_SITE_PROD and CLIMB_LAB_SITE_LOCAL
# point an environment at another deployment.
_DEFAULT_SITES = {
    "dev": "https://climb-dev.pictorlabs.com",
    "prod": "https://climb.pictorlabs.com",
    "local": "http://127.0.0.1:8787",   # app/backend/local_server.py: no sign-in, acts as the local dev user
}
ENVIRONMENTS = {env: (os.environ.get(f"CLIMB_LAB_SITE_{env.upper()}") or url).rstrip("/")
                for env, url in _DEFAULT_SITES.items()}
DEFAULT_ENV = os.environ.get("CLIMB_LAB_ENV", "dev")

# Must match the research client's callback URL in app/infra/climb_infra/auth_stack.py.
CALLBACK_PORT = 53917
CALLBACK_PATH = "/callback"
REDIRECT_URI = f"http://localhost:{CALLBACK_PORT}{CALLBACK_PATH}"

RESEARCH_DIR = Path(__file__).resolve().parents[1]
DATA_DIR = Path(os.environ.get("CLIMB_LAB_DATA", RESEARCH_DIR / "data"))
TOKEN_DIR = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "climb-lab"
USER_AGENT = "climb-lab/0.1"


def site(env):
    if env not in ENVIRONMENTS:
        raise SystemExit(f"unknown environment {env!r}; use one of: {', '.join(ENVIRONMENTS)}")
    return ENVIRONMENTS[env]


def data_dir(env):
    return DATA_DIR / env
