mod common;

use climb_weather::{
    cache::{CacheCoordinator, CacheKeys, CacheStore, MemoryCacheStore},
    contracts::acquisition::{AcquisitionMessage, Product, Variable},
    source::{ALLOWED_HOSTS, PlannedObject, requests_for_window},
};
use climb_weather_lambda::{
    acquire::{
        AWDB_FINAL_AFTER_SECONDS, RequestOutcome, acquire_all, requests_for_message, summarize,
    },
    fetch::{FetchError, SourceFetcher},
    s3_cache::is_staging_key,
};
use common::{GRIB, START, SyntheticDecoder, payload};
use std::sync::Mutex;

const HRRR_INDEX: &str = "1:0:d=x:TMP:2 m above ground:1 hour fcst:\n2:100:d=x:UGRD:10 m above ground:1 hour fcst:\n3:200:d=x:VGRD:10 m above ground:1 hour fcst:\n4:300:d=x:APCP:surface:0-1 hour acc fcst:\n5:400:d=x:CRAIN:surface:1 hour fcst:\n6:500:d=x:CSNOW:surface:1 hour fcst:\n7:600:d=x:CICEP:surface:1 hour fcst:\n8:700:d=x:CFRZR:surface:1 hour fcst:\n9:800:d=x:SNOD:surface:1 hour fcst:\n10:900:d=x:HGT:surface:1 hour fcst:\n";

/// Serves synthetic payloads for every planned object and records what was asked for.
#[derive(Default)]
struct FakeFetcher {
    missing_snodas: bool,
    seen: Mutex<Vec<(String, String)>>,
}

impl SourceFetcher for FakeFetcher {
    fn get(&self, object: &PlannedObject, _max_bytes: u64) -> Result<Vec<u8>, FetchError> {
        self.seen
            .lock()
            .unwrap()
            .push((object.host.to_owned(), object.path_and_query.clone()));
        let path = &object.path_and_query;
        if path.ends_with(".idx") {
            return Ok(HRRR_INDEX.as_bytes().to_vec());
        }
        if path.ends_with(".grib2") {
            assert!(object.range.is_some(), "HRRR messages are always ranged");
            return Ok(GRIB.to_vec());
        }
        if path.contains("SNODAS_") {
            if self.missing_snodas {
                return Err(FetchError::NotFound(404));
            }
            let date = path.rsplit('_').next().unwrap().trim_end_matches(".tar");
            return Ok(common::snodas_archive(date));
        }
        if path.contains("/stations?") {
            return Ok(common::awdb_catalog());
        }
        Ok(common::awdb_chunk(path.contains("%3AWA%3A")))
    }

    fn content_length(&self, object: &PlannedObject) -> Result<u64, FetchError> {
        self.seen
            .lock()
            .unwrap()
            .push((object.host.to_owned(), object.path_and_query.clone()));
        Ok(1_000)
    }
}

fn run(
    store: &MemoryCacheStore,
    fetcher: &FakeFetcher,
    now: i64,
    receives: u32,
) -> climb_weather_lambda::acquire::AcquireSummary {
    let requests = requests_for_window(START, START + 7_200).unwrap();
    acquire_all(
        &CacheCoordinator::new(store.clone()),
        fetcher,
        &SyntheticDecoder,
        &requests,
        now,
        "SYNTHETIC-WRITER",
        receives,
    )
}

