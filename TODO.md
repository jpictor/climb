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

## Privacy controls before more users

The site stores GPS tracks, heart rate, body weight and birth year. Heart rate may count as health data under laws
such as Washington's My Health My Data Act, which has consent and deletion rules; get that checked before the site
opens to more users.

1. **A working privacy contact.** The privacy page lists `privacy@pictorlabs.com`, but pictorlabs.com has no MX
   record, so mail to it bounces. Set up receiving (Amazon SES inbound forwarding to the maintainer's mailbox, or
   Google Workspace) and reply as that address.
2. **Privacy zones:** hide the part of a public track near a chosen location (home), on the map and in exported data.
3. **Per-climb visibility:** today a profile is all public or all private.
4. **Hide body numbers publicly:** an owner setting to keep heart rate, weight and the numbers derived from them off
   public pages.
5. **Full account deletion:** "Delete my data" keeps the Cognito sign-in account and its place under the cap.
6. **Verified deletion:** deletion can report success while S3 objects remain, because DeleteObjects errors aren't
   checked (code audit finding CODE-002).
7. **Data export:** a download of everything the site holds for an account.
8. **Consent at sign-up** for processing health data, and an updated privacy policy to match.
