//! Acquisition core: one queue message becomes full-region source requests; each missing
//! request is leased, fetched from its provider, checked by decoding, and completed in the
//! cache. Nothing here sees an account, a climb or a position.

use crate::{
    decode::{FieldDecoder, hrrr_field_kind},
    fetch::{FetchError, SourceFetcher, max_bytes},
    logging,
    s3_cache::sha256_hex,
    time_util::{date_start_epoch_s, instant},
};
use climb_weather::{
    cache::{
        CacheCoordinator, CacheKeys, CacheOutcome, CacheStore, LifecycleMetadata, ObjectRange,
        SourceManifest,
    },
    contracts::{
        Version1,
        acquisition::{AcquisitionMessage, AcquisitionRequest, Product},
        cache::{CacheIdentity, CacheLease, CacheState, RetentionClass, Sha256},
    },
    source::{
        PlanError, PlannedObject,
        awdb::{AwdbCatalogParser, AwdbChunkParser, ProviderTimeZone},
        daily_requests,
        hrrr::HrrrExpected,
        plan::{hrrr_message_from_index, utc_date},
        plan_acquisition, requests_for_window,
    },
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

pub const LEASE_SECONDS: i64 = 15 * 60;
/// AWDB is cached only once a station-local day is over everywhere in pnw-v1 (the Pacific
/// standard day ends at 08:00Z the next day), so a partial day is never frozen into the
/// immutable cache.
pub const AWDB_FINAL_AFTER_SECONDS: i64 = 32 * 3_600;
pub const MAX_CONCURRENT_REQUESTS: usize = 4;
/// A missing HRRR or SNODAS object is retried until the message's third receive.
pub const SOURCE_MISSING_RETRY_RECEIVES: u32 = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestOutcome {
    Cached,
    Fetched,
    Busy,
    SourceMissing,
    NotYetFinal,
    Quarantined,
    Failed { code: &'static str, retryable: bool },
}

impl RequestOutcome {
    fn label(self) -> &'static str {
        match self {
            Self::Cached => "cached",
            Self::Fetched => "fetched",
            Self::Busy => "busy",
            Self::SourceMissing => "source_missing",
            Self::NotYetFinal => "not_yet_final",
            Self::Quarantined => "quarantined",
            Self::Failed { .. } => "failed",
        }
    }
}

/// The requests one message asks for. `daily` uses the UTC date of `now_epoch_s`.
pub fn requests_for_message(
    message: &AcquisitionMessage,
    now_epoch_s: i64,
) -> Result<Vec<AcquisitionRequest>, PlanError> {
    match message {
        AcquisitionMessage::Window {
            start_epoch_s,
            end_epoch_s,
        } => requests_for_window(*start_epoch_s, *end_epoch_s),
        AcquisitionMessage::Daily => daily_requests(&utc_date(now_epoch_s)?),
        AcquisitionMessage::Request(request) => {
            plan_acquisition(request)?;
            Ok(vec![request.clone()])
        }
    }
}

/// One run's HRRR index file and the length of its GRIB2 object, or why they are unavailable.
type IndexEntry = Result<(Arc<Vec<u8>>, u64), FetchError>;

/// HRRR index files and object lengths, shared by the requests of one invocation so each run's
/// index is fetched once.
#[derive(Default)]
pub struct IndexCache {
    entries: Mutex<BTreeMap<String, IndexEntry>>,
}

impl IndexCache {
    fn get<F: SourceFetcher>(&self, fetcher: &F, index_object: &PlannedObject) -> IndexEntry {
        let mut entries = self.entries.lock().map_err(|_| FetchError::Transport)?;
        if let Some(entry) = entries.get(&index_object.path_and_query) {
            return entry.clone();
        }
        let message_object = PlannedObject {
            path_and_query: index_object
                .path_and_query
                .trim_end_matches(".idx")
                .to_owned(),
            ..index_object.clone()
        };
        let entry = fetcher.content_length(&message_object).and_then(|length| {
            fetcher
                .get(index_object, max_bytes(Product::Hrrr, index_object))
                .map(|index| (Arc::new(index), length))
        });
        if entry.as_ref().is_ok() || entry.as_ref().is_err_and(|error| !error.retryable()) {
            entries.insert(index_object.path_and_query.clone(), entry.clone());
        }
        entry
    }
}

/// Native validity of one request's object: HRRR [run, run + 1 h] (the f01 valid hour), SNODAS
/// [d 06Z, d+1 06Z], AWDB the Pacific standard day [d 08Z, d+1 08Z].
pub fn native_validity(request: &AcquisitionRequest) -> Option<(i64, i64)> {
    let day = date_start_epoch_s(&request.date)?;
    Some(match request.product {
        Product::Hrrr => {
            let run = day + i64::from(request.hour?.get()) * 3_600;
            (run, run + 3_600)
        }
        Product::Snodas => (day + 6 * 3_600, day + 30 * 3_600),
        Product::Awdb => (day + 8 * 3_600, day + 32 * 3_600),
        Product::GlobalHourly => return None,
    })
}

fn describe(request: &AcquisitionRequest) -> (&'static str, &'static str, &'static str) {
    match request.product {
        Product::Hrrr => (
            "application/octet-stream",
            "grib-rs-hrrr-v1",
            "NOAA High-Resolution Rapid Refresh (HRRR), NOAA Open Data Dissemination on AWS",
        ),
        Product::Snodas => (
            "application/x-tar",
            "snodas-g02158-v1",
            "NOAA NOHRSC Snow Data Assimilation System (SNODAS), NSIDC G02158",
        ),
        _ => (
            "application/json",
            "awdb-v1",
            "USDA NRCS Air and Water Database (SNOTEL), AWDB REST API",
        ),
    }
}

/// The cache manifest of one fetched object.
pub fn manifest_for(
    request: &AcquisitionRequest,
    object: &PlannedObject,
    payload: &[u8],
    retrieved_at_epoch_s: i64,
) -> Option<SourceManifest> {
    let (from, to) = native_validity(request)?;
    let (content_type, decoder, citation) = describe(request);
    let scope = match request.product {
        Product::Awdb => "pnw_v1",
        _ => "full_conus",
    };
    Some(SourceManifest {
        version: Version1,
        identity: CacheIdentity {
            version: Version1,
            request: request.clone(),
        },
        state: CacheState::Staged,
        source_object: format!("https://{}{}", object.host, object.path_and_query),
        source_range: object.range.map(|range| ObjectRange {
            start: range.start,
            end_inclusive: range.end_inclusive,
        }),
        source_sha256: Sha256::parse(sha256_hex(payload)).ok()?,
        normalized_sha256: None,
        bytes: payload.len() as u64,
        content_type: content_type.to_owned(),
        native_valid_from: instant(from)?,
        native_valid_to: instant(to)?,
        retrieved_at: instant(retrieved_at_epoch_s)?,
        decoder: decoder.to_owned(),
        citation: citation.to_owned(),
        lifecycle: LifecycleMetadata {
            retention: RetentionClass::RawSource,
            immutable: true,
            complete_manifest_required: true,
        },
        metadata: BTreeMap::from([("scope".to_owned(), scope.to_owned())]),
    })
}

fn validate_payload<D: FieldDecoder>(
    decoder: &D,
    request: &AcquisitionRequest,
    payload: &[u8],
) -> bool {
    match request.product {
        Product::Hrrr => {
            let (Some(field), Some((_, valid))) =
                (hrrr_field_kind(request.variable), native_validity(request))
            else {
                return false;
            };
            decoder
                .hrrr_cells(
                    payload,
                    HrrrExpected {
                        field,
                        valid_at_epoch_second: valid,
                    },
                    &[],
                )
                .is_ok()
        }
        Product::Snodas => decoder.snodas(payload).is_ok(),
        Product::Awdb if request.chunk.is_none() => AwdbCatalogParser::parse(payload).is_ok(),
        // The data endpoint omits station time zones; any zone checks the document's shape.
        Product::Awdb => AwdbChunkParser::parse_with_timezones(payload, |_| {
            ProviderTimeZone::parse("+00:00").ok()
        })
        .is_ok(),
        Product::GlobalHourly => false,
    }
}

fn release_lease<S: CacheStore>(store: &S, request: &AcquisitionRequest, writer: &str) {
    let Ok(lock_key) = CacheKeys::lock(request) else {
        return;
    };
    if let Ok(Some(lock)) = store.read(&lock_key)
        && serde_json::from_slice::<CacheLease>(&lock.bytes)
            .is_ok_and(|lease| lease.writer == writer)
        && let Ok(checksum) = Sha256::parse(sha256_hex(&lock.bytes))
    {
        let _ = store.delete_if_checksum(&lock_key, &checksum);
    }
}

fn fetch_payload<F: SourceFetcher>(
    fetcher: &F,
    index: &IndexCache,
    request: &AcquisitionRequest,
) -> Result<(PlannedObject, Vec<u8>), RequestOutcome> {
    let plan = plan_acquisition(request).map_err(|_| RequestOutcome::Failed {
        code: "PLAN_INVALID",
        retryable: false,
    })?;
    let object = plan.objects.first().ok_or(RequestOutcome::Failed {
        code: "PLAN_INVALID",
        retryable: false,
    })?;
    let fetch_failure = |error: FetchError| match error {
        FetchError::NotFound(_) => RequestOutcome::SourceMissing,
        error => RequestOutcome::Failed {
            code: "FETCH_FAILED",
            retryable: error.retryable(),
        },
    };
    let object = if request.product == Product::Hrrr {
        let (index_bytes, length) = index.get(fetcher, object).map_err(fetch_failure)?;
        hrrr_message_from_index(request, &index_bytes, length).map_err(|error| match error {
            PlanError::HrrrVariableMissing => RequestOutcome::SourceMissing,
            _ => RequestOutcome::Failed {
                code: "HRRR_INDEX_INVALID",
                retryable: false,
            },
        })?
    } else {
        object.clone()
    };
    let bytes = fetcher
        .get(&object, max_bytes(request.product, &object))
        .map_err(fetch_failure)?;
    Ok((object, bytes))
}

/// Brings one request into the cache unless it is already complete.
pub fn acquire_request<S, F, D>(
    coordinator: &CacheCoordinator<S>,
    fetcher: &F,
    decoder: &D,
    index: &IndexCache,
    request: &AcquisitionRequest,
    now_epoch_s: i64,
    writer: &str,
) -> RequestOutcome
where
    S: CacheStore,
    F: SourceFetcher,
    D: FieldDecoder,
{
    let failed = |code, retryable| RequestOutcome::Failed { code, retryable };
    let Ok(manifest_key) = CacheKeys::manifest(request) else {
        return failed("PLAN_INVALID", false);
    };
    match coordinator.store().head(&manifest_key) {
        Ok(Some(_)) => return RequestOutcome::Cached,
        Ok(None) => {}
        Err(_) => return failed("CACHE_UNAVAILABLE", true),
    }
    if request.product == Product::Awdb {
        let Some(day) = date_start_epoch_s(&request.date) else {
            return failed("PLAN_INVALID", false);
        };
        if day + AWDB_FINAL_AFTER_SECONDS > now_epoch_s {
            return RequestOutcome::NotYetFinal;
        }
    }
    let (Some(now), Some(expires)) = (instant(now_epoch_s), instant(now_epoch_s + LEASE_SECONDS))
    else {
        return failed("CLOCK_INVALID", true);
    };
    let lease = CacheLease {
        version: Version1,
        writer: writer.to_owned(),
        acquired_at: now.clone(),
        started_at: now.clone(),
        expires_at: expires,
    };
    match coordinator.acquire(request, &lease, &now) {
        Ok(
            CacheOutcome::LeaseAcquired
            | CacheOutcome::LeaseRenewedAfterExpiry
            | CacheOutcome::LeaseAlreadyOwned,
        ) => {}
        Ok(CacheOutcome::AlreadyComplete) => return RequestOutcome::Cached,
        Ok(CacheOutcome::Busy) => return RequestOutcome::Busy,
        Ok(_) | Err(_) => return failed("CACHE_LEASE_FAILED", true),
    }
    let (object, payload) = match fetch_payload(fetcher, index, request) {
        Ok(fetched) => fetched,
        Err(outcome) => {
            release_lease(coordinator.store(), request, writer);
            return outcome;
        }
    };
    if !validate_payload(decoder, request, &payload) {
        release_lease(coordinator.store(), request, writer);
        return failed("DECODE_FAILED", false);
    }
    let Some(manifest) = manifest_for(request, &object, &payload, now_epoch_s) else {
        release_lease(coordinator.store(), request, writer);
        return failed("MANIFEST_INVALID", false);
    };
    match coordinator.complete(request, &lease, &now, manifest, payload) {
        Ok(CacheOutcome::Completed) => RequestOutcome::Fetched,
        Ok(CacheOutcome::AlreadyComplete) => RequestOutcome::Cached,
        Ok(CacheOutcome::ConflictQuarantined) => RequestOutcome::Quarantined,
        Ok(_) | Err(_) => {
            release_lease(coordinator.store(), request, writer);
            failed("CACHE_WRITE_FAILED", true)
        }
    }
}

/// Counts of request outcomes for one message, and whether the message should be retried.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AcquireSummary {
    pub counts: BTreeMap<&'static str, usize>,
    pub failure_codes: BTreeMap<&'static str, usize>,
    pub retry: bool,
}