#[test]
fn a_window_is_fetched_once_and_then_served_from_the_cache() {
    let store = MemoryCacheStore::default();
    let fetcher = FakeFetcher::default();
    let later = START + 30 * 86_400;
    let first = run(&store, &fetcher, later, 1);
    let total = requests_for_window(START, START + 7_200).unwrap().len();
    assert_eq!(first.counts.get("fetched"), Some(&total), "{first:?}");
    assert!(!first.retry);
    let seen = fetcher.seen.lock().unwrap().clone();
    let indexes = seen
        .iter()
        .filter(|(_, path)| path.ends_with(".idx"))
        .count();
    assert_eq!(indexes, 5, "one index per HRRR run");
    for (host, path) in &seen {
        assert!(ALLOWED_HOSTS.contains(&host.as_str()));
        let lower = path.to_ascii_lowercase();
        for forbidden in ["lat=", "lon=", "latitude", "longitude", "bbox", "point="] {
            assert!(!lower.contains(forbidden), "{path}");
        }
    }
    assert!(store.keys().unwrap().iter().all(|key| !is_staging_key(key)));
    assert!(
        store
            .keys()
            .unwrap()
            .iter()
            .all(|key| !key.as_str().ends_with("lock.json"))
    );
    let second = run(&store, &fetcher, later, 1);
    assert_eq!(second.counts.get("cached"), Some(&total));
    assert_eq!(
        fetcher.seen.lock().unwrap().len(),
        seen.len(),
        "no new fetches"
    );
    for request in requests_for_window(START, START + 7_200).unwrap() {
        let bytes = CacheCoordinator::new(store.clone())
            .read_complete(&request)
            .unwrap()
            .unwrap();
        assert_eq!(bytes, payload(&request));
    }
}

#[test]
fn recent_station_days_are_refused_and_missing_sources_retry_three_times() {
    let store = MemoryCacheStore::default();
    let fetcher = FakeFetcher {
        missing_snodas: true,
        ..Default::default()
    };
    let soon = START + 7_200 + 3_600;
    let summary = run(&store, &fetcher, soon, 1);
    assert_eq!(summary.counts.get("not_yet_final"), Some(&4));
    assert_eq!(summary.counts.get("source_missing"), Some(&1));
    assert!(summary.retry);
    for request in requests_for_window(START, START + 7_200).unwrap() {
        let manifest = CacheKeys::manifest(&request).unwrap();
        let cached = store.head(&manifest).unwrap().is_some();
        assert_eq!(
            cached,
            request.product == Product::Hrrr,
            "{:?}",
            request.product
        );
        assert!(
            store
                .head(&CacheKeys::lock(&request).unwrap())
                .unwrap()
                .is_none()
        );
    }
    let summary = run(&store, &fetcher, soon, 3);
    assert!(
        !summary.retry,
        "a missing source is not retried after the third receive"
    );
    let day = 1_768_435_200;
    let summary = run(
        &store,
        &FakeFetcher::default(),
        day + AWDB_FINAL_AFTER_SECONDS,
        1,
    );
    assert_eq!(summary.counts.get("fetched"), Some(&5));
    assert!(!summary.retry);
}

#[test]
fn retry_follows_outcomes() {
    assert!(!summarize(&[RequestOutcome::Cached, RequestOutcome::Fetched], 1).retry);
    assert!(summarize(&[RequestOutcome::Busy], 1).retry);
    assert!(
        summarize(
            &[RequestOutcome::Failed {
                code: "FETCH_FAILED",
                retryable: true
            }],
            5
        )
        .retry
    );
    assert!(
        !summarize(
            &[RequestOutcome::Failed {
                code: "DECODE_FAILED",
                retryable: false
            }],
            1
        )
        .retry
    );
    assert!(summarize(&[RequestOutcome::SourceMissing], 2).retry);
    assert!(!summarize(&[RequestOutcome::SourceMissing], 3).retry);
    assert!(!summarize(&[RequestOutcome::NotYetFinal], 1).retry);
}

#[test]
fn messages_expand_to_requests_without_positions() {
    let window = AcquisitionMessage::window(START, START + 3_600).unwrap();
    let requests = requests_for_message(&window, START + 86_400).unwrap();
    assert!(
        requests
            .iter()
            .any(|request| request.variable == Variable::SurfaceHeight)
    );
    let daily = requests_for_message(&AcquisitionMessage::Daily, 1_772_373_600).unwrap();
    assert_eq!(daily.len(), 5);
    assert_eq!(daily[0].product, Product::Snodas);
    assert_eq!(daily[0].date.as_str(), "2026-03-01");
    assert!(
        daily[1..]
            .iter()
            .all(|request| request.date.as_str() == "2026-02-28")
    );
    let single = requests_for_message(&AcquisitionMessage::Request(daily[0].clone()), 0).unwrap();
    assert_eq!(single, vec![daily[0].clone()]);
}
