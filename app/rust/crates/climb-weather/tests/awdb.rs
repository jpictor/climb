use climb_weather::{
    source::awdb::{
        AmbiguousHour, AwdbCatalogParser, AwdbChunkParser, AwdbElement, AwdbError, AwdbRecord,
        AwdbUnavailableReason, ProviderTimeZone,
    },
    spatial::{NearestStation, StationCandidate, StationSelector},
};

#[test]
fn fixed_pnw_catalog_parses_synthetic_and_raw_provider_shapes() {
    let json = br#"{"stations":[
        {"station_id":"SYNTHETIC_WA","state":"WA","elevation":1000.0,"elevation_unit":"ft","timezone":"America/Los_Angeles","elements":["TOBS","PREC","SNWD","WTEQ"]},
        {"station_id":"SYNTHETIC_ID","state":"ID","elevation":500.0,"elevation_unit":"m","timezone":"-07:00","elements":["TOBS"]}
    ]}"#;
    let catalog = AwdbCatalogParser::parse(json).unwrap();
    assert_eq!(catalog.stations.len(), 2);
    assert!((catalog.stations[0].elevation_m - 304.8).abs() < 1e-9);
    assert!(catalog.stations[0].elements.contains(&AwdbElement::Wteq));

    let provider =
        include_bytes!("../../../fixtures/contracts/awdb-catalog-complete-shape-v1.json");
    let provider_catalog = AwdbCatalogParser::parse(provider).unwrap();
    assert_eq!(provider_catalog.stations[0].station_id, "000:WA:SNTL");
    assert!(
        provider_catalog.stations[0]
            .elements
            .contains(&AwdbElement::Prec)
    );
    assert!(
        provider_catalog.stations[0]
            .unsupported_elements
            .contains("TMAX")
    );
    assert!(
        provider_catalog.stations[0]
            .unsupported_elements
            .contains("TMIN")
    );
}

#[test]
fn observations_apply_provider_timezone_qc_and_all_unit_conversions() {
    let json = br#"{"observations":[
        {"station_id":"SYNTHETIC_STATION","timezone":"-08:00","element":"TOBS","local_time":"2026-01-02T01:00:00","fold":null,"value":32.0,"unit":"degF","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"-08:00","element":"PREC","local_time":"2026-01-02T01:00:00","fold":null,"value":2.0,"unit":"in","qc":"V"},
        {"station_id":"SYNTHETIC_STATION","timezone":"-08:00","element":"SNWD","local_time":"2026-01-02T01:00:00","fold":null,"value":10.0,"unit":"in","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"-08:00","element":"WTEQ","local_time":"2026-01-02T01:00:00","fold":null,"value":3.0,"unit":"in","qc":"A"}
    ]}"#;
    let chunk = AwdbChunkParser::parse(json).unwrap();
    let values = chunk.available().collect::<Vec<_>>();
    let value = |element| {
        values
            .iter()
            .find(|value| value.element == element)
            .unwrap()
            .value_si
    };
    assert!(value(AwdbElement::Tobs).abs() < 1e-9);
    assert!((value(AwdbElement::Prec) - 50.8).abs() < 1e-9);
    assert!((value(AwdbElement::Snwd) - 254.0).abs() < 1e-9);
    assert!((value(AwdbElement::Wteq) - 76.2).abs() < 1e-9);
}

#[test]
fn raw_provider_shape_retains_missing_qc_and_available_records() {
    let chunk = AwdbChunkParser::parse(include_bytes!(
        "../../../fixtures/contracts/awdb-provider-v1.json"
    ))
    .unwrap();
    assert_eq!(chunk.records.len(), 5);
    assert_eq!(chunk.available().count(), 3);
    assert!(chunk.records.iter().any(|record| matches!(
        record,
        AwdbRecord::Unavailable {
            reason: AwdbUnavailableReason::MissingValue,
            ..
        }
    )));
    assert!(chunk.records.iter().any(|record| matches!(
        record,
        AwdbRecord::Unavailable {
            reason: AwdbUnavailableReason::InvalidQualityControl,
            utc_epoch_second: Some(_),
            ..
        }
    )));

    let flat = br#"[{"stationTriplet":"000:OR:SNTL","dataTimeZone":-8,"elementCode":"SNWD","unitName":"inches","values":[{"date":"2000-01-01 00:00","value":2.0,"flag":"V"}]}]"#;
    let flat = AwdbChunkParser::parse(flat).unwrap();
    assert_eq!(flat.available().next().unwrap().value_si, 50.8);
}

#[test]
fn cumulative_precipitation_differences_and_marks_resets() {
    let json = br#"{"observations":[
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"PREC","local_time":"2026-01-02T01:00:00","fold":null,"value":10.0,"unit":"mm","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"PREC","local_time":"2026-01-02T02:00:00","fold":null,"value":13.5,"unit":"mm","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"PREC","local_time":"2026-01-02T03:00:00","fold":null,"value":1.0,"unit":"mm","qc":"A"}
    ]}"#;
    let chunk = AwdbChunkParser::parse(json).unwrap();
    let increments = AwdbChunkParser::precipitation_increments(&chunk, &[]).unwrap();
    assert_eq!(increments.len(), 2);
    assert_eq!(increments[0].amount_mm, 3.5);
    assert!(!increments[0].reset);
    assert_eq!(increments[1].amount_mm, 1.0);
    assert!(increments[1].reset);
}