pub fn summarize(outcomes: &[RequestOutcome], receive_count: u32) -> AcquireSummary {
    let mut summary = AcquireSummary::default();
    for outcome in outcomes {
        *summary.counts.entry(outcome.label()).or_default() += 1;
        match outcome {
            RequestOutcome::Busy => summary.retry = true,
            RequestOutcome::SourceMissing if receive_count < SOURCE_MISSING_RETRY_RECEIVES => {
                summary.retry = true;
            }
            RequestOutcome::Failed { code, retryable } => {
                *summary.failure_codes.entry(code).or_default() += 1;
                summary.retry |= retryable;
            }
            _ => {}
        }
    }
    summary
}

/// Runs every request with up to four at a time on scoped threads (blocking; call it from
/// `spawn_blocking`), logs one summary line, and returns the summary.
pub fn acquire_all<S, F, D>(
    coordinator: &CacheCoordinator<S>,
    fetcher: &F,
    decoder: &D,
    requests: &[AcquisitionRequest],
    now_epoch_s: i64,
    writer: &str,
    receive_count: u32,
) -> AcquireSummary
where
    S: CacheStore,
    F: SourceFetcher,
    D: FieldDecoder,
{
    let index = IndexCache::default();
    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(vec![RequestOutcome::Busy; requests.len()]);
    std::thread::scope(|scope| {
        for _ in 0..MAX_CONCURRENT_REQUESTS.min(requests.len()) {
            scope.spawn(|| {
                loop {
                    let position = next.fetch_add(1, Ordering::SeqCst);
                    let Some(request) = requests.get(position) else {
                        break;
                    };
                    let outcome = acquire_request(
                        coordinator,
                        fetcher,
                        decoder,
                        &index,
                        request,
                        now_epoch_s,
                        writer,
                    );
                    if let Ok(mut outcomes) = outcomes.lock() {
                        outcomes[position] = outcome;
                    }
                }
            });
        }
    });
    let outcomes = outcomes.into_inner().unwrap_or_default();
    let summary = summarize(&outcomes, receive_count);
    logging::line(json!({
        "acquire": {
            "requests": requests.len(),
            "outcomes": summary.counts,
            "failures": summary.failure_codes,
            "retry": summary.retry,
        }
    }));
    summary
}
