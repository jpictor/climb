#!/usr/bin/env bash
# Build the frontend and publish it to an environment's site bucket.
#
#   app/scripts/publish_web.sh <env> --profile <aws-profile> [--yes]
#
# Reads the Cognito IDs, bucket and distribution from the deployed stacks, writes
# config.json for that environment, uploads (hashed assets first, cached for a year;
# index.html and config.json revalidated on every load), then invalidates CloudFront.
set -euo pipefail
USAGE="usage: app/scripts/publish_web.sh <env> --profile <aws-profile> [--yes]"
source "$(dirname "$0")/common.sh"
parse_args "$@"
[[ ${#EXTRA[@]} -eq 0 ]] || usage
check_identity
REGION="$(ctx region)"

# output <stack> <key>: one CloudFormation stack output.
output() {
  local value
  value="$(aws cloudformation describe-stacks --profile "$PROFILE" --region "$REGION" --stack-name "$1" \
             --query "Stacks[0].Outputs[?OutputKey=='$2'].OutputValue | [0]" --output text)" \
    || die "could not read stack $1 (run deploy.sh first)"
  [[ -n "$value" && "$value" != "None" ]] || die "stack $1 has no output $2"
  echo "$value"
}

# optional_output <stack> <key>: a stack output, or empty when the stack doesn't have it (older deploys).
optional_output() {
  local value
  value="$(aws cloudformation describe-stacks --profile "$PROFILE" --region "$REGION" --stack-name "$1" \
             --query "Stacks[0].Outputs[?OutputKey=='$2'].OutputValue | [0]" --output text)" \
    || die "could not read stack $1 (run deploy.sh first)"
  [[ "$value" == "None" ]] && value=""
  echo "$value"
}

AUTH="ClimbAuthStack-$ENV_NAME"
WEB="ClimbWebStack-$ENV_NAME"
POOL_ID="$(output "$AUTH" UserPoolId)"
CLIENT_ID="$(output "$AUTH" UserPoolClientId)"
RESEARCH_CLIENT_ID="$(optional_output "$AUTH" ResearchClientId)"
HOSTED_UI="$(output "$AUTH" HostedUiUrl)"
PROVIDERS="$(output "$AUTH" IdentityProviders)"
ALLOW_EMAIL="$(output "$AUTH" AllowEmailSignIn)"
BUCKET="$(output "$WEB" SiteBucketName)"
DIST_ID="$(output "$WEB" DistributionId)"
SITE_URL="$(output "$WEB" SiteUrl)"

cd "$APP/frontend"
npm ci --no-audit --no-fund
npm run build

# The build copies public/config.json (local dev mode); replace it with this environment's settings.
# researchClientId (when the environment has one) is how research/climb-lab finds its sign-in client.
"$PY" - "$REGION" "$POOL_ID" "$CLIENT_ID" "$HOSTED_UI" "$PROVIDERS" "$ALLOW_EMAIL" "$RESEARCH_CLIENT_ID" \
  > dist/config.json <<'EOF'
import json, sys
region, pool, client, hosted_ui, providers, allow_email, research_client = sys.argv[1:]
cfg = {
    "mode": "cognito",
    "region": region,
    "userPoolId": pool,
    "clientId": client,
    "cognitoDomain": hosted_ui,
    "providers": [] if providers in ("", "none") else providers.split(","),
    "allowEmail": allow_email == "true",
}
if research_client not in ("", "none"):
    cfg["researchClientId"] = research_client
print(json.dumps(cfg, indent=2))
EOF
grep -q '"mode": "cognito"' dist/config.json || die "dist/config.json was not written"

echo "Site:   $SITE_URL"
if ci_mode; then
  echo "Config: dist/config.json written"
else
  echo "Bucket: s3://$BUCKET   Distribution: $DIST_ID"
  echo "Config:"
  cat dist/config.json
fi
confirm "Publish?"

aws s3 sync dist/assets "s3://$BUCKET/assets" --profile "$PROFILE" --region "$REGION" --only-show-errors \
  --cache-control "public,max-age=31536000,immutable"
# Old hashed assets stay in place, so pages already open keep working.
aws s3 sync dist "s3://$BUCKET" --profile "$PROFILE" --region "$REGION" --only-show-errors \
  --exclude "assets/*" --cache-control "no-cache" --delete
INVALIDATION="$(aws cloudfront create-invalidation --profile "$PROFILE" --distribution-id "$DIST_ID" \
                  --paths "/*" --query Invalidation.Id --output text)"

if ci_mode; then
  echo "Published. CloudFront invalidation started; then open $SITE_URL"
else
  echo "Published. CloudFront invalidation $INVALIDATION takes a minute or two; then open $SITE_URL"
fi
