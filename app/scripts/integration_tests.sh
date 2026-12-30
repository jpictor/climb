#!/usr/bin/env bash
# Integration tests against a released site. release.yml runs them as "integration-tests (dev)" after the dev
# release, and prod is released only if they pass:
#
#   app/scripts/integration_tests.sh <env> [--site https://<domain>]
#   app/scripts/integration_tests.sh dev
#
# Read-only and credential-free: plain HTTPS requests to the public site, no AWS access, no sign-in, nothing
# written. Without --site, the site comes from the environments file (as for release.sh); the workflow passes
# --site, since that job has neither the file nor any secret.
set -euo pipefail
USAGE="usage: app/scripts/integration_tests.sh <env> [--site https://<domain>]"
source "$(dirname "$0")/common.sh"
ENV_NAME="${1:-}"
[[ -n "$ENV_NAME" && "$ENV_NAME" != -* ]] || usage
shift
SITE=""
SITE_GIVEN=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --site) [[ $# -ge 2 ]] || usage; SITE="$2"; SITE_GIVEN=1; shift 2 ;;
    *) usage ;;
  esac
done
[[ "$SITE_GIVEN" -eq 1 ]] || SITE="https://$(ctx env.domain)"
[[ "$SITE" =~ ^https://[a-z0-9.-]+$ ]] || die "the site must be https://<domain>, got \"$SITE\""
echo "== integration tests: $ENV_NAME ($SITE)"
PASSED=0
# expect <path> <status> [text the body must contain]
expect() {
  local body code
  body="$(mktemp)"
  code="$(curl -sS -o "$body" -w '%{http_code}' --max-time 20 "$SITE$1")" || code="error"
  if [[ "$code" != "$2" ]] || { [[ -n "${3:-}" ]] && ! grep -q -- "$3" "$body"; }; then
    rm -f "$body"
    die "$1 answered $code, expected $2${3:+ with \"$3\"}"
  fi
  rm -f "$body"
  PASSED=$((PASSED + 1))
  echo "ok  $1 -> $code"
}
# --- Smoke checks (read-only) --------------------------------------------------------------------------
expect / 200 '<div id="root">'
expect /config.json 200 '"mode": "cognito"'
expect /api/public/people 200 '"people"'
expect /api/me 401   # signed-in routes need a token
# --- END-TO-END TESTS GO HERE --------------------------------------------------------------------------
# Placeholder (TODO.md, "Integration tests"). Real end-to-end tests (sign-up, upload, analysis, report) will
# be added here. Anything that needs credentials or writes data must get its own design first: this job
# runs with no AWS credentials and no secrets, and its log is public.
# -------------------------------------------------------------------------------------------------------
echo "$PASSED checks passed."
