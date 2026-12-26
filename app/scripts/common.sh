# Shared helpers for deploy.sh and publish_web.sh. Source it; don't run it.
# Works with the bash 3.2 that ships with macOS.

APP="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PY="$APP/.venv/bin/python"
[[ -x "$PY" ]] || PY=python3

# Deployment settings: app/infra/environments.json, or the file CLIMB_ENVIRONMENTS_FILE names. Made absolute
# here so the CDK app (run from app/infra) reads the same file.
if [[ -n "${CLIMB_ENVIRONMENTS_FILE:-}" ]]; then
  case "$CLIMB_ENVIRONMENTS_FILE" in /*) ;; *) CLIMB_ENVIRONMENTS_FILE="$PWD/$CLIMB_ENVIRONMENTS_FILE" ;; esac
  export CLIMB_ENVIRONMENTS_FILE
fi

# Only the named profile may be used: drop any credentials already in the shell.
unset AWS_PROFILE AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN

die() { echo "error: $*" >&2; exit 1; }
usage() { echo "$USAGE" >&2; exit 2; }

# parse_args <env> --profile <name> [--yes] [extra...]  ->  ENV_NAME PROFILE ASSUME_YES EXTRA[]
parse_args() {
  ENV_NAME="${1:-}"
  [[ $# -gt 0 ]] && shift
  PROFILE=""
  ASSUME_YES=0
  EXTRA=()
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --profile) [[ $# -ge 2 ]] || usage; PROFILE="$2"; shift 2 ;;
      --yes) ASSUME_YES=1; shift ;;
      *) EXTRA+=("$1"); shift ;;
    esac
  done
  [[ -n "$ENV_NAME" && "$ENV_NAME" != -* && -n "$PROFILE" ]] || usage
  ctx account >/dev/null  # fails fast on a missing environments file or an environment it doesn't define
}

# ctx <key> | ctx env.<key>: a value from the environments file (climb_infra/config.py; lists joined with commas).
ctx() {
  PYTHONDONTWRITEBYTECODE=1 "$PY" - "$APP/infra" "$ENV_NAME" "$1" <<'EOF'
import sys
infra, env, key = sys.argv[1:]
sys.path.insert(0, infra)
from climb_infra.config import environments_path, read_environments
try:
    climb = read_environments()
except ValueError as e:
    sys.exit(f"error: {e}")
envs = climb["environments"]
if env not in envs:
    sys.exit(f"error: unknown environment {env!r}; {environments_path().name} defines: {', '.join(sorted(envs))}")
value = envs[env].get(key[4:], "") if key.startswith("env.") else climb[key]
print(",".join(value) if isinstance(value, list) else value)
EOF
}

# Sets CALLER_ARN; stops if the profile belongs to a different account than the environments file.
check_identity() {
  local want got
  want="$(ctx account)"
  CALLER_ARN="$(aws sts get-caller-identity --profile "$PROFILE" --query Arn --output text)" \
    || die "could not use AWS profile '$PROFILE'"
  got="$(echo "$CALLER_ARN" | cut -d: -f5)"
  [[ "$got" == "$want" ]] || die "profile '$PROFILE' is account $got, but the environments file expects $want"
}

confirm() {
  [[ "$ASSUME_YES" -eq 1 ]] && return 0
  local answer=""
  read -r -p "$1 [y/N] " answer || true
  [[ "$answer" == "y" || "$answer" == "Y" ]] || die "cancelled"
}

# CI mode (CLIMB_CI=1, set by the GitHub workflow): print less, because Actions logs are public. It changes
# only what the scripts print, never credentials or prompts.
ci_mode() { [[ "${CLIMB_CI:-}" == 1 ]]; }

# ci_redact: stdin to stdout with every ARN replaced by <arn>.
ci_redact() { sed -E 's#arn:aws[a-z-]*:[^[:space:]"]*#<arn>#g'; }

# ci_filter: from `cdk deploy` output, only the progress, result and AnalyzerBuild lines, ARNs redacted.
ci_filter() {
  { grep -E '✅|❌|deploying\.\.\.|\(no changes\)|Deployment time|Total time|\.AnalyzerBuild = ' || true; } | ci_redact
}
