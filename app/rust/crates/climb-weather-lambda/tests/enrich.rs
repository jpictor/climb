mod common;

use climb_weather::{
    cache::MemoryCacheStore,
    contracts::{
        acquisition::{Product, Variable},
        compat::PreviousWeather,
        time::UtcInstant,
        weather::{Confidence, WeatherSource},
        weather_item::{LayerAvailability, WeatherItemError, WeatherItemState, WeatherSummary},
    },
    source::requests_for_window,
};
use climb_weather_lambda::{
    document::{failure_state, snapshot_item, status_item},
    enrich::{EnrichInput, EnrichOutcome, ParsedProfile, enrich, parse_profile},
};
use common::{START, SyntheticDecoder, complete, payload, result_json};

const BUILD: &str = "weather-v1+0000000000";

fn now() -> UtcInstant {
    UtcInstant::parse("2026-02-01T00:00:00Z").unwrap()
}

fn cache(
    skip: impl Fn(&climb_weather::contracts::acquisition::AcquisitionRequest) -> bool,
) -> MemoryCacheStore {
    let store = MemoryCacheStore::default();
    for request in requests_for_window(START, START + 7_200).unwrap() {
        if !skip(&request) {
            complete(&store, &request, payload(&request));
        }
    }
    store
}

fn run(store: MemoryCacheStore, result: Option<&[u8]>, proceed: bool) -> EnrichOutcome {
    enrich(
        store,
        &SyntheticDecoder,
        &EnrichInput {
            result_json: result,
            weather_build: BUILD,
            now: now(),
            proceed_with_missing: proceed,
        },
    )
    .unwrap()
}

#[test]
fn profile_intervals_follow_the_stored_samples() {
    let ParsedProfile::Track {
        positions,
        intervals,
        window,
    } = parse_profile(&result_json(47.0, -121.0)).unwrap()
    else {
        panic!("expected a track");
    };
    assert_eq!(positions.len(), 25);
    assert_eq!(window, (START, START + 7_200));
    assert_eq!(intervals.len(), 24);
    assert_eq!(intervals[0].start_epoch_s, START);
    assert_eq!(intervals[23].end_epoch_s, START + 7_200);
    assert!((intervals[1].start_distance_m - 160.9344).abs() < 1e-6);
    assert!(intervals[10].filled && intervals[10].gap_before && intervals[11].gap_before);
    assert!(!intervals[9].filled && !intervals[12].gap_before);
    assert_eq!((intervals[11].pass, intervals[12].pass), (0, 1));
    assert!(intervals[2].elevation_m.is_some() && intervals[3].elevation_m.is_some());
}

#[test]
fn a_fully_cached_window_yields_a_snapshot_with_station_data() {
    let outcome = run(cache(|_| false), Some(&result_json(47.0, -121.0)), false);
    let EnrichOutcome::Snapshot {
        snapshot,
        state,
        summary,
        missing,
    } = outcome
    else {
        panic!("expected a snapshot, got {outcome:?}");
    };
    assert_eq!(missing, 0);
    assert!(matches!(
        state,
        WeatherItemState::Ready | WeatherItemState::Partial
    ));
    assert_eq!(summary.temperature, LayerAvailability::Available);
    assert_eq!(summary.wind, LayerAvailability::Available);
    assert_ne!(summary.overall_confidence, Confidence::Unknown);
    assert_eq!(snapshot.provenance.weather_build, BUILD);
    assert!(
        snapshot.provenance.internal_errors.is_empty(),
        "{:?}",
        snapshot.provenance.internal_errors
    );
    let sources = snapshot
        .owner
        .sources
        .iter()
        .map(|source| source.source)
        .collect::<Vec<_>>();
    assert!(sources.contains(&WeatherSource::Hrrr));
    assert!(sources.contains(&WeatherSource::Snodas));
    assert!(sources.contains(&WeatherSource::Awdb));
    let owner = serde_json::to_string(&snapshot.owner_projection()).unwrap();
    for private in [
        "SYNTHETIC:WA:SNTL",
        "weather-cache/",
        "sha256",
        "\"lat\"",
        "\"lon\"",
    ] {
        assert!(!owner.contains(private), "owner projection leaks {private}");
    }
    assert_eq!(snapshot.owner.generated_at, now());
}

#[test]
fn a_missing_hrrr_or_snodas_object_waits_then_builds_partially() {
    let missing_hour = |request: &climb_weather::contracts::acquisition::AcquisitionRequest| {
        request.product == Product::Hrrr
            && request.variable == Variable::WindU10m
            && request.hour.is_some_and(|hour| hour.get() == 16)
    };
    let outcome = run(cache(missing_hour), Some(&result_json(47.0, -121.0)), false);
    assert!(
        matches!(outcome, EnrichOutcome::WaitingCache { missing: 1 }),
        "{outcome:?}"
    );
    let outcome = run(cache(missing_hour), Some(&result_json(47.0, -121.0)), true);
    let EnrichOutcome::Snapshot {
        snapshot, missing, ..
    } = outcome
    else {
        panic!("expected a snapshot");
    };
    assert_eq!(missing, 1);
    assert!(
        snapshot
            .provenance
            .internal_errors
            .contains(&"sources_missing:1".to_owned())
    );
    let snodas = |request: &climb_weather::contracts::acquisition::AcquisitionRequest| {
        request.product == Product::Snodas
    };
    let outcome = run(cache(snodas), Some(&result_json(47.0, -121.0)), false);
    assert!(matches!(
        outcome,
        EnrichOutcome::WaitingCache { missing: 1 }
    ));
    assert!(
        enrich(
            cache(snodas),
            &SyntheticDecoder,
            &EnrichInput {
                result_json: Some(&result_json(47.0, -121.0)),
                weather_build: BUILD,
                now: now(),
                proceed_with_missing: true,
            },
        )
        .is_err_and(|error| error.code() == "SOURCES_MISSING" && !error.retryable())
    );
}

