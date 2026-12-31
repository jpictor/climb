# TODO

## Pipeline IAM hardening

The GitHub release roles (`app/infra/github-deploy-roles.yaml`, README "Continuous delivery") are scoped to
their environment where IAM allows, but they share the account's CDK bootstrap roles with each other and with
`climb-deployer`. Today prod is protected from the dev side by GitHub settings (main only, prod only after dev's
release and integration tests pass, no credentials for pull requests), not by IAM.

1. **A separate CDK bootstrap qualifier for prod**, so the dev release role can't assume the roles that deploy
   prod. This changes the four stacks' synthesizer and needs a bootstrap of its own.
2. **Narrow the bootstrap CloudFormation execution policy** (`cdk bootstrap --cloudformation-execution-policies`)
   to the services Climb uses, instead of AdministratorAccess.
3. **Drop the lookup role from the release roles.** It's ReadOnlyAccess account-wide, so the dev role can read
   prod's table and data bucket. Instead give each role `dynamodb:Scan` on its own table only, limited by IAM
   conditions to the attributes `reanalysis_status.py` reads, with a CI-only flag in the script that reads the
   table with the profile's own credentials.

## Integration tests

`app/scripts/integration_tests.sh` (job `integration-tests (dev)` in `release.yml`, which gates prod) is a
placeholder: read-only smoke checks of the public dev site. Replace it with real end-to-end tests (sign-up, upload,
analysis, report) in its marked section; they'll block prod the same way. Tests that need credentials or write data need a design first: the job has no
AWS credentials or secrets, and its log is public.

## Privacy controls before more users

The site stores GPS tracks, heart rate, body weight and birth year. Heart rate may count as health data under laws
such as Washington's My Health My Data Act, which has consent and deletion rules; get that checked before the site
opens to more users.

1. **Privacy zones:** hide the part of a public track near a chosen location (home), on the map and in exported data.
2. **Per-climb visibility:** today a profile is all public or all private.
3. **Hide body numbers publicly:** an owner setting to keep heart rate, weight and the numbers derived from them off
   public pages.
4. **Full account deletion:** "Delete my data" keeps the Cognito sign-in account and its place under the cap.
5. **Verified deletion:** deletion can report success while S3 objects remain, because DeleteObjects errors aren't
   checked (code audit finding CODE-002).
6. **Data export:** a download of everything the site holds for an account.
7. **Consent at sign-up** for processing health data, and an updated privacy policy to match.
## Weather
1. **Same-day SNOTEL needs a refresh:** SNOTEL days are cached only once final (32 h after 00:00 UTC), so a climb
   uploaded the same day gets its estimate without station data. The owner's "Refresh estimate" adds it later;
   an automatic re-enrichment once the day is final would remove that step.
2. **HGT oracle:** the HRRR surface-height decoding has no retained public fixture or numerical oracle (the fixture
   size cap rules one out). Production relies on the decoder's range check and grid validation only.
3. **NCEI:** deferred; only its contract and cache key exist.
## Better weather estimates
Ideas from planning (Jay); none of it is in the first weather release's scope.
1. **Snow surface estimates** (crust, slush, powder, refreeze) from 48-72 h of history before each climb:
   temperature, precipitation and precipitation type every 3 h.
2. **Alaska coverage:** HRRR-Alaska, IMS and VIIRS/MODIS snow cover, Alaska SNOTEL.
3. **RTMA/URMA** as the source for past weather.
4. **Satellite snow cover** as a check on the snow line.
5. **The Randolph Glacier Inventory** to separate glaciers from seasonal snow.
6. **Lower-48 coverage:** HRRR and SNODAS for the whole contiguous US, SNOTEL where stations exist. Today climbs
   outside pnw-v1 (Washington, Oregon and Idaho plus about half a degree) get OUTSIDE_COVERAGE.