#[test]
fn precipitation_requires_adjacent_records_and_accepts_explicit_cross_day_carry() {
    let chunk = AwdbChunkParser::parse(br#"{"observations":[
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"PREC","local_time":"2026-01-02T00:00:00","fold":null,"value":11.0,"unit":"mm","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"PREC","local_time":"2026-01-02T01:00:00","fold":null,"value":12.0,"unit":"mm","qc":"R"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"PREC","local_time":"2026-01-02T02:00:00","fold":null,"value":14.0,"unit":"mm","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"PREC","local_time":"2026-01-02T03:00:00","fold":null,"value":15.5,"unit":"mm","qc":"A"}
    ]}"#).unwrap();
    let prior = [climb_weather::source::awdb::AwdbObservation {
        station_id: "SYNTHETIC_STATION".to_owned(),
        element: AwdbElement::Prec,
        utc_epoch_second: 1_767_308_400,
        value_si: 10.0,
        provider_qc: vec!["A".to_owned()],
    }];
    let increments = AwdbChunkParser::precipitation_increments(&chunk, &prior).unwrap();
    assert_eq!(increments.len(), 2);
    assert_eq!(increments[0].utc_epoch_second, 1_767_312_000);
    assert_eq!(increments[0].amount_mm, 1.0);
    assert_eq!(increments[1].utc_epoch_second, 1_767_322_800);
    assert_eq!(increments[1].amount_mm, 1.5);
}

#[test]
fn provider_named_timezone_handles_both_dst_boundaries_and_ambiguous_fold() {
    let zone = ProviderTimeZone::parse("America/Los_Angeles").unwrap();
    assert_eq!(
        zone.local_to_utc("2026-03-08T02:30:00", None).unwrap_err(),
        AwdbError::NonexistentTime
    );
    assert_eq!(
        zone.local_to_utc("2026-11-01T01:30:00", None).unwrap_err(),
        AwdbError::AmbiguousTime
    );
    let earlier = zone
        .local_to_utc("2026-11-01T01:30:00", Some(AmbiguousHour::Earlier))
        .unwrap();
    let later = zone
        .local_to_utc("2026-11-01T01:30:00", Some(AmbiguousHour::Later))
        .unwrap();
    assert_eq!(later - earlier, 3600);
}

#[test]
fn corrupt_missing_duplicate_oversized_and_implausible_inputs_never_panic() {
    let corrupt = std::panic::catch_unwind(|| AwdbChunkParser::parse(b"{"));
    assert!(corrupt.is_ok());
    assert_eq!(corrupt.unwrap().unwrap_err(), AwdbError::InvalidJson);

    let records = AwdbChunkParser::parse(br#"{"observations":[
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"TOBS","local_time":"2026-01-02T01:00:00","fold":null,"value":null,"unit":"degC","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"TOBS","local_time":"2026-01-02T02:00:00","fold":null,"value":100.0,"unit":"degC","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"TOBS","local_time":"2026-01-02T03:00:00","fold":null,"value":0.0,"unit":"degC","qc":"R"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"TOBS","local_time":"2026-01-02T04:00:00","fold":null,"value":0.0,"unit":"degC","qc":"A"},
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"TOBS","local_time":"2026-01-02T04:00:00","fold":null,"value":1.0,"unit":"degC","qc":"A"}
    ]}"#).unwrap();
    assert_eq!(records.records.len(), 5);
    assert_eq!(records.available().count(), 0);
    assert_eq!(
        records
            .records
            .iter()
            .filter(|record| matches!(
                record,
                AwdbRecord::Unavailable {
                    reason: AwdbUnavailableReason::Duplicate,
                    ..
                }
            ))
            .count(),
        2
    );
    assert!(
        records
            .records
            .iter()
            .filter_map(|record| match record {
                AwdbRecord::Unavailable {
                    utc_epoch_second, ..
                } => *utc_epoch_second,
                AwdbRecord::Available { .. } => None,
            })
            .count()
            >= 3
    );

    let invalid_time = AwdbChunkParser::parse(br#"{"observations":[
        {"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"TOBS","local_time":"SYNTHETIC_INVALID","fold":null,"value":0.0,"unit":"degC","qc":"A"}
    ]}"#).unwrap();
    assert!(matches!(
        &invalid_time.records[0],
        AwdbRecord::Unavailable {
            reason: AwdbUnavailableReason::InvalidTime,
            utc_epoch_second: None,
            ..
        }
    ));
    assert_eq!(
        AwdbChunkParser::parse(&vec![b' '; 8 * 1024 * 1024 + 1]).unwrap_err(),
        AwdbError::SizeLimit
    );
}

#[test]
fn local_station_selection_cannot_shape_acquisition() {
    let selector = NearestStation {
        maximum_distance_m: 20_000.0,
        maximum_elevation_mismatch_m: 500.0,
    };
    let candidates = [
        StationCandidate {
            station_id: "SYNTHETIC_FAR",
            distance_m: 10_000.0,
            elevation_mismatch_m: 100.0,
        },
        StationCandidate {
            station_id: "SYNTHETIC_NEAR",
            distance_m: 2_000.0,
            elevation_mismatch_m: -200.0,
        },
    ];
    let selected = selector.select(&candidates).unwrap();
    assert_eq!(selected.station_id, "SYNTHETIC_NEAR");
    assert_eq!(selected.elevation_mismatch_m, -200.0);
}
