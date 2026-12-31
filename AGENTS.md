# AGENTS.md

Climb, by Pictor Labs, analyzes GPX tracks from alpine climbs and scrambles: vertical speed, heart-rate economy,
pack load and season trends. It's maintained by Jay Painter, its main user. It has three parts: a command-line
analyzer, a web app with two sites (dev and prod, up to 20 accounts each), and a research CLI. All three share one
analyzer, `app/backend/climb_core`. The code is public under Apache-2.0; the maintainer's own deployment serves
climb-dev.pictorlabs.com and climb.pictorlabs.com.

This file is the public map: answer questions about the code and its setup from it. README.md has the full
procedures. Facts that change (resource IDs, live state) aren't here: check them live, and update this file when
the code or layout changes.

**Private operations notes:** `.kiro/steering/climb-ops.md` holds the maintainer's operational map: the AWS
account and its resource IDs, profiles and access rules, the live state of dev and prod, and which neighbouring
AWS resources belong to other projects. It's git-ignored, Kiro loads it automatically as workspace steering, and a
backup sits in the maintainer's private directory outside the repository (`climb-private/ops/`). If it's missing,
you're in a public clone: work from this file and README.md, and never guess real resource IDs.

## Where everything is

```
LICENSE, NOTICE                     Apache-2.0 (canonical text, unmodified); NOTICE holds "Copyright 2026 Pictor Labs"
                                    and credits the NOAA HRRR fixtures (US government work, public domain)
TODO.md                             open work items (pipeline IAM, integration tests, privacy, weather follow-ups)
SECURITY.md                         security policy: private reporting through GitHub, testing rules for the live sites
.github/workflows/                  GitHub Actions (README "Continuous delivery"): checks.yml (every PR, no AWS
                                    access), release.yml (push to main: checks, dev, integration tests, then prod;
                                    a push changing only *.md files runs the checks and skips the releases),
                                    deploy-environment.yml (one environment's release.sh, OIDC credentials)
src/alpine_fitness_analyzer_v5.py   CLI entry point; re-exports climb_core.analyzer
                                    (python src/alpine_fitness_analyzer_v5.py test-data/*.gpx --pack-from-name)
src/alpine_fitness_analyzer_v3.py, _v4.py   older standalone analyzers, kept for comparison
src/run_report.py                   analyzes test-data/ (or --data DIR) and writes report/data.json, data.js and
                                    master-analysis.txt, with paths relative to the repo root
report/index.html                   the static season report (open it in a browser). data.json, data.js and
                                    master-analysis.txt beside it are generated and git-ignored
test-data/                          the test set: the maintainer's 39 real GPX tracks, published on purpose (26
                                    original files plus 13 converted from his Strava export, with the same names
                                    as on the sites). Pack weight comes from the name (Mt_Si_40_lbs_Pack.gpx)
app/backend/climb_core/analyzer.py  the analyzer (VERSION, now v5.2). Needs only numpy, defusedxml and tzdata.
                                    Each result keeps its decision log (analysis_log), phase times, best hour and
                                    compact ascent and descent tracks. summary_of says what's stored per climb
app/backend/climb_core/fingerprint.py   hash of analyzer.py: with VERSION it makes the analyzer build each climb
                                    records (service.ANALYZER_BUILD). A changed hash means re-analysis on deploy
app/backend/climb_core/report.py    applies settings at read time, groups repeated routes and descents,
                                    builds the season report
app/backend/climb_core/conditioning.py   the report's conditioning block: every climb as an all-out Paradise to
                                    Camp Muir time, against reference levels; benchmark climbs
app/backend/climb_core/levels.json  those levels, the published standards, benchmark routes and sources (facts, links)
app/backend/climb_core/audit.py     the master analysis: the report rebuilt with a trace, as one plain-text record
                                    for auditing (methodology from docstrings, constants, per-climb records,
                                    conditioning trace, consistency checks, limitations, source appendix)
app/backend/climb_api/service.py    ClimbService: all business logic, limits, label rules, the site-wide
                                    re-analysis (queue_reanalysis). ANALYZER_BUILD = VERSION + fingerprint
app/backend/climb_api/http.py       route table; marks the sysop-only routes
app/backend/climb_api/handler_api.py, handler_processor.py, handler_reanalyze.py   Lambda entry points
app/backend/climb_api/lambda_jobs.py   async invokes of the processor and the re-analysis function
app/backend/climb_api/weather_jobs.py  SQS sends to the weather acquire queue (time window only) and enrich queue
app/backend/climb_api/storage_aws.py   AwsStore (DynamoDB + S3) and CognitoDirectory (account lists for sysops)
app/backend/climb_api/storage_local.py filesystem store used by local_server.py
app/backend/climb_auth/pre_sign_up.py  Cognito pre sign-up trigger that enforces the account cap
app/backend/local_server.py         local API on 127.0.0.1:8787; data in app/.localdata/; no sign-in
app/frontend/src/                   React 19 + TypeScript + Vite site
  pages/                            Landing, SignIn, SignUp, Forgot, FinishProfile (/welcome), AuthCallback (social),
                                    Profile (/u/:handle), Climbs (ClimbTable, OwnClimbs), ClimbDetail, Report, People,
                                    Settings, Sysop, Privacy
  components/                       TrackMap (Leaflet), TerrainEditor (owner; accept preview of snow suggestions),
                                    TerrainView (visitors), TerrainProfile, WeatherPanel (owner's conditions
                                    estimate), ProfileChart, BinsChart, AuthParts, ProfileFields, ProfileHead
  cognito.ts, auth.tsx              Cognito's API called from the browser; the session (localStorage, refresh)
  me.tsx, profile.ts                the signed-in account (/api/me) for every page; profile and handle helpers
  api.ts, config.ts                 API client (api = signed in, publicApi = no token), runtime config from /config.json
  types.ts, terrain.ts, util.ts     API types, terrain-label editing, formatting
  weather.ts                        weather layer categories, styles and legend; suggestion-to-surface diff (pure)
  report/renderReport.ts            the season report, ported from report/index.html (keep the two in step)
app/frontend/public/config.json     local "dev" mode; publish_web.sh writes each site's real one
app/infra/environments.example.json the deployment settings' shape, with placeholders (committed)
app/infra/environments.json         the real settings: AWS account, DNS zone, certificate, and each environment's
                                    site, sysops and alarm emails (git-ignored; CLIMB_ENVIRONMENTS_FILE overrides)
app/infra/cdk.json                  the CDK app command and feature flags only
app/infra/app.py, climb_infra/      CDK app (Python): config.py (reads environments.json) plus one module per stack
                                    (weather_stack.py: cache bucket, queues, the two Rust weather Lambdas, VPC)
app/infra/deployer-role.yaml        the climb-deployer role (deployed once as ClimbDeployerStack)
app/infra/github-deploy-roles.yaml  the GitHub OIDC provider and the per-environment release roles climb-github-dev
                                    and climb-github-prod (deployed once as ClimbGitHubDeployStack)
app/scripts/                        release.sh (deploy + publish + wait for the re-analysis + smoke checks),
                                    build_lambda.sh, build_rust_lambda.sh (the weather Lambdas, cargo-zigbuild),
                                    deploy.sh, publish_web.sh, common.sh (shared helpers, CI mode),
                                    reanalysis_status.py (counts, read-only), weather_status.py (weather counts,
                                    DLQs, alarms; read-only), import_gpx.py, set_sign_in_keys.py,
                                    ci_mask.py (masks an environment's identifiers in Actions logs),
                                    integration_tests.sh (read-only checks of a released site; gates prod in CI)
app/rust/                           Rust 2024 workspace (exact Rust 1.100.1): versioned contracts, weather
                                    decoding/inference (climb-weather), the weather Lambdas weather-acquire and
                                    weather-enrich (climb-weather-lambda, deployed), offline CLI and fixture
                                    scanner. Nothing else in Rust is deployed or answers API routes; Rust is the
                                    future API/router, ClimbService and AWS/local-storage target. The Python API,
                                    analyzer/report/conditioning and Python CDK remain authoritative. Gate and
                                    benchmark outputs go in app/rust/.tmp/ (git-ignored)
app/build/lambda/                   built Lambda bundle, ~49 MB (git-ignored)
app/build/rust-lambda/              the two weather bootstraps and weather-build.txt (git-ignored)
research/climb-lab                  research CLI wrapper (uses app/.venv; PYTHONPATH includes research/ and app/backend)
research/climb_lab/                 auth (PKCE sign-in), client, sync (pull/upload), dataset, features, stats,
                                    references; experiments/ holds terrain, fitness and crosscheck. config.py
                                    defaults to the maintainer's sites; CLIMB_LAB_SITE_<ENV> points at another
research/references/routes.json     published route figures for the test-data routes (facts and URLs only); its
                                    "climbs" maps test-data file names to routes
research/data/<env>/                local copies made by `climb-lab pull` (git-ignored, personal data)
.agents/                            workflow artifacts (git-ignored; workflows write there)
.kiro/steering/climb-ops.md         the private operations notes (git-ignored; see above)
```

