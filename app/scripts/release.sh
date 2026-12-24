#!/usr/bin/env bash
# Release the current code to one environment, for every account on it:
#
#   app/scripts/release.sh <env> --profile <aws-profile> [--yes]
#   app/scripts/release.sh dev --profile climb-deployer
#
# 1. deploy.sh builds the Lambda bundle and deploys the stacks. When analyzer.py changed, the deploy
#    starts a re-analysis of every outdated climb in every account (ReanalyzeOnDeploy in api_stack.py).
#    Climbs keep their results until the new ones replace them.
# 2. publish_web.sh builds and publishes the website.
# 3. reanalysis_status.py --wait follows the re-analysis until no climb is queued (counts only, read-only).
# 4. Smoke checks: the site, its config and the API answer as they should.
#
# Without --yes, deploy.sh and publish_web.sh each ask before they change anything, and CDK asks before
# IAM or security changes. Report and conditioning changes need no re-analysis: they're worked out when
# the report is read, so step 3 finds nothing to wait for.
set -euo pipefail
USAGE="usage: app/scripts/release.sh <env> --profile <aws-profile> [--yes]"
source "$(dirname "$0")/common.sh"
parse_args "$@"
[[ ${#EXTRA[@]} -eq 0 ]] || usage
check_identity
YES=()
[[ "$ASSUME_YES" -eq 1 ]] && YES=(--yes)
SITE="https://$(ctx env.domain)"

echo "== 1/4 deploy"
"$APP/scripts/deploy.sh" "$ENV_NAME" --profile "$PROFILE" ${YES[@]+"${YES[@]}"}
echo
echo "== 2/4 publish the site"
"$APP/scripts/publish_web.sh" "$ENV_NAME" --profile "$PROFILE" ${YES[@]+"${YES[@]}"}
echo
echo "== 3/4 re-analysis"
STATUS=0
"$PY" "$APP/scripts/reanalysis_status.py" "$ENV_NAME" --profile "$PROFILE" --wait || STATUS=$?
echo
echo "== 4/4 smoke checks"
# expect <url> <status> [text the body must contain]
expect() {
  local body code
  body="$(mktemp)"
  code="$(curl -sS -o "$body" -w '%{http_code}' --max-time 20 "$1")" || code="error"
  if [[ "$code" != "$2" ]] || { [[ -n "${3:-}" ]] && ! grep -q -- "$3" "$body"; }; then
    rm -f "$body"
    die "$1 answered $code, expected $2${3:+ with \"$3\"}"
  fi
  rm -f "$body"
  echo "ok  $1 -> $code"
}
expect "$SITE/" 200 '<div id="root">'
expect "$SITE/config.json" 200 '"mode": "cognito"'
expect "$SITE/api/public/people" 200 '"people"'
expect "$SITE/api/me" 401   # signed-in routes need a token

echo
case "$STATUS" in
  0) echo "Released to $SITE. Every analyzed climb is on the deployed analyzer build." ;;
  1) echo "Released to $SITE, but some climbs aren't on the new analyzer build (see above and the Sysop page)." ;;
  *) echo "Released to $SITE, but the re-analysis hadn't finished; check the Sysop page." ;;
esac
exit "$STATUS"
