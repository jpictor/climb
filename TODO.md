# TODO

## Rust weather core (R0/R1), open review findings

The R0/R1 slice in `app/rust/` passed ten fix-and-review rounds but is not approved. The last independent
review left these two findings; the review itself is in the maintainer's private archive
(`climb-private/agents-archive/rust-weather-core-assets/reviews/independent-review.txt`). Both are about
rejecting malformed input safely; neither affects real GPX tracks. Fix both before Stage R2 (deploying the
weather Lambdas to dev).

1. **Dot-only subjects in storage keys.** `valid_subject` in `app/rust/crates/climb-contracts/src/compat.rs`
   accepts a subject of exactly `.` or `..`, so `raw_key` and `result_key` build keys like `raw/../<id>.gpx`, and
   `ReprocessEvent` accepts the same subject. S3 stores these as literal names, but a filesystem store could read
   them as parent-directory traversal. Reject `.` and `..`, and add tests for raw, result and reprocess keys.

2. **Epoch arithmetic overflow.** The segment input accepts any `i64` epoch and only checks that start is before
   end. An interval from `i64::MIN` to `i64::MAX` passes, then overflows the midpoint, duration, gap,
   interpolation and age calculations (`engine.rs`, `alignment.rs`, `segment.rs`): a panic in debug builds,
   silent wrapping in release builds. Validate the representable range, use checked arithmetic, return a
   structured error (`invalid_segment_input` or `segment_failed`), and test both `i64` extremes in debug and
   release modes.

Gate after fixing: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`, release build, aarch64 check, the fixture scan, then an independent re-review.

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

A comment above `DevRole` in `github-deploy-roles.yaml` still says prod is guarded by a required reviewer. Fix it
with the next change to that file; a comment-only edit needs no stack update.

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