Off the repo: research CLI tokens go in `~/.config/climb-lab/<env>.json`, and AWS profiles in `~/.aws/config`.
The maintainer's private material (personal exports, earlier agent artifacts, the ops notes' backup) lives in a
private directory outside the repository, described in the ops notes. A repo-root `.venv` may be an old Python 3.9
environment from the command-line phase (git-ignored). Use `app/.venv` (Python 3.12).

## How the app works

- **Website:** CloudFront serves the site bucket through origin access control, and a CloudFront function
  rewrites app routes to `/index.html`. `/api/*` goes to the HTTP API on the same origin. A response headers policy
  sets CSP, HSTS, DENY framing and nosniff. Map tile hosts have to be allowed in the CSP's `img-src` (`web_stack.py`).
- **Sign-in and sign-up:** the site's own pages, `/signin`, `/signup` and `/forgot`.
  - They call Cognito's API straight from the browser (`cognito.ts`): `SignUp`, `ConfirmSignUp`, and `InitiateAuth`
    with `USER_PASSWORD_AUTH`, then refresh. Passwords never reach the API.
  - The session (ID, access and refresh tokens) is kept in localStorage `climb.session`. It's refreshed 60 s before
    expiry, and a rejected refresh signs you out.
  - Access and ID tokens last 1 h, refresh tokens 30 days. The pool's password rule is at least 10 characters.
  - The Hosted UI (code + PKCE, oidc-client-ts) is only for social providers. None are configured.