#[test]
fn missing_station_data_is_not_a_wait_and_leaves_stations_unattempted() {
    let outcome = run(
        cache(|request| request.product == Product::Awdb && request.chunk == Some(2)),
        Some(&result_json(47.0, -121.0)),
        false,
    );
    let EnrichOutcome::Snapshot { snapshot, .. } = outcome else {
        panic!("expected a snapshot");
    };
    assert!(
        snapshot
            .provenance
            .internal_errors
            .contains(&"awdb_not_cached".to_owned())
    );
    assert!(
        snapshot
            .owner
            .sources
            .iter()
            .all(|source| source.source != WeatherSource::Awdb)
    );
}

#[test]
fn climbs_outside_coverage_or_without_a_profile_read_nothing() {
    let empty = MemoryCacheStore::default();
    assert!(matches!(
        run(empty.clone(), Some(&result_json(39.7, -105.0)), false),
        EnrichOutcome::OutsideCoverage
    ));
    assert!(matches!(
        run(empty.clone(), None, false),
        EnrichOutcome::NotApplicable
    ));
    let no_profile = br#"{"start_epoch": 1768492800.0, "kind": "no-climb"}"#;
    assert!(matches!(
        run(empty.clone(), Some(no_profile), false),
        EnrichOutcome::NotApplicable
    ));
    assert!(empty.keys().unwrap().is_empty());
    assert!(
        enrich(
            empty,
            &SyntheticDecoder,
            &EnrichInput {
                result_json: Some(b"not json"),
                weather_build: BUILD,
                now: now(),
                proceed_with_missing: false,
            },
        )
        .is_err_and(|error| error.code() == "RESULT_MALFORMED")
    );
}

fn summary() -> WeatherSummary {
    WeatherSummary {
        temperature: LayerAvailability::Available,
        precipitation: LayerAvailability::Available,
        wind: LayerAvailability::Partial,
        snow_ground: LayerAvailability::Unknown,
        overall_confidence: Confidence::Medium,
    }
}

#[test]
fn weather_json_documents_have_the_shape_the_api_reads() {
    let ready = snapshot_item(
        WeatherItemState::Ready,
        BUILD,
        now(),
        ("OWNER_KEY".to_owned(), "PRIVATE_KEY".to_owned()),
        summary(),
        now(),
    );
    assert_eq!(
        serde_json::to_value(&ready).unwrap(),
        serde_json::json!({
            "version": 1,
            "state": "READY",
            "weather_build": BUILD,
            "generated_at": "2026-02-01T00:00:00Z",
            "owner_key": "OWNER_KEY",
            "private_key": "PRIVATE_KEY",
            "summary": {
                "temperature": "available",
                "precipitation": "available",
                "wind": "partial",
                "snow_ground": "unknown",
                "overall_confidence": "medium"
            },
            "error": null,
            "updated_at": "2026-02-01T00:00:00Z"
        })
    );
    let previous = PreviousWeather {
        weather_build: "weather-v1+1111111111".to_owned(),
        generated_at: UtcInstant::parse("2026-01-20T00:00:00Z").unwrap(),
        summary: summary(),
    };
    assert_eq!(failure_state(Some(&previous)), WeatherItemState::Stale);
    assert_eq!(failure_state(None), WeatherItemState::Failed);
    let error = WeatherItemError {
        code: "HRRR_DECODE_FAILED".to_owned(),
        at: now(),
        retryable: false,
    };
    let stale = status_item(
        WeatherItemState::Stale,
        now(),
        Some(error.clone()),
        Some(("SYNTHETIC_SUB", "0000000000000000", &previous)),
    );
    let value = serde_json::to_value(&stale).unwrap();
    assert_eq!(value["state"], "STALE");
    assert_eq!(value["weather_build"], "weather-v1+1111111111");
    assert_eq!(value["generated_at"], "2026-01-20T00:00:00Z");
    assert_eq!(
        value["owner_key"],
        "weather-context/SYNTHETIC_SUB/0000000000000000/weather-v1+1111111111.owner.json"
    );
    assert_eq!(value["error"]["code"], "HRRR_DECODE_FAILED");
    assert_eq!(value["error"]["retryable"], false);
    let failed = serde_json::to_value(status_item(
        WeatherItemState::Failed,
        now(),
        Some(error),
        None,
    ))
    .unwrap();
    assert_eq!(failed["state"], "FAILED");
    assert!(failed["owner_key"].is_null() && failed["summary"].is_null());
    let waiting = serde_json::to_value(status_item(
        WeatherItemState::WaitingCache,
        now(),
        None,
        None,
    ))
    .unwrap();
    assert_eq!(waiting["state"], "WAITING_CACHE");
    let outside = serde_json::to_value(status_item(
        WeatherItemState::OutsideCoverage,
        now(),
        None,
        None,
    ))
    .unwrap();
    assert_eq!(outside["state"], "OUTSIDE_COVERAGE");
    let not_applicable = serde_json::to_value(status_item(
        WeatherItemState::NotApplicable,
        now(),
        None,
        None,
    ))
    .unwrap();
    assert_eq!(not_applicable["state"], "NOT_APPLICABLE");
}
