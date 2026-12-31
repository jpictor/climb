#!/usr/bin/env bash
# Deploy the Climb stacks (Data, Auth, Weather, Api, Web) for one environment.
#
#   app/scripts/deploy.sh <env> --profile <aws-profile> [--yes] [extra cdk deploy args]
#   app/scripts/deploy.sh dev --profile climb-deployer
#   app/scripts/deploy.sh prod --profile climb-deployer -c permissionsBoundaryArn=arn:aws:iam::...
#
# Builds the Lambda bundle and the Rust weather Lambdas, then runs `cdk deploy --all`.
# CDK stops and asks before any IAM or security change. --yes skips both questions (for
# unattended runs; review `npx cdk diff` first). The account needs `cdk bootstrap` once per region.
# Site files are published separately with app/scripts/publish_web.sh.
set -euo pipefail
USAGE="usage: app/scripts/deploy.sh <env> --profile <aws-profile> [--yes] [extra cdk deploy args]"
source "$(dirname "$0")/common.sh"
parse_args "$@"
check_identity

REGION="$(ctx region)"
PROVIDERS="$(ctx env.identityProviders)"

if [[ -n "$PROVIDERS" ]]; then
  # CloudFormation reads the social sign-in credentials from this secret during the deploy.
  SECRET="climb/$ENV_NAME/identity-providers"
  if ! err="$(aws secretsmanager describe-secret --profile "$PROFILE" --region "$REGION" \
                --secret-id "$SECRET" 2>&1 >/dev/null)"; then
    if echo "$err" | grep -q ResourceNotFoundException; then
      die "secret $SECRET does not exist yet; create it first (see README.md, 'Social sign-in')"
    fi
    if ci_mode; then
      echo "warning: could not check secret $SECRET with this profile: $err" | ci_redact >&2
    else
      echo "warning: could not check secret $SECRET with this profile: $err" >&2
    fi
  fi
fi

SIGN_IN="${PROVIDERS:-no social providers}"
[[ "$(ctx env.allowEmailSignIn)" == "False" ]] || SIGN_IN="$SIGN_IN, email"
echo "Environment:  $ENV_NAME  ->  https://$(ctx env.domain)"
if ci_mode; then
  echo "Account:      (not shown in CI)  $REGION"
else
  echo "Account:      $(ctx account)  $REGION"
  echo "Deploying as: $CALLER_ARN"
fi
echo "Sign-in:      $SIGN_IN"
confirm "Deploy?"

"$APP/scripts/build_lambda.sh"
"$APP/scripts/build_rust_lambda.sh"

cd "$APP/infra"
[[ -x node_modules/.bin/cdk ]] || npm ci --no-audit --no-fund
export CDK_DISABLE_CLI_TELEMETRY=true JSII_SILENCE_WARNING_UNTESTED_NODE_VERSION=1
APPROVAL=broadening
[[ "$ASSUME_YES" -eq 1 ]] && APPROVAL=never
if ci_mode; then
  # CDK's full output names ARNs, physical resource IDs and stack outputs: keep it in a temp file and print
  # only the progress and result lines (and, on failure, the error lines).
  log="$(mktemp)"
  status=0
  npx cdk deploy --all -c environment="$ENV_NAME" --profile "$PROFILE" --progress events \
    --require-approval "$APPROVAL" ${EXTRA[@]+"${EXTRA[@]}"} > "$log" 2>&1 || status=$?
  ci_filter < "$log"
  if [[ "$status" -ne 0 ]]; then
    { grep -E 'FAILED|[Ee]rror|❌' "$log" || true; } | tail -n 40 | ci_redact
  fi
  rm -f "$log"
  [[ "$status" -eq 0 ]] || exit "$status"
else
  npx cdk deploy --all -c environment="$ENV_NAME" --profile "$PROFILE" \
    --require-approval "$APPROVAL" ${EXTRA[@]+"${EXTRA[@]}"}
fi

echo
echo "Infrastructure deployed. Publish the site next:"
echo "  app/scripts/publish_web.sh $ENV_NAME --profile $PROFILE"