- **Sign-up flow:** details → emailed code → profile.
  - The details wait in localStorage `climb.pendingProfile` until the profile exists.
  - A signed-in account without a profile is sent to `/welcome` (`ProfileGate` in `App.tsx`).
- **URLs:** everything about a person is under their address, `/u/<handle>`: `/u/<handle>/climbs/<id>` and
  `/u/<handle>/report`.
  - `/people` lists the public profiles. `/` is the landing page signed out, and your profile signed in.
  - The same URL is the owner view (editing) for the owner and the visitor view for everyone else. The old
    `/climbs/<id>` and `/report` are gone.
- **API:** HTTP API → JWT authorizer → API Lambda → `http.dispatch` → `ClimbService` → `AwsStore`.
  - The user ID is always the token's `sub`.
  - Routes are marked user, sysop or public. `/api/sysop/*` answers 403 unless `cognito:groups` includes `sysop`.
  - `GET /api/public/*` (people, a profile, a climb, a report) is the only route without the JWT authorizer. It
    serves public profiles only. Private and unknown ones get the same 404.
  - The stage is throttled to 50 requests/s (burst 100).
- **Profiles:** sign-up's last step (`POST /api/me/profile`) stores the name, birth month and year, and visibility.
  - Weight goes into the body-weight setting.
  - It picks the handle `first-last-NNNN` (ASCII slug plus 4 random digits), which never changes.
  - Profiles are private by default.
  - Visitor views drop `PRIVATE_KEYS` (file names, weight, resting HR, settings) and notes, and show only READY
    climbs.
- **Upload:**
  1. `POST /api/uploads` creates the climb item (UPLOADING) and returns a presigned S3 POST (5 min, ≤ 30 MB, GPX
     content type).
  2. The browser posts the file to `raw/<sub>/<id>.gpx`.
  3. S3's Object Created event goes through EventBridge to the processor Lambda (2 retries, then the DLQ).
  4. The analyzer writes `results/<sub>/<id>.json` and a summary on the item: READY, or FAILED with a message.
  5. The Climbs page polls until nothing is still uploading or processing.
- **Re-analysis:** the processor is invoked asynchronously with `{"reprocess": [...]}`, 5 climbs per call (2
  retries, then the DLQ).
  - Each climb records `analyzer_build` (VERSION + a hash of `analyzer.py`). Any analyzer change makes every climb
    outdated, bumped VERSION or not.
  - Site-wide: `service.queue_reanalysis` runs in the re-analysis function. It marks outdated climbs queued
    (`reanalysis = {build, queued_at}`) and hands them to the processor. It's quiet: READY climbs stay READY with
    their results until the new ones replace them, and a failure keeps the old results and records
    `reanalysis.error` ("re-analysis failed for" in the processor log, which alarms). Queued over 15 min = stalled.
  - Triggers: every deploy that changes the hash (`ReanalyzeOnDeploy`, a custom resource whose ID is the hash),
    the Sysop page's buttons (`POST /api/sysop/reprocess` starts the function), and `POST /api/reprocess` (your
    own outdated climbs, quietly too).
  - A time-zone change and a single climb's "Re-analyze" set PROCESSING instead, so those climbs leave the report
    until done.
  - Report and conditioning code isn't hashed: it runs when a report is read, so changing it needs no re-analysis.
- **Season window:** the report (and the master analysis) covers the 365 days up to the latest climb
  (`report.season_window`, `WINDOW_DAYS`). It moves with each new climb, not the calendar. Older climbs stay in the
  account and the climb list but count nowhere in the report, including the all-out HR, route factor, slow-outlier
  median and route changes. The payload's `window` (`days`, `from`, `to`, `older`) drives the page's range line.
- **Settings at read time:** body weight, resting HR and pack weight are applied when data is read
  (`report.apply_settings`), so changing them never re-processes anything. A time-zone change does re-process.
