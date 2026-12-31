# Climb

GPX analysis for alpine climbs and scrambles: moving vertical speed, heart-rate economy, pack load,
cardiac drift, daylight, and season-long trends on repeated routes. Runs as a command-line report and
as a web app, with a research workbench that works against your data in the app. The maintainer's own
deployment runs at https://climb.pictorlabs.com (and https://climb-dev.pictorlabs.com for testing).

| Path | What it is |
| --- | --- |
| `src/` | Command-line analyzer (`alpine_fitness_analyzer_v5.py`; v3 and v4 kept for comparison) and `run_report.py`, which builds the static report in `report/` |
| `test-data/` | The test set: 39 real GPS tracks recorded by the maintainer (timestamps, elevation and heart rate), published with his consent. Pack weight comes from the filename, e.g. `Mt_Si_40_lbs_Pack.gpx` |
| `app/backend/` | `climb_core` (analysis and report, numpy only), `climb_api` (API and processor Lambdas), `climb_auth` (Cognito sign-up trigger), `local_server.py` |
| `app/frontend/` | React + TypeScript site (Vite); the climb page's map and terrain editor use Leaflet |
| `app/infra/` | AWS CDK app (Python): `ClimbDataStack-<env>`, `ClimbAuthStack-<env>`, `ClimbWeatherStack-<env>`, `ClimbApiStack-<env>`, `ClimbWebStack-<env>` |
| `app/scripts/` | `release.sh` (deploy, publish, re-analysis, checks), `build_lambda.sh`, `build_rust_lambda.sh`, `deploy.sh`, `publish_web.sh`, `reanalysis_status.py`, `weather_status.py`, and sysop tools `import_gpx.py`, `set_sign_in_keys.py` |
| `app/rust/` | Rust 2024 workspace: versioned contracts, weather decoding/inference, the two weather Lambdas (`climb-weather-lambda`), an offline CLI, fixture privacy checks, and synthetic/public fixtures |
| `research/` | `climb-lab`, the research CLI (see [Research](#research)); published route figures in `research/references/`; local copies of your data go in `research/data/` (git-ignored) |

## Setup

Needs Python 3.12, Node 22.12+ (or 24), AWS CLI v2 (for deploys), and rustup for the Rust workspace
(`app/rust/rust-toolchain.toml` installs Rust 1.100.1 and the `aarch64-unknown-linux-gnu` target).

```sh
uv venv --python 3.12 app/.venv            # or: python3.12 -m venv app/.venv
uv pip install --python app/.venv/bin/python -r app/backend/requirements-dev.txt -r app/infra/requirements.txt
# or: app/.venv/bin/pip install -r app/backend/requirements-dev.txt -r app/infra/requirements.txt
(cd app/frontend && npm ci)
(cd app/infra && npm ci)                   # pins the CDK CLI that matches aws-cdk-lib
```

### Rust migration workspace

`app/rust/` uses Rust 2024 with the exact Rust 1.100.1 toolchain and MSRV. Its deployed part is the two weather
Lambdas (crate `climb-weather-lambda`, see [Conditions estimate](#conditions-estimate-weather)); nothing else in
Rust runs in AWS or answers API routes. Rust is the committed future target for the API/router, ClimbService and
AWS and local storage. The Python analyzer, report, conditioning model, API runtime, and Python CDK remain
authoritative until their respective parity gates and explicit integration approval.

Run the complete Rust gate locally:

```sh
cd app/rust
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --workspace --release
cargo build --workspace --release
cargo check --workspace --all-targets --target aarch64-unknown-linux-gnu   # on an arm64 Linux host (CI)
PATH="$PWD/../.venv/bin:$PATH" cargo-zigbuild check --workspace --all-targets --target aarch64-unknown-linux-gnu   # on a Mac
cargo run -p climb-fixture-scan -- --root fixtures --report .tmp/fixture-scan.json
```

Gate and benchmark outputs go in `app/rust/.tmp/` (git-ignored, like `target/`). On a Mac, plain `cargo check`
for the Linux target fails because `aws-lc-sys` compiles C; `cargo-zigbuild` (installed into `app/.venv` by
`app/scripts/build_rust_lambda.sh` from `app/rust/build-requirements.txt`) links with zig instead.

`app/scripts/build_rust_lambda.sh` builds the two Lambda binaries with cargo-zigbuild 0.25.1 and ziglang 0.17.1
(pinned pip wheels) for `aarch64-unknown-linux-gnu.2.34` (Amazon Linux 2023's glibc), with path prefixes remapped
so no home directory ends up in them. It writes `app/build/rust-lambda/{weather-acquire,weather-enrich}/bootstrap`
and `weather-build.txt`, the weather build `weather-v1+<10 hex>` (a hash of `Cargo.lock` and the three crates'
sources). The same code builds byte-identical binaries. `deploy.sh` runs it after `build_lambda.sh`, and CDK synth
needs both outputs.

The offline `climb-weather-cli` has `plan`, `key`, `validate`, `normalize-snodas`, `normalize-awdb`,
`inspect-hrrr`, `segment`, and `benchmark-snodas` subcommands. Run it from `app/rust`, for example:

```sh
cargo run -p climb-weather-cli -- plan --request fixtures/contracts/acquisition-request-v1.json --json .tmp/plan.json
cargo run --release -p climb-weather-cli -- benchmark-snodas --iterations 10 --json .tmp/benchmark-results.json
```

These commands do not download weather data or access AWS. Rust migration tests are the narrow exception to the
repository's ordinary ban on new tests. They may use generated synthetic fixtures or approved minimal public,
non-personal fixtures only. Private GPX data, results, coordinates, route names, production payloads, identifiers,
signed URLs, credentials, and secrets must never enter Rust fixtures or logs. This exception does not permit new
ordinary Python or frontend tests.

## Run locally

```sh
app/.venv/bin/python app/backend/local_server.py   # API on 127.0.0.1:8787, data in app/.localdata/
cd app/frontend && npm run dev                      # open http://localhost:5173
```

Local mode has no real sign-in: the sign-in and sign-up pages sign you in as a local dev user, and the
first visit asks for a profile as a real sign-up would. Uploads are analyzed right away. Like a deploy, starting
the server re-analyzes climbs from another analyzer build. Delete `app/.localdata/` to start over.

The static report: `app/.venv/bin/python src/run_report.py`, then open `report/index.html`. It analyzes
`test-data/` unless `--data <dir>` names another directory of GPX files, and records paths relative to the
repository. It also writes `report/master-analysis.txt` (see [Master analysis](#master-analysis)). The generated
files are git-ignored.

## Accounts, profiles and sharing

Sign-up and sign-in are the site's own pages (`/signup`, `/signin`, `/forgot`), styled like the rest of the site.
Creating an account asks for first and last name, email, password (at least 10 characters), birth month and year
(for age; 13 or older), weight, and whether the profile is public. Then it asks for the code Cognito emails. The
pages call Cognito straight from the browser (`app/frontend/src/cognito.ts`): `SignUp`, `ConfirmSignUp`, and
`InitiateAuth` with `USER_PASSWORD_AUTH`, then refresh. Passwords go to Cognito over TLS and never reach Climb's API.
The tokens are kept in localStorage. The Cognito Hosted UI is used only for social providers.

Finishing sign-up creates the profile, which gets its address for good: `first-last-NNNN`, like
`jay-painter-4821`. That's the first and last name in lowercase ASCII plus a random number, kept unique by a
handle item in the table. Weight becomes the body-weight setting. Accounts without a profile, such as ones from
before profiles, social sign-ups, or a code entered on a later visit, are sent to `/welcome` to finish it.

Every page about a person lives under their address:

| URL | What it is |
| --- | --- |
| `/u/<handle>` | Their climbs. Your own adds upload, editing and re-analysis |
| `/u/<handle>/climbs/<id>` | One climb. Your own has the terrain editor, theirs a read-only map |
| `/u/<handle>/report` | The season report: the 12 months up to the latest climb (older climbs stay in the climb list) |
| `/people` | Every public profile on the site |
| `/settings`, `/sysop` | Your settings (including the profile), and the sysop page |

Profiles are private by default and can be made public at sign-up or in Settings. Public profiles can be read
without signing in through `GET /api/public/*`, the only API route without a token (`api_stack.py`). Private and
unknown profiles both answer 404. Public reads include only analyzed climbs. They never include file names, notes,
weight, resting heart rate, settings or birth date (`service.strip_private`). Numbers worked out from weight and
resting heart rate, such as load-adjusted VAM, net economy and the Camp Muir estimates, are shown. "Delete my data"
removes the profile too, which frees its address.

## Conditioning against reference levels

The season report opens with one yardstick for every climb: an all-out climb from the Paradise parking lot to Camp
Muir on Mount Rainier (4,660 ft) without a pack, in hours and minutes. The levels are shaded zones, and only the
record is a line:

| Zone | Muir time | Where it comes from |
| --- | --- | --- |
| Record | 1:15 | Simon Kearns, an RMI guide, on his May 2026 record run ([RMI](https://www.rmiguides.com/rmi-knowledge-hub/mount-rainier-fkt-broken-rmi-guide-simon-kearns-runs-summit-in-3-43)) |
| RMI guide | 2:00 and faster | A placeholder: no guide service publishes a typical guide's time |
| Strong amateur | between the guide and entry zones | |
| Entry | from the fastest to the slowest entry standard (about 2:45–3:50 on the maintainer's own climbs) | The three standards below, each as an all-out Muir time without a pack, in trail runners. The zone's label lists each one with its time |
| Beginner | slower than every entry standard | |

The entry standards:

| Standard | The benchmark | Where it comes from |
| --- | --- | --- |
| Guided climb | Paradise to Camp Muir in 5–6 h with 40+ lb at about 1,000 ft/h plus breaks, arriving with reserves. It converts to a range because the reserve is an estimate: all-out is taken as 20–40% faster than the guided pace (by [Riegel's exponent](https://pubmed.ncbi.nlm.nih.gov/7235349/), 1.1 would leave no reserve). Clients climb in [mountaineering boots](https://www.alpineascents.com/blog/single-boots-double-boots-rainier/), so they're converted to trail runners too | [Alpine Ascents](https://www.alpineascents.com/climbs/mount-rainier-climb-muir/training/) |
| Mt Si Basic | Parking lot to the boulders in under 2 h, carrying 20% of body weight or 25 lb, whichever is more (50 lb at most) | The Mountaineers' [Seattle Basic conditioner](https://www.mountaineers.org/locations-lodges/seattle-branch/committees/seattle-climbing-committee/course-templates/alpine-climbing-courses/basic-alpine-climbing-course/activities/seattle-basic-alpine-climbing-conditioner-mount-si-2) and [2026 Basic handbook](https://www.mountaineers.org/locations-lodges/seattle-branch/committees/seattle-climbing-committee/course-templates/alpine-climbing-courses/basic-alpine-climbing-course/course-materials/2026-basic-alpine-climbing-handbook.pdf/@@download/file/2026%20Basic%20Alpine%20Climbing%20Handbook.pdf) |
| Mt Si with 40 lb | The same climb with 40 lb in 2:30 or less | Given by Jay, and not on a Mountaineers page yet. The closest published one is Olympia's: 20% of body weight or 35 lb in 2.5 h |

The Mount Si benchmark ends at the boulders, not on the Haystack above them, so a Mount Si climb that tops out
above 4,000 ft isn't scored.

Each climb with usable heart rate gets two numbers:
- **Engine:** an HR-projected Muir time. The moving VAM is made pack-free, a pack pound counting as a body pound
  ([Goldman & Iampietro](https://journals.physiology.org/doi/10.1152/jappl.1962.17.4.675)); put in trail runners
  from the shoes/boots label; scaled by measured moving heart-rate reserve to the all-out HR, with the existing 5 bpm
  pack-only allowance on 10+ lb pack days; and moved to Muir's altitude. Snow uses the marked share of ascent moving
  time rather than a threshold. For snow share `s` and route factor `r`, the mixed factor is
  `1 / (s + (1 - s) / r)`, so no snow gives `r`, all snow gives `1`, and mixed snow changes continuously.
- **What you did:** the same without HR scaling. With usable HR, measured working HR alone decides whether this hard-day
  diamond appears. Easy or Steady perceived effort cannot suppress an HR-hard day, and Hard or Max cannot replace valid
  HR. Only missing or unusable HR permits Hard or Max as a perceived-effort fallback. Perceived effort remains optional
  context and is shown separately from the HR-derived state.

Snowshoe travel receives no coefficient, added weight, or HR allowance. Its existing HR-projected engine stays plotted
as a raw estimate labeled “not normalized for snowshoes,” but it does not enter the current median or count. Technical
base terrain remains separate, so a snow-covered scramble receives the continuous surface treatment and is also set
apart as technical terrain.

Benchmarks are scored as climbed, converting only the pack: Paradise to Camp Muir against Alpine Ascents'
standard (a lighter pack is converted to 40 lb), Mount Si against both Mount Si benchmarks, and climbs of
45 minutes or more with a 25+ lb pack against
[RMI's hour test](https://www.rmiguides.com/rmi-knowledge-hub/how-to-train-for-mount-rainier) (1,000 ft/h with
25 lb; 2,000 is "even better"). The hour test takes the climb's best hour: the most gain in any hour of it, stops
included. Ascents under an hour use their whole time, and climbs analyzed before v5.2 their moving VAM.

Repeated routes are matched on the trail they share: the same top, with the shorter climb's path on the other's
trail. Climbs from different trailheads of one trail (Mailbox's upper and lower lots) make one route, and different
trails to the same top don't. A route's climbs are compared on the elevations they all cover, and repeated
descents the same way. The report says which stretch each panel compares.

Every ascent remains on the chart. Version-1 labels derive approximate shares from ascent moving intervals in the
stored profile. Base terrain (trail, road, off-trail, talus, scramble), snow cover, and travel mode (on foot or
snowshoes) are independent layers, so their shares can overlap. A reviewed layer defines the unmarked remainder;
an unreviewed remainder stays unknown. Filled-moving overlap is disclosed separately. Older labels use a
low-confidence whole-recording fallback, and only truly unlabeled historical climbs use the altitude snow inference.

Climbs with at least 25% technical base terrain are set apart. Route-factor calibration excludes explicit snow,
technical terrain, snowshoes, and incomplete new-layer review from the bare-trail side while retaining legacy
unlabeled history. The report discloses each layer's provenance, confidence, mixed factor, normalization status,
filled overlap, and calibration source. Every climb remains plotted.

The model is `app/backend/climb_core/conditioning.py`. The levels, standards, benchmark routes and sources are in
`app/backend/climb_core/levels.json` (facts and links only): change the guide level there when there's a real
number. The web report (`renderReport.ts`) and the static one (`report/index.html`) draw the same section.

## Conditions estimate (weather)

The owner of a climb sees an estimate of the conditions along it: temperature, wind chill, precipitation and
whether snow was likely on the ground. It comes from public bulk data, never from point APIs, and no position ever
leaves AWS:

| Source | What it gives | Fetched |
| --- | --- | --- |
| NOAA HRRR (3 km hourly model, `noaa-hrrr-bdp-pds.s3.amazonaws.com`) | temperature, wind, precipitation and its type, snow depth, surface height | on demand: the f01 messages of every run whose valid hour falls between an hour before the climb starts and an hour after it ends, plus one surface-height (HGT) message |
| NOAA/NOHRSC SNODAS through NSIDC (`noaadata.apps.nsidc.org`) | daily snow depth and water equivalent, 1 km | the climb's days, and every day at 14:00 UTC for the current UTC day |
| USDA NRCS SNOTEL through AWDB (`wcc.sc.egov.usda.gov`) | station temperature, precipitation and snow | the climb's days for Washington, Oregon and Idaho, and every day for the previous UTC day |

Every request names a time window or a date, never a place, and each fetch is whole-CONUS (HRRR, SNODAS) or
whole-state (SNOTEL). The trade-off is that the fetch times follow climb times, so the cache shows that some
account has a climb on a date.

**How it runs** (`ClimbWeatherStack-<env>`, `app/infra/climb_infra/weather_stack.py`):

1. When the processor stores a READY result (upload, re-analysis, time-zone change), `climb_api/weather_jobs.py`
   sends the climb's time window (no user, climb or position) to the acquire queue, and the user and climb ID to
   the enrich queue with a 2-minute delay. The climb's `weather` becomes QUEUED. A failure to queue only logs a
   warning; processing never fails because of it. A pending estimate (QUEUED, WAITING_CACHE, PROCESSING) not
   written to for 4 hours (`service.WEATHER_STALE_S`) counts as lost (a failed send, a rejected or dead-lettered
   job): the owner's panel says so, stops polling and enables "Refresh estimate", and the sysop backfill re-queues
   it like any climb without a READY or PARTIAL estimate.
2. **weather-acquire** (Rust, arm64, internet, no user data) expands the window with the shared Rust planner,
   skips what's cached, and fetches only the planned objects from the three hosts over HTTPS with redirects off.
   It writes them into the cache bucket `climb-weather-cache-<env>-<account>` under route-independent keys.
   SNOTEL days are refused until 32 hours after the day's 00:00 UTC, so a partial day is never cached.
3. **weather-enrich** (Rust, arm64, in a VPC with no NAT or internet gateway, only S3 and DynamoDB gateway
   endpoints) reads the stored analysis profile, waits (SQS redelivery, state WAITING_CACHE) until the HRRR and
   SNODAS data is cached, and builds the snapshot: the nearest HRRR and SNODAS cells and the nearest SNOTEL
   station within 25 km and 1,000 m of elevation. It writes `weather-context/<sub>/<id>/<build>.owner.json` and
   `.private.json` in the data bucket and sets the climb's `weather_json`. Its role can update only that one
   attribute (an IAM condition), so it can't touch labels.

States: NOT_REQUESTED, QUEUED, WAITING_CACHE, READY (all four layers available), PARTIAL (some missing), STALE
(a refresh failed; the previous estimate stays readable), FAILED, NOT_APPLICABLE (no timed positions) and
OUTSIDE_COVERAGE. The coverage is pnw-v1, Washington, Oregon and Idaho plus about half a degree (latitude 41.5 to
49.5, longitude −125.3 to −110.5). A climb with any point outside it gets OUTSIDE_COVERAGE, and nothing is fetched
for it.

**What the owner sees.** The climb page's "Conditions estimate" panel shows the state, confidence and sources,
and a refresh button. Opening it loads the snapshot: one of four layers (snow cover estimate, precipitation,
temperature, wind chill) drawn under the track on the map and as an "Estimate" strip on the profile, a legend
and a time-ordered segment list. The estimate never changes labels, the report or conditioning. "Accept suggested
snow ranges" in the snow cover layer previews the medium- and high-confidence snow suggestions against your own
marks; only "Save confirmed labels" writes, and only the snow cover layer.

**API** (owner only; public and visitor responses never carry weather): `GET /api/climbs/{id}/weather` returns
`{weather, snapshot}`, and `POST /api/climbs/{id}/weather` asks again (409 outside the coverage). Sysops can
queue an account's climbs by date range with `POST /api/sysop/weather/backfill` (`handle`, `from`, `to`, at most
62 days, `only_missing`, `limit` up to 50). Locally there are no weather functions, and these answer 503.

**Storage.** Everything stays in S3 Standard: no transition to Glacier and no expiry of source objects. Lifecycle
rules only abort incomplete uploads and expire staging objects after a day. A backfill of about 50 climbs caches
roughly 3 to 4 GB; the daily job adds about 6 GB a year.

**Progress:** `app/.venv/bin/python app/scripts/weather_status.py <env> --profile <deployer> [--wait]` prints
counts by weather state and build, the weather DLQ depths and the weather alarms, without IDs. Exit 0 when every
READY climb is READY, PARTIAL, NOT_APPLICABLE or OUTSIDE_COVERAGE and the DLQs are empty, 1 otherwise, 2 on a
timeout.

**Known gaps:** the HGT (surface height) decoding has no retained public fixture or numerical oracle (the fixture
size cap rules one out); in production only the decoder's range check and grid validation guard it. NCEI station
data is deferred: only its contract and cache key exist.

## Research

Route, snow, and equipment labels are the research ground truth. On each climb's page, use independent timestamp
layers for base terrain (scramble, talus, off-trail or road), snow cover, and snowshoe travel. Snow can cover any
base terrain, and snowshoes sit over the climb-level shoes/boots. Each layer has its own Done marking state;
unmarked time means trail, no snow, or on foot only after that layer is done. Whole-ascent and mark-to-top shortcuts
cover common cases. Base and snow layers can be copied to the way down; travel mode cannot, because snowshoes may be
removed. Exact new surface/mode ranges stay owner-only. Public climbs and reports receive aggregate shares,
provenance, confidence, and filled overlap. Notes remain private.

Legacy terrain snow remains readable. The editor migrates those same epoch ranges into the snow layer only on the
first actual save, preserving the other terrain, effort, footwear, notes, and timestamps. Label saves derive shares
from the stored profile at read time, so this feature does not change `analyzer.py` or require analyzer re-analysis.

`research/climb-lab` works against your data in the app, signed in as you:

```sh
research/climb-lab login                      # browser sign-in (PKCE); tokens in ~/.config/climb-lab/dev.json (mode 600)
research/climb-lab upload test-data/*.gpx     # pack weight from the file name; skips files already uploaded
research/climb-lab status                     # analysis state, analyzer version, terrain labels per climb
research/climb-lab pull                       # results, labels and original GPX -> research/data/dev/
research/climb-lab terrain                    # movement-based technical-terrain detector scored against your labels
research/climb-lab fitness                    # heart rate for the same climbing work on trail, over the season
research/climb-lab crosscheck --legs          # your tracks vs. published route figures (or: crosscheck test-data/*.gpx)
research/climb-lab windows --out w.csv        # the 10-minute window table behind terrain and fitness, for notebooks
research/climb-lab reprocess                  # re-analyze climbs from an earlier analyzer build (deploys do it too)
research/climb-lab logout                     # revoke the session
```

`--env` picks the app: `dev` (default), `prod`, or `local` (`local_server.py`, no sign-in). `dev` and `prod` default
to the maintainer's sites; `CLIMB_LAB_SITE_DEV`, `CLIMB_LAB_SITE_PROD` or `CLIMB_LAB_SITE_LOCAL` (a site origin such
as `https://climb-dev.example.com`) points one at your own deployment. The experiments
re-run `climb_core` on the original GPX files, so analyzer changes can be tried locally before they ship. In
Python, `climb_lab.dataset.load("dev")` gives you each climb's app result, labels and GPX path.

`research/references/routes.json` holds published figures for the routes in `test-data/` (Chirico Trail, Colchuck
Lake and Mt Pugh have no entry yet): round-trip distance,
gain, high point, trailhead and landmarks, mostly from The Mountaineers (WTA where it adds something), with the
source URLs and the date they were read. It keeps facts and links only; notes record where sources disagree.
Its `climbs` section maps the test-data GPX file names to a route, or to separate up and down routes (Mailbox old trail up,
new trail down). Files not listed there use a route's `names` pattern. `crosscheck` compares each track with its
route: the app's distance and the plain GPS total, gain, high point and trailhead elevation. One-way recordings are
compared with one way of the route. Climbs that stop short of the top, start or end away from the trailhead, or are
missing elevation are flagged. `--legs` splits each track at the route's landmarks: by coordinate when a source
gives one, otherwise by elevation. Add a route by copying an entry and filling in what its pages say.

Sign-in uses a separate Cognito app client, `climb-lab-<env>`. It's a public client with no secret, and its only
callback is `http://localhost:53917/callback`. It allows Hosted UI sign-in and refresh, not password or SRP
sign-in. It exists where `researchClient` is true in `app/infra/environments.json` (only on the maintainer's dev site so far), and the API's JWT
authorizer accepts its tokens. `publish_web.sh` adds its ID to `config.json` as `researchClientId`, which is
how the CLI finds it.

## Sysop

System operators are the members of the Cognito group `sysop`. Membership is set in `app/infra/environments.json` as
`"sysops": ["you@example.com"]` per environment (accounts that already exist) and applied by `deploy.sh`.
After being added, sign out and back in so your token carries the group.

Sysops get a **Sysop** page in the app with:

- **Research:** the terrain labeling queue (links straight to each climb's editor), the `climb-lab` commands,
  and the season report.
- **System:** the analyzer version and build, climbs by status, and the processing dead-letter queue. Under
  **Re-analysis**: how many climbs are on the current analyzer build, and where the outdated ones stand (queued,
  failed, stalled or not started), updating while a re-analysis runs. Buttons re-analyze the outdated climbs, or
  every climb, in all accounts (see [Releasing a change](#releasing-a-change)).
- **Accounts:** email, profile address (linked when public), status and climb counts per account. Sysops see
  counts, not other people's tracks.
- **Admin tools:** AWS console links for this environment's stacks, user pool, table, buckets, functions, logs,
  queue, CloudFront and SES, and the operator commands below.

The API checks the token's `cognito:groups` claim on `/api/sysop/*` and answers 403 to everyone else. For
those pages its function can also list user-pool accounts (`cognito-idp:ListUsers`, `ListUsersInGroup`),
read the dead-letter queue's depth, and start the re-analysis function.

Load GPX files into an account (e.g. a backlog) without signing in as that user:

```sh
app/.venv/bin/python app/scripts/import_gpx.py dev --profile <admin-profile> --email you@example.com test-data/*.gpx
```

The admin profile only looks the account up and mints 15-minute credentials limited to that account's items
and `raw/` files (`sts:GetFederationToken` with a session policy). The uploads then follow the website's path:
a climb item, then the file, then the processor. Files already in the account (same name) are skipped.

## Master analysis

One plain-text file that records how a season's analysis was done, for auditing the method and the data
quality, by a person or an AI (`app/backend/climb_core/audit.py`). It's built by the same code as the report,
from the same data, so it can't drift from what the report shows:

1. **Methodology:** the analyzer's pipeline step by step, the report's grouping and the conditioning model.
   Each step is described by the code's own docstrings, with the constants it uses.
2. **Constants:** every tunable value, read from the code when the file is written, with the comments beside it
   (including sources).
3. **Reference data:** `levels.json` in full.
4. **One record per climb:**
   - inputs: points, sampling and heart-rate coverage;
   - every cleaning decision: vehicle trim, filled pauses, masked elevation, stops;
   - the analyzer's decision log, and the ascent's start, summit and descent points;
   - each metric with the arithmetic behind it;
   - drift, bands, 250-ft bins, the stop log and the sanity checks.
5. **Routes and descents:** every pair of climbs in a route, and of descents in a descent route, with the
   same-trail measures, and the near misses. Each route's shared section, with every climb's numbers on it.
6. **Conditioning trace:**
   - why each climb has an HR-projected engine number or not, and the all-out heart-rate candidates;
   - every route-factor ratio, the Muir surface/mode uncertainty, and why other climbs were skipped;
   - base/snow/snowshoe shares, provenance, confidence, filled overlap, mixed surface factor, and normalization status;
   - each climb's pack, boots, altitude and HR factors, with HR-derived hard state separate from optional perceived effort;
   - explicit proof that snowshoe points stay raw and outside the current median;
   - the set-apart line, recent window, each standard converted step by step, and benchmark matching.
7. **Consistency checks:** the arithmetic redone from the printed inputs, and the grouping redone pair by pair.
   993 checks on the 39 test-data tracks (the 30 in the season window), all passing.
8. **Assumptions and limitations,** then the source code of the analysis as an appendix.

Get it from your Report page ("Download the master analysis", owner only). It includes your weight, resting
heart rate and file names, so it's never on public profiles. The static report writes
`report/master-analysis.txt`. Climbs analyzed before v5.1 have no decision log; re-analyze them to add it.

## Monitoring

- **Error reports from the browser** (`errorReport.ts`). The browser reports four kinds of problem to
  `POST /api/public/client-errors`:
  - errors nothing caught, and unhandled promise rejections;
  - pages that fail to render (they show a short message instead of a blank page);
  - API calls that fail with a 5xx or get no answer.

  The API writes each one as a `client-error` line in its log, and nothing is stored. Names, IDs, emails, tokens
  and query strings come out in the browser and again on the server (`service.client_error`). The route takes no
  token, since errors happen before sign-in too, so it has its own throttle (1 a second, bursts of 5).
- **API access log.** One JSON line per request: path, status, timings, and why the authorizer or the function
  turned it away. No IP addresses, user agents or user IDs. It's kept 30 days, like the function logs.
- **Email alarms.** Each fires on one event and clears itself:
  - the API answering with a 5xx;
  - the processor crashing or timing out;
  - the analyzer failing on a track, including a re-analysis that fails (that climb keeps its earlier results);
  - anything in the processing dead-letter queue: an upload, a re-analysis batch or the re-analysis itself that
    failed three times;
  - browser error reports (counted over 15 minutes);
  - the sign-up cap check failing. Turning a sign-up away at the cap doesn't count;
  - the weather acquire or enrich function erroring (`climb-<env>-weather-acquire-errors`, `-weather-enrich-errors`);
  - anything in either weather dead-letter queue (`-weather-dead-letter`);
  - an estimate failing for good (`-weather-failures`, the `"weather failed"` log lines).

  They email the `alarmEmails` of the environment in `app/infra/environments.json`. Each address confirms once, from the
  email AWS sends. The Sysop page links to the alarms and both logs.

## Deploy

Deployment settings live in `app/infra/environments.json`, which is git-ignored because it holds a real AWS
account, DNS zone, certificate and email addresses. Copy `app/infra/environments.example.json` to start; set
`CLIMB_ENVIRONMENTS_FILE` to read the settings from another path (for example a file a CI pipeline writes). The
CDK app (`climb_infra/config.py`) and every script read the same file, and stop with a pointer to the example
when it's missing. `app/infra/cdk.json` holds only the CDK app command and feature flags.

Each environment (`dev` and `prod` in the example) has its own user pool, table and GPX bucket; nothing is shared,
so an account or climb on one doesn't exist on the other. With `"retainData": false` an environment deletes its
data when its stacks are deleted. With `true` it keeps the user pool, table and GPX bucket, and turns on
point-in-time recovery. The maintainer's deployment uses this for https://climb-dev.pictorlabs.com (dev) and
https://climb.pictorlabs.com (prod).

`maxUsers` caps the accounts (20 in the example). A Cognito pre sign-up trigger
(`app/backend/climb_auth/pre_sign_up.py`) turns new sign-ups away once the user pool holds that many. Every
account counts, confirmed or not, so a sign-up that was never confirmed keeps its place until you delete it in the
Cognito console. Accounts an operator creates in the console still go through. The Sysop page shows the count
against the cap. Leave `maxUsers` out for no cap.

1. Use a least-privilege deployer profile for your account (`<account-id>`), not an admin user. The scripts
   require `--profile`, and they ignore any credentials already in the shell. The `climb-deployer`
   role comes from `app/infra/deployer-role.yaml`, deployed once as `ClimbDeployerStack` with an admin
   profile. Use it through a profile with `role_arn = arn:aws:iam::<account-id>:role/climb-deployer`
   and `source_profile = <admin-profile>`.
2. Bootstrap CDK in the account and region once, with an admin profile:
   `cd app/infra && npx cdk bootstrap aws://<account-id>/us-east-1 --profile <admin-profile>`.
   By default the bootstrap's CloudFormation execution role gets AdministratorAccess. To narrow it,
   pass `--cloudformation-execution-policies <policy-arn>`.
3. Deploy the stacks: `app/scripts/deploy.sh dev --profile <deployer>`. CDK stops for approval
   before any IAM or security change. To apply a permissions boundary to every role the app creates,
   add `-c permissionsBoundaryArn=<policy-arn>`.
4. Publish the site: `app/scripts/publish_web.sh dev --profile <deployer>`. It builds the frontend,
   writes `config.json` from the stack outputs, uploads it, and invalidates CloudFront.

Steps 3 and 4 together, plus the re-analysis and checks: `app/scripts/release.sh dev --profile <deployer>`
(see [Releasing a change](#releasing-a-change)).

Email sign-up works without any provider setup. Verification and password-reset codes go out through
Amazon SES from `sesFromEmail` (the maintainer's sites use `Climb <noreply@pictorlabs.com>`); leave it empty to use
Cognito's built-in sender, which is limited to about 50 emails a day. SES sending needs account-level setup:
a verified SES domain identity for the zone with Easy DKIM (three `*._domainkey.<zone>` CNAMEs), ideally a DMARC
record (`_dmarc.<zone>`), and SES production access. The maintainer's account has these for `pictorlabs.com`.

### Deploying your own copy

To run Climb in your own AWS account you need:

- an AWS account and region (the stacks and certificate are set up for us-east-1), with CDK bootstrapped
  (step 2 above) using the default qualifier, which `reanalysis_status.py` assumes;
- a Route 53 hosted zone you own (`zoneName`, `hostedZoneId`) and an ACM certificate in us-east-1 covering
  `*.<zone>` (`certificateArn`). Each site's `domain` must be a single label under the zone, such as
  `climb-dev.<zone>`, so the wildcard covers it;
- a globally unique Cognito domain prefix per environment (`cognitoDomainPrefix`);
- optionally an SES verified domain identity for the zone with production access, or `sesFromEmail` left empty;
- the `climb-deployer` role from `deployer-role.yaml`, deployed with your own principal ARN;
- your own `alarmEmails`, and `sysops` empty on the first deploy: an email without an account in the pool fails
  the Auth stack deploy, so sign up first, then add it and deploy again.

Then copy `environments.example.json` to `environments.json`, replace every placeholder (account
`111111111111`, `example.com`, the certificate ARN, `you@example.com`), check it with
`app/scripts/build_lambda.sh` and then
`cd app/infra && npx cdk synth -c environment=dev --quiet -o /private/tmp/climb-synth` (synth reads the Lambda
bundle that build_lambda.sh writes to `app/build/lambda`; deploy.sh builds it for you), and follow the steps
above. Local development (`local_server.py` and `npm run dev`) needs none of this. To release from GitHub
Actions instead, see [Continuous delivery](#continuous-delivery-github-actions).

## Releasing a change

`app/scripts/release.sh <env> --profile climb-deployer` releases the current code for every account on an
environment:

1. `deploy.sh` builds the Lambda bundle and deploys.
2. `publish_web.sh` builds and publishes the site.
3. `reanalysis_status.py --wait` follows the re-analysis (below) until no climb is queued.
4. Smoke checks: the site, its config and the API answer as they should.

Without `--yes`, the deploy and the publish each ask first, and CDK asks before IAM or security changes.

On the maintainer's sites, a change is released by merging it to main: GitHub Actions runs `release.sh` for dev
and then prod (see [Continuous delivery](#continuous-delivery-github-actions)). Run it by hand only for:

- **Quick dev deploys** to test a fix: `app/scripts/release.sh dev --profile climb-deployer` from any branch
  (about a minute). The next merge to main redeploys dev from main and overwrites it. An analyzer change
  deployed this way re-analyzes every dev climb, and again when main is deployed.
- **Emergency prod releases**, when the pipeline is broken or GitHub Actions is down:
  `app/scripts/release.sh prod --profile climb-deployer`. Afterwards merge the same commit to main, so main
  matches the live sites.

Each climb records the analyzer build its results come from: the version plus a hash of `analyzer.py`
(`climb_core/fingerprint.py`). Any change to the analyzer makes every climb outdated, whether or not the version
was bumped. A deploy that changes the hash starts the re-analysis function once (`ReanalyzeOnDeploy` in
`api_stack.py`). It marks each outdated climb in every account as queued and hands them to the processor, five
per job. Climbs stay ready, with their results on show, until the new results replace them, so reports keep every
climb throughout. A climb the new analyzer can't handle keeps its earlier results: its page says why, and the
analysis-failures alarm emails. Report and conditioning changes need no re-analysis, since they're worked out when
a report is read.

The Sysop page shows the progress, and can re-analyze the outdated climbs or every climb.
`app/.venv/bin/python app/scripts/reanalysis_status.py <env> --profile climb-deployer` prints the same counts. It
reads three status fields per climb through the CDK lookup role (read-only). Exit status 1 means some climbs
aren't on the new build; 2 means `--wait` timed out. A climber's own "Re-analyze" on one climb, and a time-zone
change, show those climbs as processing until they're done.

## Continuous delivery (GitHub Actions)

The workflows in `.github/workflows/` test every change and release main:

- `checks.yml` runs on every pull request, Dependabot's and forks' included: the frontend build, a Python syntax
  check, `src/run_report.py` over `test-data/` (0 failing checks), `build_lambda.sh` plus `cdk synth` for dev and
  prod with `environments.example.json`, the Rust gate, and a gitleaks scan of the whole history. These jobs get
  no AWS credentials and no secrets, and don't need any. The workflows use `pull_request`, never
  `pull_request_target`.
- `release.yml` runs on every push to main: the same checks, then `deploy-environment.yml` for dev, then the
  job `integration-tests (dev)`, then `deploy-environment.yml` for prod. It passes the two environment secrets
  below to `deploy-environment.yml` by name: a reusable workflow sees only the secrets its caller passes,
  environment secrets included, and gets an empty string for any other. A push that changes only
  documentation (every changed file ends in `.md`) runs the checks and skips dev, the integration tests and
  prod. The job `changes` decides this with `git diff --name-only` over the pushed range (`before` to the new
  commit), alongside the checks. It's a job instead of `paths-ignore` on the trigger because `paths-ignore`
  would skip the whole workflow, checks included. The job uses plain git, so no third-party action. A push it
  can't judge (no previous commit, one missing after a force push, an empty diff) releases as usual, and any
  non-markdown file, a workflow included, releases exactly as before.
- `deploy-environment.yml` runs `app/scripts/release.sh <env> --yes`, the same steps as a local release: deploy,
  publish, the re-analysis wait and the smoke checks. Each job runs in the GitHub environment of the same name.
  One release per environment runs at a time, and a running one is never cancelled.
- `integration-tests (dev)` runs `app/scripts/integration_tests.sh dev` against the released dev site. It's
  read-only and credential-free (no environment, no secrets, no AWS access): today it checks the site, its
  `config.json`, a public API route and the 401 without a token, and it has a marked place for the end-to-end
  tests still to come (TODO.md). Run it locally with `app/scripts/integration_tests.sh <env>`.

A merge to main flows to dev and then to prod automatically: prod is released only after the dev release and
the integration tests both pass, with no approval step, and nothing reaches prod if either fails. A
documentation-only merge runs the checks and releases nothing. To see what a release would change first, run
`cd app/infra && npx cdk diff -c environment=<env> --profile <deployer>` locally. Pull requests run the checks
only. Quick dev deploys and emergency prod releases run `release.sh` by
hand ([Releasing a change](#releasing-a-change)).

Every job runs on GitHub's `ubuntu-24.04-arm` runners (free for public repositories). The checks run the
analyzer from the built Lambda bundle with the runner's own Python, which proves the bundle's arm64 wheels work.
`build_lambda.sh` drops pip's console scripts and `RECORD` files, which name the builder's paths, so a bundle
built on a Mac and one built on the runner hash the same. A new bundle hash updates only the Lambda code; the
analyzer build, and with it re-analysis, depends on `analyzer.py` alone.

**AWS credentials.** No access keys are stored. The deploy job asks GitHub for an OIDC token (audience
`sts.amazonaws.com`) and exchanges it for one hour of that environment's release role, written to a temporary
named profile (`climb-ci`) that the scripts use with `--profile` as they do locally. The roles come from
`app/infra/github-deploy-roles.yaml`, deployed once with an admin profile as its own stack:

```sh
aws cloudformation deploy --template-file app/infra/github-deploy-roles.yaml \
  --stack-name ClimbGitHubDeployStack --capabilities CAPABILITY_NAMED_IAM \
  --parameter-overrides GitHubRepository=<owner>/<repo> \
    GitHubOwnerId=<owner ID> GitHubRepositoryId=<repository ID> \
    DevDistributionId=<dev DistributionId output> ProdDistributionId=<prod DistributionId output> \
  --profile <admin-profile> --region us-east-1
```

The two numeric IDs come from `gh api repos/<owner>/<repo> --jq '.owner.id, .id'`. The stack creates the
account's OIDC provider for `token.actions.githubusercontent.com` (pass `CreateOidcProvider=false`
when the account already has one) and the roles `climb-github-dev` and `climb-github-prod`. Each role trusts only
tokens whose subject is exactly `repo:<owner>@<owner-id>/<repo>@<repo-id>:environment:<env>`, so only a job
running in that GitHub environment can assume it. That is GitHub's immutable subject format: the numeric IDs
can't be taken over by someone who later reuses the owner or repository name. It's the default for repositories
created after July 15, 2026; an older repository has to opt in through its OIDC settings, or STS refuses its
tokens (check with `gh api repos/<owner>/<repo>/actions/oidc/customization/sub`). Each role's policy matches
`climb-deployer` (`deployer-role.yaml`), cut down to one environment where IAM allows:

- **Scoped to its environment:** describing the `Climb*Stack-<env>` stacks, checking the `climb/<env>/*` sign-in
  secret, the `climb-web-<env>-<account>` site bucket, and invalidating that environment's CloudFront
  distribution.
- **Shared by both environments:** the CDK bootstrap roles. CDK bootstraps one set per account and region, so
  both roles assume the same deploy and file-publishing roles, and the deploy role hands CloudFormation the
  bootstrap execution role, which has AdministratorAccess by default. The dev role could therefore deploy any
  stack in the account, prod's included. `climb-deployer` has the same reach.
- **Account-wide read access:** `reanalysis_status.py` counts climbs through the CDK lookup role, which has
  ReadOnlyAccess. Through it the dev role can read prod's table and data bucket, which hold every user's data.
- **No CloudWatch Logs access:** a release doesn't read logs.

What keeps prod safe from the dev side is on GitHub: both environments accept deployments from main only, prod
runs only after dev's release and integration tests pass, and pull requests never get credentials. There's no
approval step, so whoever can push to main can release prod. TODO.md lists the IAM hardening that would close
the gaps.

**GitHub settings.** Create the environments before the first push to main: a workflow that names a missing
environment creates it without protection.

- `dev`: deployment branches limited to `main`.
- `prod`: deployment branches limited to `main`, no required reviewer (prod waits for dev's integration tests
  instead).

Each environment gets two secrets. Environment secrets only reach jobs in that environment; repository secrets
would also reach pull requests from branches of the same repository, so none are used. `release.yml` names
both secrets when it calls `deploy-environment.yml` (which declares them required), and the called job, running
in its environment, receives that environment's values. Adding a secret means naming it in both files.

- `CLIMB_ENVIRONMENTS_JSON`: `environments.json` with only that environment, on one line, so GitHub masks it whole:
  ```sh
  jq -c '{account, region, hostedZoneId, zoneName, certificateArn, environments: {dev: .environments.dev}}' \
    app/infra/environments.json | gh secret set CLIMB_ENVIRONMENTS_JSON --env dev
  ```
  The job writes it to a temporary file and points `CLIMB_ENVIRONMENTS_FILE` at it.
- `AWS_ROLE_ARN`: the stack's `DevRoleArn` or `ProdRoleArn` output, for example
  `aws cloudformation describe-stacks --stack-name ClimbGitHubDeployStack --query "Stacks[0].Outputs[?OutputKey=='DevRoleArn'].OutputValue" --output text --profile <admin-profile> | gh secret set AWS_ROLE_ARN --env dev`.

Pipe the values in as above; `--body` would put them in your shell history. Turning on "Require actions to be
pinned to a full-length commit SHA" in the repository's Actions settings enforces what the workflows already do.

**Public logs.** A public repository's Actions logs are public. GitHub masks the secrets themselves, and
`app/scripts/ci_mask.py` masks what's derived from them or read at run time: the account, zone, certificate,
emails and sign-in prefix from the settings, and the five stacks' IDs, outputs (all but the site URL and other
public ones) and physical resource IDs. With `CLIMB_CI=1`, which only the workflow sets, the scripts also print
less: `deploy.sh` shows neither the account nor the caller and keeps CDK's output to its progress and result
lines, and `publish_web.sh` shows neither the bucket, the distribution, `config.json` nor the invalidation.
Credentials and prompts work the same either way.

**Forks.** A fork's workflows run its checks without any setup. To release from a fork, deploy
`github-deploy-roles.yaml` in your own account with `GitHubRepository=<you>/<fork>` and your fork's
`GitHubOwnerId` and `GitHubRepositoryId`, create the two environments
as above, and store your own two secrets in each. Until then, the dev job fails at "Deployment settings" with a
pointer here.

**What stays local.** The pipeline releases only the five app stacks of each environment. These run from the
maintainer's Mac:

- `release.sh` for quick dev deploys and emergency prod releases ([Releasing a change](#releasing-a-change)).
- `ClimbGitHubDeployStack`, the pipeline's own access (the OIDC provider and the two release roles), changed only
  with an admin profile as shown above. The release roles can't update it, so the pipeline can't widen its own
  access.
- The sysop scripts (`import_gpx.py`, `set_sign_in_keys.py`) and one-off checks.

## Social sign-in

Each provider is optional. Register an app with the provider. The redirect URI is the Cognito domain
for the environment:

```
https://<prefix>.auth.us-east-1.amazoncognito.com/oauth2/idpresponse
```

The prefix is the environment's `cognitoDomainPrefix` (on the maintainer's sites, `climb-pictorlabs-dev` for dev
and `climb-pictorlabs` for prod).

| Provider | Where | Secret keys |
| --- | --- | --- |
| Google | Google Cloud console: OAuth client of type "Web application". Add the redirect URI. Add the Cognito domain as a JavaScript origin. Add `amazoncognito.com` and your zone (e.g. `pictorlabs.com`) as authorized domains. | `google_client_id`, `google_client_secret` |
| Facebook | Meta for Developers: app with Facebook Login. Add the redirect URI as a valid OAuth redirect. Set the privacy policy URL to `https://<site>/privacy` and the data deletion instructions URL to `https://<site>/privacy#deletion`. | `facebook_app_id`, `facebook_app_secret` |
| Apple | Apple Developer: a Services ID with Sign in with Apple. Use the Cognito domain as the domain and the redirect URI as the return URL. Create a Sign in with Apple key (.p8). | `apple_services_id`, `apple_team_id`, `apple_key_id`, `apple_private_key` (the .p8 contents) |
| Amazon | Login with Amazon: a security profile. Set the allowed origin to the Cognito domain and the allowed return URL to the redirect URI. | `amazon_client_id`, `amazon_client_secret` |

One app per provider can serve both environments: add both redirect URIs and both Cognito domains.

Store the keys in the Secrets Manager secret `climb/<env>/identity-providers` (us-east-1) with:

```sh
app/.venv/bin/python app/scripts/set_sign_in_keys.py dev --profile <admin-profile> google facebook
```

It prompts for each value (secrets hidden) and keeps keys already stored for other providers.
CloudFormation reads the secret during the deploy, so the keys never appear in templates.

Then list the providers for the environment in `app/infra/environments.json`, for example
`"identityProviders": ["Google", "Facebook"]`. Valid names are `Google`, `Facebook`, `SignInWithApple`
and `LoginWithAmazon`. Re-run `deploy.sh`, then `publish_web.sh`. The site reads its sign-in buttons
from the stack outputs. These buttons go through the Cognito Hosted UI (authorization code + PKCE) and come
back to `/auth/callback`. A first social sign-in then asks for the rest of the profile on `/welcome`.

## Before going public

- The privacy page (`app/frontend/src/pages/Privacy.tsx`) is a draft. Its contact address,
  privacy@pictorlabs.com, receives mail; the policy text itself still needs review (see TODO.md).
- API requests are throttled at the stage level (50 requests/s, burst 100). Each account can hold up to
  2,000 climbs, and sign-up closes at `maxUsers` accounts. There are no per-user request quotas yet.
- Map tiles come from USGS The National Map (public domain) and OpenTopoMap (free for light use, with
  attribution). Heavier traffic would need a tile provider with an account and terms.
- Public profiles show each track's full map, including where it starts and ends. Hiding the ends of tracks
  near home ("privacy zones") isn't built yet.
- Sign-in has no bot protection beyond Cognito's own throttling and the account cap. Cognito threat protection
  (Plus plan) or a CAPTCHA on sign-up would add some.
- Turning on `researchClient` for prod adds a second sign-in client to the prod user pool. Decide that
  explicitly.

## License

Copyright 2026 Pictor Labs. Licensed under the Apache License, Version 2.0: see [LICENSE](LICENSE) and
[NOTICE](NOTICE).