- **Conditioning (season report):** the unit is an all-out climb from Paradise to Camp Muir without a pack.
  - Levels, drawn as shaded zones (only the record is a line): record 1:15 (RMI guide Simon Kearns, May 2026),
    RMI guide 2:00 (a placeholder: nothing published), strong amateur, entry, beginner.
  - Entry runs from the fastest to the slowest of three standards as Muir times. They are Alpine Ascents' Muir
    standard (a range: all-out 1.2–1.4× the guided pace, clients in mountaineering boots) and two Mount Si
    benchmarks, parking lot to the boulders (not the Haystack). One is The Mountaineers' Basic one (under 2 h with
    20% of body weight or 25 lb, 50 lb at most). The other is 40 lb in 2:30, given by the user and not found on a
    published page.
  - Every ascent is drawn. Technical or slow-outlier climbs are set apart; explicit snowshoe points stay plotted raw
    but do not enter the current median. Climbs without usable HR show `did` only.
  - Per climb, `engine` makes VAM pack-free and puts it in trail runners, scales it by usable measured HR reserve,
    then corrects for altitude and blends the existing route factor over the non-snow ascent-moving share with
    `1 / (s + (1-s) / r)`. Technical terrain stays a separate set-apart treatment.
  - Usable measured HR is authoritative for engine and hard-day state. Easy/steady cannot suppress an HR-hard day,
    and hard/max cannot replace valid HR. Only unusable HR permits hard/max as perceived-effort fallback. Reports and
    audit identify HR-derived state separately from perceived effort.
  - Snowshoes get no coefficient, weight adjustment or HR allowance. Their raw HR-projected engine is visibly marked
    and excluded from `now`. Bare-trail route calibration excludes explicit snow, technical terrain, snowshoes and
    incomplete new-layer review while preserving legacy-unlabeled behavior and disclosing Muir-day uncertainty.
  - The constants and their sources are at the top of `conditioning.py`. Until 2026-10-11 the pack cost was 1.5, a
    fit to same-route pairs. The literature says 1.0, and the gap looked like a pack raising HR, hence the
    allowance. Refit the allowance as more same-route pairs with and without a pack come in. Per pair, it's the bpm
    that levels the loaded climb's engine with the route's unloaded ones at pack cost 1.0. In test-data: Mt Si
    40 lb 2.4, Mailbox 30 lb 5.2, Mailbox 60 lb 7.2.
  - It's computed in `report.build_report` from summaries plus server-derived label aggregates, so it needs no analyzer
    re-analysis. `label_fields` prefers derived v1 ascent-moving shares and has explicit low-confidence legacy and
    altitude fallbacks. The block has no private keys.
  - Public profiles show aggregate base/surface/mode shares, provenance, confidence and fill overlap, never exact new
    surface or travel-mode ranges or notes.
- **Labels:** base terrain, snow surface, travel mode, perceived effort, shoes/boots and notes are research ground
  truth, stored as JSON on the climb item so re-analysis keeps them.
  - `terrain`/`reviewed` remains the legacy base layer; new base kinds are road, offtrail, talus and scramble, with
    unmarked reviewed time as trail. Legacy terrain `snow` remains accepted and migrates only on an owner save.
  - `surface` has snow ranges and its own reviewed flag. `travel_mode` has snowshoe ranges and its own reviewed flag.
    Layers may overlap. The 300-segment limit applies across all three.
  - Server-owned `derived` v1 classifies stored profile intervals by midpoint and records approximate ascent-moving
    minutes/shares and filled overlap. Public APIs strip exact new-layer ranges; owner APIs retain them.
  - Label saves and processing recompute derived aggregates without changing `analyzer.py`, storage schema or CDK.
- **Conditions estimate (weather, owner only):** README "Conditions estimate" has the full flow.
  - Sources are public bulk data only: NOAA HRRR (on demand, the f01 messages of every run valid from 1 h before to
    1 h after the climb, plus one HGT message), SNODAS through NSIDC and SNOTEL through AWDB (WA, OR, ID). Requests
    name times or dates, never positions. The daily job (14:00 UTC) caches only SNODAS for the current UTC day and
    SNOTEL for the previous one; it fetches no HRRR. The cache stays in S3 Standard (no transition, no expiry of
    source objects).
  - After a READY result, the processor (`weather_jobs.py`) sends the time window to the acquire queue and
    `{user, climb_id}` to the enrich queue (2 min delay) and sets the climb's weather to QUEUED; a send failure
    only logs a warning. A pending estimate unwritten for 4 h (`WEATHER_STALE_S`) is `stalled`: the owner can
    refresh it and the sysop backfill re-queues it. weather-acquire (internet, no user data) fills the cache; weather-enrich (VPC without
    NAT, S3/DynamoDB gateway endpoints) reads `results/`, writes `weather-context/<sub>/<id>/<build>.owner.json`
    and `.private.json`, and sets `weather_json` only (IAM attribute condition). It never writes labels, and the
    analyzer, report and conditioning don't read weather.
  - Coverage pnw-v1 (lat 41.5..49.5, lon −125.3..−110.5): any profile point outside → OUTSIDE_COVERAGE, nothing
    fetched. `service.PNW_V1_BOUNDS` and `climb_weather::coverage::PNW_V1` must both equal "pnw_v1_bounds" in
    `app/rust/fixtures/contracts/weather-window-requests-v1.json`.
  - API: `GET`/`POST /api/climbs/{id}/weather` (owner), `climb.weather` = {state, generated_at, summary, error} on
    owner responses; visitors never get weather (`PRIVATE_KEYS`). Sysop `POST /api/sysop/weather/backfill`
    (handle, from/to ≤ 62 days, only_missing, limit ≤ 50). Locally there are no weather functions (503).
  - Frontend: `WeatherPanel` above the route editor; map pane `climb-weather` (z 415, under confirmed snow) and an
    "Estimate" profile strip; "Accept suggested snow ranges" previews medium/high suggestions and writes only the
    surface layer after re-reading the climb's labels (`updated_at`) unchanged. Layer choice in localStorage
    `climb-weather-layer`.
  - Gaps: HGT has no retained public fixture or numerical oracle (fixture cap), so production relies on the
    decoder's range check and grid validation; NCEI is deferred (contract and cache key only).
- **Analyzer pipeline:**
  - Steps, in order: `load_gpx` (defusedxml, ≤ 250k points), `trim_vehicle`, `fill_gaps` (fills watch pauses up to
    6 h), `prepare_elevation` (masks dropouts and spikes), `detect_stops` (each stop trimmed to where you stood
    still, `trim_stop`), `path_steps` (distance without GPS wander), `interval_gain_loss` (10 ft hysteresis), then
    summit and climb-start detection. The descent starts where the track last left the top (within 10 ft).
  - The metrics that follow are VAM, economy, drift, the best hour (`best_hour`, for RMI's hour test), bands, bins,
    light, stops, quality, flags, and the compact tracks (`compact_track`: a point every 150 ft, ≤ 300 a phase).
  - Routes and descents are matched on shared trail with those tracks (`report.route_match`, `descent_match`) and
    compared on the elevations they all cover (`route_section`, `descent_section`). Climbs without a track (before
    v5.2) fall back to the trailhead rule.
  - `include_profile=True` adds a chart and map profile of about 1,200 points.
  - `kind` is ascent, descent-only or no-climb.
- **Local mode:** `local_server.py` uses the same router and service with a filesystem store. Every sign-in is the
  sysop `local-dev-user`; `X-Dev-User` acts as someone else. Vite proxies `/api`, `/local-upload` and
  `/local-download` to it.

## Data model (the same in every environment)

- **DynamoDB** table `climb-<env>`: `pk = USER#<sub>`, `sk = CLIMB#<16 hex>`, `SETTINGS` or `PROFILE`.
  - Each handle also has `pk = HANDLE#<handle>`, `sk = HANDLE` with `user = <sub>`. It's written in the same
    transaction as the profile, which keeps handles unique.
  - The profile item holds `profile_json`: names, birth year and month, handle, public, and timestamps.
  - Climb items store `climb_id`, `status` (UPLOADING → PROCESSING → READY | FAILED), `filename`, `label`,
    `pack_weight`, `uploaded_at`, `processed_at`, `error`, `date`, `analyzer_version` and `analyzer_build`.
  - `summary_json`, `labels_json` and `reanalysis_json` (a background re-analysis: build, queued_at, or error
    and at) are stored as JSON strings, and so is `weather_json` (state, weather_build, generated_at, owner_key,
    private_key, summary, error; written by the enrich Lambda and the API's queueing). `labels_json` is additive JSON: independent terrain/surface/travel-mode ranges
    plus server-derived v1 aggregates, with no table schema change. The summary holds compact tracks.
  - The settings item holds `settings_json` (`body_weight_lb`, `rest_hr`, `tz`). The defaults are 165 lb, 60 bpm
    and America/Los_Angeles.
- **S3** bucket `climb-data-<env>-<account>`: `raw/<sub>/<id>.gpx` (the original) and `results/<sub>/<id>.json`
  (the full analyzer result), plus `weather-context/<sub>/<id>/<weather build>.{owner,private}.json` (the estimate;
  deleted with the climb).
  - Versioning is off on purpose, so "Delete my data" really deletes.
  - CORS allows POST from the site only.
- **Limits:** 30 MB per file, 2,000 climbs per account, `maxUsers` accounts per site (20). Labels allow 300
  segments and 2,000-character notes.
- **Deleting:** "Delete my data" (Settings) removes the account's files, items, settings and profile, which frees
  its handle. The Cognito account stays, and so does its place under the cap.

## Infrastructure (CDK, `app/infra`)

All five stacks exist once per environment as `Climb<Name>Stack-<env>`. The app's Lambdas (API, processor and
sign-up trigger) run Python 3.12 on arm64 and log to groups kept for one month.

| Stack | Contents |
| --- | --- |
| Data | Data bucket (private, SSE-S3, TLS only, EventBridge on). Table (on-demand). With `retainData`: both kept on stack delete, table deletion protection and point-in-time recovery |
| Auth | User pool: email sign-in, self sign-up (when `allowEmailSignIn` is on), optional TOTP MFA, 10-character passwords, codes sent by SES from `sesFromEmail` when it's set. Web client (`USER_PASSWORD_AUTH` + refresh for the site's own pages; code + PKCE with callback `/auth/callback` for social). Optional research client (`localhost:53917/callback`). `sysop` group with the `sysops` from environments.json. Hosted UI domain. Pre sign-up trigger (128 MB, 5 s). Optional social providers, with keys read from Secrets Manager `climb/<env>/identity-providers` |
| Api | API Lambda (512 MB, 20 s). Processor Lambda (1,024 MB, 2 min; async invokes retried twice, then the DLQ). Re-analysis Lambda (512 MB, 10 min; table Scan and UpdateItem only, invokes the processor). `ReanalyzeOnDeploy`: an `AwsCustomResource` (its own Node.js function) that invokes the re-analysis function once per analyzer hash; output `AnalyzerBuild`. EventBridge rule for `raw/` uploads. DLQ (SQS, 14 days). HTTP API: `ANY /api/{proxy+}` with the JWT authorizer (web client, plus the research client where it exists), and `GET /api/public/{proxy+}` with none. Each function can reach only the table and the bucket prefixes it uses |
| Weather | Cache bucket `climb-weather-cache-<env>-<account>` (Standard only; lifecycle aborts uploads and expires staging after 1 day; kept with `retainData`). Acquire queue (60 min visibility, 3 receives) and enrich queue (15 min, 12 receives), each with a DLQ. weather-acquire (Rust, arm64 `PROVIDED_AL2023`, 1,024 MB, 10 min, internet) and weather-enrich (2,048 MB, 5 min, isolated VPC subnets, S3 and DynamoDB gateway endpoints, egress 443 to their prefix lists only). Daily rule `cron(0 14 * * ? *)`. Output `WeatherBuild`. The Api stack gets the queue URLs and the four weather alarms |
| Web | Site bucket (rebuildable, deleted with the stack). CloudFront (PriceClass 100, HTTP/2 and 3, TLS 1.2 minimum). Security headers. A and AAAA alias records |

- **Lambda code:** the API, processor and re-analysis code is the bundle from `build_lambda.sh` (wheels plus
  `climb_core` and `climb_api`). The trigger's code is `app/backend/climb_auth/` itself. The bundle's hash is the
  same across rebuilds of the same code, on a Mac or a CI runner (build_lambda.sh drops pip's console scripts and
  `RECORD` files, which name the builder's paths), so a deploy without code changes doesn't update the functions;
  synth reads the analyzer build from the bundle without leaving bytecode in it (`api_stack.analyzer_build`).
- **The cap trigger's IAM:** its `ListUsers` permission is a separate `iam.Policy`, so the user pool → function →
  policy chain doesn't form a CloudFormation cycle. Keep it that way.
- **Settings:** `app/infra/environments.json` (git-ignored; `CLIMB_ENVIRONMENTS_FILE` overrides the path) holds
  `account`, `region`, `hostedZoneId`, `zoneName`, `certificateArn` and, per environment, `domain`,
  `cognitoDomainPrefix`, `identityProviders`, `allowEmailSignIn`, `sesFromEmail`, `researchClient`, `sysops`,
  `maxUsers`, `alarmEmails` and `retainData`. `environments.example.json` shows the shape with placeholders.
  `climb_infra/config.py` (`read_environments`, `load_config`) reads and validates it, and the scripts read it
  through the same function (`common.sh` `ctx`, `reanalysis_status.py`, `import_gpx.py`, `set_sign_in_keys.py`).
  A missing file stops with an error that points at the example. `cdk.json` keeps only the app command and
  feature flags.
- **Permissions boundary:** `-c permissionsBoundaryArn=...` adds one to every role the app creates.
- **Monitoring:** ten CloudWatch alarms per environment (the six app alarms plus `weather-acquire-errors`,
  `weather-enrich-errors`, `weather-dead-letter` and `weather-failures`), named `climb-<env>-*`, email the environment's
  `alarmEmails` through an SNS topic (README "Monitoring").
  - The topic is TLS-only (`enforce_ssl`). That policy replaces SNS's default one, so it also allows
    `cloudwatch.amazonaws.com` to publish for this environment's alarms. Without that, alarm actions fail.
  - Failures the code handles don't reach the functions' Errors metrics (the API answers 500, and the processor
    marks the climb failed), so log metric filters count them in `Climb/<env>`.
  - The pre sign-up trigger's Errors metric counts every sign-up turned away at the cap, so its alarm counts only
    other `[ERROR]` lines and timeouts.
- **Logs:** each Lambda (API, processor, re-analysis, the deploy's re-analysis trigger, pre sign-up) writes to
  its own CloudWatch log group, kept 30 days, named `ClimbApiStack-<env>-{Api,ApiAccess,Processor,Reanalyze,
  ReanalyzeOnDeploy}Logs…` and `ClimbAuthStack-<env>-PreSignUpLogs…`. The API logs unhandled errors (500s),
  analyzer failures and browser error reports (`client-error` lines, scrubbed). The HTTP API has an access log
  (path, status, timings, authorizer and integration errors; no IPs or user IDs). CloudFront has no access logs.

## Environments: two sites, nothing shared

Dev and prod run the same code with separate everything: user pool, table, buckets, API, Lambdas and CloudFront.
The same email on both is two unrelated accounts with separate passwords. Deploying one doesn't touch the other.
Dev is the test bed: changes go there first. Dev deletes everything when its stacks are deleted; prod
(`retainData`) keeps the user pool, table and data bucket, and the pool and table have deletion protection. Treat
prod as real users' data.

Each environment's settings are in `environments.json`. Physical resource IDs change only if a resource is
replaced; look them up with `aws cloudformation describe-stack-resources --stack-name <stack>`. The maintainer's
IDs, account and live state are in the private ops notes.

## Operations

`<deployer>` is a profile for the least-privilege `climb-deployer` role (`deployer-role.yaml`); `<admin>` is an
admin profile, used only by the sysop scripts and for changes to `ClimbGitHubDeployStack`.

| Task | How |
| --- | --- |
| Review a change | `cd app/infra && npx cdk diff -c environment=<env> --profile <deployer>` (add `--method=template` for stacks that don't exist yet). Watch for replacements of the user pool, table or buckets |
| Release | Merge to main (the normal path): `release.yml` runs the checks, releases dev with `release.sh dev --yes`, runs `integration-tests (dev)` (`integration_tests.sh dev`: read-only, no credentials), then releases prod automatically if both passed; no approval. A push that changes only `*.md` files runs the checks and skips dev, the integration tests and prod (job `changes`, a `git diff` of the pushed range); any other file releases as usual. Credentials come from GitHub OIDC and the environment's release role; settings from the environment's secrets `CLIMB_ENVIRONMENTS_JSON` and `AWS_ROLE_ARN` (README "Continuous delivery"). Pull requests run the checks only, with no AWS credentials |
| Quick dev deploy | `app/scripts/release.sh dev --profile <deployer> [--yes]` from any branch on the maintainer's Mac, to test a fix (about a minute): deploy.sh, publish_web.sh, then `reanalysis_status.py --wait` until no climb is queued, then smoke checks (site, config.json, a public API route, 401 without a token). Exit 1: some climbs aren't on the new build; 2: the wait timed out. The next merge to main redeploys dev from main. An analyzer change deployed this way re-analyzes every dev climb, and again when main is deployed |
| Manual prod release | `release.sh prod --profile <deployer>`, for emergencies only (pipeline broken, GitHub Actions down) and only when the maintainer asks. Afterwards merge the same commit to main, so main matches the live sites |
| Pipeline access | `ClimbGitHubDeployStack` (`github-deploy-roles.yaml`: the OIDC provider and the two release roles) is changed only from the maintainer's Mac with `<admin>` (README "Continuous delivery"); the pipeline can't deploy it |
| Deploy | `app/scripts/deploy.sh <env> --profile <deployer> [--yes]`. It builds the Lambda bundle and deploys all five stacks. `--yes` skips CDK's IAM approval |
| Re-analysis progress | `app/.venv/bin/python app/scripts/reanalysis_status.py <env> --profile <deployer> [--wait]`: counts per state against the stack's `AnalyzerBuild`, through the CDK lookup role. Or the Sysop page |
| Publish the site | `app/scripts/publish_web.sh <env> --profile <deployer> --yes`. It builds, writes `config.json` from the stack outputs, uploads and invalidates. Then `rm -rf app/frontend/dist` |
| Add a sysop | Add the email to that environment's `sysops` in `environments.json` (the account must exist there already), deploy, then sign out and back in |
| Import tracks | `app/.venv/bin/python app/scripts/import_gpx.py <env> --profile <admin> --email EMAIL FILES...`. It skips file names already in the account and doesn't bring labels |
| Analyzer change | Edit `climb_core/analyzer.py` (bump `VERSION` and its docstring's change list for anything people would notice), check locally (`src/run_report.py`: 0 failing checks), optionally try it on dev with a quick dev deploy, then merge to main. Each deploy re-analyzes every outdated climb in every account by itself; the release waits for it. Anything left (failed, stalled) shows on the Sysop page, which can re-run it |
| Master analysis | Static: `src/run_report.py` writes `report/master-analysis.txt`. Web: the owner's Report page downloads it (`GET /api/report/master`). Change `audit.LIMITATIONS` when the model changes |
| Social sign-in | `set_sign_in_keys.py <env> --profile <admin> <providers>`, list them in `identityProviders`, deploy, publish (README "Social sign-in") |
| Research | `research/climb-lab [--env dev\|prod\|local] login\|pull\|status\|terrain\|fitness\|crosscheck\|windows\|upload\|reprocess`. `crosscheck test-data/*.gpx` works without signing in. Prod sign-in needs `researchClient` |
| Test sign-up end to end | Call Cognito's JSON API the way `cognito.ts` does, with an SES mailbox-simulator address (`success+<label>@simulator.amazonses.com`: no inbox, no effect on sending reputation). Confirm it with a 15-minute federation token limited to `AdminConfirmSignUp` and `AdminDeleteUser` on that pool, run the checks with the account's tokens, then delete it. It counts toward the cap while it exists |

Merges to main flow to dev and then prod automatically, once dev's release and integration tests pass, so merge
to main only what's ready for prod. Agents release by merging to main, not by running `release.sh prod`; a manual
prod release is for emergencies only, when the maintainer asks. Sysop scripts (`import_gpx.py`,
`set_sign_in_keys.py`) and one-off checks stay local. Never change prod data or accounts without the maintainer's
explicit confirmation.

## Build and check

- **Setup:** README "Setup". Python 3.12 is in `app/.venv`. The CDK CLI is pinned in `app/infra/node_modules`
  (aws-cdk 2.1144.0, aws-cdk-lib 2.272.0), so run it with `npx cdk`.
- **Frontend:** `cd app/frontend && npm run build` (typecheck plus Vite), then `rm -rf dist`.
- **Python:** there's no linter in the venv. Check syntax with `ast.parse` or `py_compile`, and set
  `PYTHONDONTWRITEBYTECODE=1`.
- **CDK:** `npx cdk synth -c environment=<env> --quiet -o /private/tmp/<dir>` checks the config and templates
  without touching AWS. Without a real `environments.json`, prefix it with
  `CLIMB_ENVIRONMENTS_FILE=environments.example.json`. In a fresh clone, run `app/scripts/build_lambda.sh` and
  `app/scripts/build_rust_lambda.sh` first: synth reads `app/build/lambda` and `app/build/rust-lambda`.
- **Rust:** from `app/rust`, run `cargo fmt --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo test --workspace --release`,
  `cargo build --workspace --release`, and the aarch64 check: on a Mac
  `cargo-zigbuild check --workspace --all-targets --target aarch64-unknown-linux-gnu` with `app/.venv/bin` on PATH
  (`build_rust_lambda.sh` installs it; plain `cargo check` fails there because aws-lc-sys compiles C), on the arm
  CI runner plain `cargo check` for that target. Then run
  `cargo run -p climb-fixture-scan -- --root fixtures --report .tmp/fixture-scan.json`. Gate and benchmark
  outputs go in `app/rust/.tmp/` (git-ignored); clean it and `target/` afterwards.
  The workspace uses Rust 2024 and exact toolchain/MSRV 1.100.1. Its `climb-weather-cli` commands are `plan`, `key`,
  `validate`, `normalize-snodas`, `normalize-awdb`, `inspect-hrrr`, `segment`, and `benchmark-snodas`; all are local
  and offline. `app/scripts/build_rust_lambda.sh` builds the deployed weather Lambdas (`deploy.sh` runs it;
  synth needs `app/build/rust-lambda/`).
- **CI:** `checks.yml` runs all of the above (frontend, Python syntax, Lambda bundle plus synth, Rust gate,
  static report) and a gitleaks scan on every pull request, on `ubuntu-24.04-arm`. Pin every action to a full
  commit SHA.
- **Locally:** `app/.venv/bin/python app/backend/local_server.py`, plus `npm run dev` in `app/frontend`
  (http://localhost:5173).
- **Static report:** `app/.venv/bin/python src/run_report.py [--data DIR]` (default `test-data/`; 0 failing
  checks expected), then open `report/index.html`. Its outputs are git-ignored.

## Working rules

- Don't add ordinary Python or frontend tests to the repo. Rust migration tests are explicitly allowed only with
  generated synthetic fixtures or approved minimal public non-personal fixtures. Private GPX data, results,
  coordinates, route names, production payloads, identifiers, signed URLs, credentials and secrets must never enter
  Rust fixtures or logs. Put other ad hoc checks in `/private/tmp` and delete them afterwards.
- Don't create markdown files. Updating README.md, TODO.md (open work items), SECURITY.md (the security policy
  GitHub shows), this file and the private ops notes (`.kiro/steering/climb-ops.md`, keeping its backup in step)
  is fine.
- `research/references/` and `climb_core/levels.json` hold facts and URLs only, never copied page text.
- This tree is a public repository. Keep account IDs, resource IDs, ARNs, profile and IAM user names, personal
  emails, user handles and IDs, live state and absolute home-directory paths out of committed files: they go in the
  private ops notes or in `environments.json`. Use placeholders (`<account-id>`, `111111111111`, `example.com`,
  `you@example.com`) in docs and examples.
- Personal data stays out of the tree or in git-ignored paths. `test-data/` holds the maintainer's own tracks,
  published deliberately; don't add anyone else's tracks, and don't copy anything from his private exports
  without his say. Generated reports (`report/data.*`, `master-analysis.txt`) are never committed.
- Before anything is committed, check `git add --dry-run .` for files that must stay private.
- Actions logs are public. Anything a workflow prints must hold no account or resource IDs, ARNs, emails or user
  data: the release runs in CI mode (`CLIMB_CI=1`), `ci_mask.py` masks what's read at run time, and new script
  output in CI never prints IDs.
- Answer simple questions directly, and correct the user when they're wrong.

## Gotchas

- **zsh:** the tool shell is zsh, where `$VAR:x` is a modifier (`$ACCT:role` breaks). Write `${ACCT}`, or put longer
  scripts in a file and run them with `bash`.
- **`/tmp`:** it's `/private/tmp`. Write a file and run it in separate tool calls, not the same batch.
- **Old AWS CLI versions:** they can silently drop newer response fields, such as deletion protection. Read those
  with boto3 from `app/.venv`.
- **`cdk diff`:** it covers all stacks by default. `--all` gets an "unknown option" warning and is ignored.
- **Retained resources:** they're kept even when a first create rolls back. A failed first prod deploy can leave a
  user pool, table or bucket behind that blocks a retry.
- **`sysops`:** an email with no account in that pool fails the Auth stack deploy.
- **New sites:** DNS may stay cached as NXDOMAIN for up to 15 minutes after a site's records first appear.
- **Headless screenshots:** Chrome's `--headless=new --screenshot` with `--virtual-time-budget` works against
  `vite preview` or the deployed site. Against `npm run dev`, Vite's live-reload connection stalls it. Locally,
  `?devsignin=1` signs in as the dev user.
- **Handles:** no dots, ever. The site serves a path whose last part has a dot as a file (`SPA_REWRITE`), so
  `/u/jane.doe` would 404.
- **Changing the user pool:** required attributes and the pool's schema can't change in place (a replacement wipes
  dev and fails on prod). Keep new profile fields in the table, not in Cognito.
