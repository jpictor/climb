use climb_weather::{
    alignment::{
        AlignmentError, IntervalValue, TimedValue, hold_interval, hold_snodas_daily,
        interpolate_hourly,
    },
    contracts::{
        cache::Sha256,
        time::{MAX_EPOCH_S, MIN_EPOCH_S, UtcInstant, epoch_in_range},
        weather::{Confidence, PrecipitationKind, ReasonCode, SnowGround, SourceOutcome},
    },
    engine::{
        DecodedProvenance, DecodedWeatherFields, DepthField, DepthUnit, EngineError,
        GridCellWeather, ModelPrecipitation, SourceMetadata, StationSelectionOutcome,
        StationUnavailable, StationWeatherFields, TemperatureField, TemperatureUnit, TrackInterval,
        build_from_decoded,
    },
    lapse::adjust_temperature,
    precipitation::{ModelPhaseFlags, classify_model},
    segment::{BandSample, build_segments, merge_short_excursions, stabilize_snow_samples},
    snow_ground::infer,
    source::awdb::AwdbElement,
    wind_chill::calculate,
};
use std::collections::BTreeMap;
#[test]
fn interpolation_stays_between_finite_hourly_endpoints() {
    for left in -50..=50 {
        for right in [-50, -1, 0, 1, 50] {
            let samples = [
                TimedValue {
                    epoch_s: 0,
                    value: f64::from(left),
                },
                TimedValue {
                    epoch_s: 3_600,
                    value: f64::from(right),
                },
            ];
            for epoch in [0, 1, 1_799, 1_800, 3_599, 3_600] {
                let value = interpolate_hourly(&samples, epoch).unwrap();
                assert!(value >= f64::from(left.min(right)) && value <= f64::from(left.max(right)));
            }
        }
    }
}

#[test]
fn inference_functions_return_typed_unknowns_or_errors_for_non_finite_inputs() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(adjust_temperature(value, 0.0).is_err());
        assert!(calculate(value, 10.0).is_err());
        assert_eq!(
            classify_model(value, Some(ModelPhaseFlags::default())).kind,
            PrecipitationKind::Unknown
        );
        assert_eq!(
            infer(Some(value), Some(0.0), None).state,
            SnowGround::Unknown
        );
    }
}

#[test]
fn snow_ground_never_raises_modeled_confidence_to_high() {
    for left in [0.0, 9.99, 10.0, 100.0] {
        for right in [0.0, 9.99, 10.0, 100.0] {
            let result = infer(Some(left), Some(right), Some(true));
            assert_ne!(result.confidence, Confidence::High);
        }
    }
}

fn extreme_metadata(source: &str) -> SourceMetadata {
    SourceMetadata {
        product: source.to_owned(),
        source_version: "SYNTHETIC_V1".to_owned(),
        source_sha256: Sha256::parse("a".repeat(64)).unwrap(),
        normalized_sha256: None,
        native_valid_from: UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        native_valid_to: UtcInstant::parse("2000-01-02T00:00:00Z").unwrap(),
        spatial_resolution_m: Some(3_000.0),
        temporal_resolution_s: 3_600,
        cache_object: None,
        source_url: None,
        limitations: Vec::new(),
    }
}

fn timed_pair(start: i64, end: i64, value: f64) -> Vec<TimedValue> {
    vec![
        TimedValue {
            epoch_s: start,
            value,
        },
        TimedValue {
            epoch_s: end,
            value,
        },
    ]
}

fn extreme_fields(start: i64, end: i64) -> DecodedWeatherFields {
    DecodedWeatherFields {
        cells: BTreeMap::from([(
            1,
            GridCellWeather {
                temperature: TemperatureField {
                    unit: TemperatureUnit::Celsius,
                    samples: timed_pair(start, end, 0.0),
                },
                wind_u_mps: timed_pair(start, end, 2.0),
                wind_v_mps: timed_pair(start, end, 0.0),
                precipitation: vec![IntervalValue {
                    start_epoch_s: start,
                    end_epoch_s: end,
                    value: ModelPrecipitation {
                        amount_mm: 0.0,
                        flags: Some(ModelPhaseFlags::default()),
                    },
                }],
                hrrr_snow_depth: DepthField {
                    unit: DepthUnit::Millimetres,
                    samples: timed_pair(start, end, 0.0),
                },
            },
        )]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: start,
                    value: 0.0,
                }],
            },
        )]),
        stations: BTreeMap::new(),
        provenance: DecodedProvenance {
            weather_build: "SYNTHETIC_WEATHER_BUILD".to_owned(),
            hrrr: extreme_metadata("HRRR"),
            snodas: extreme_metadata("SNODAS"),
            awdb: None,
        },
    }
}

fn extreme_interval(start: i64, end: i64) -> TrackInterval {
    TrackInterval {
        start_epoch_s: start,
        end_epoch_s: end,
        start_distance_m: 0.0,
        end_distance_m: 10.0,
        hrrr_cell_distance_m: 0.0,
        hrrr_elevation_mismatch_m: 0.0,
        snodas_cell_distance_m: 0.0,
        station_distance_m: None,
        station_elevation_mismatch_m: None,
        filled: false,
        gap_before: false,
        pass: 0,
        hrrr_cell_id: 1,
        snodas_cell_id: 1,
        station_key: None,
        station_selection: StationSelectionOutcome::NotAttempted,
    }
}

fn generated() -> UtcInstant {
    UtcInstant::parse("2000-01-01T00:00:00Z").unwrap()
}

#[test]
fn contract_epoch_bounds_are_the_first_and_last_second_of_years_1_and_9999() {
    assert_eq!(MIN_EPOCH_S, -62_135_596_800);
    assert_eq!(MAX_EPOCH_S, 253_402_300_799);
    assert!(epoch_in_range(MIN_EPOCH_S) && epoch_in_range(MAX_EPOCH_S));
    assert!(!epoch_in_range(MIN_EPOCH_S - 1) && !epoch_in_range(MAX_EPOCH_S + 1));
}

#[test]
fn extreme_track_intervals_return_structured_errors() {
    let fields = extreme_fields(0, 3_600);
    for (start, end) in [
        (i64::MIN, i64::MAX),
        (i64::MIN, 0),
        (0, i64::MAX),
        (i64::MAX - 1, i64::MAX),
        (i64::MIN, i64::MIN + 1),
        (MIN_EPOCH_S - 1, 60),
        (0, MAX_EPOCH_S + 1),
    ] {
        assert_eq!(
            build_from_decoded(generated(), &[extreme_interval(start, end)], &fields),
            Err(EngineError::InvalidInterval),
            "accepted interval {start}..{end}"
        );
    }
}

#[test]
fn extreme_source_samples_and_intervals_return_structured_errors() {
    let track = [extreme_interval(0, 60)];
    for (start, end) in [(i64::MIN, 3_600), (0, i64::MAX), (i64::MIN, i64::MAX)] {
        let fields = extreme_fields(start, end);
        assert_eq!(
            build_from_decoded(generated(), &track, &fields),
            Err(EngineError::InvalidInterval)
        );
        let mut fields = extreme_fields(0, 3_600);
        fields.cells.get_mut(&1).unwrap().precipitation[0].start_epoch_s = start;
        fields.cells.get_mut(&1).unwrap().precipitation[0].end_epoch_s = end;
        assert_eq!(
            build_from_decoded(generated(), &track, &fields),
            Err(EngineError::InvalidInterval)
        );
    }
    let mut fields = extreme_fields(0, 3_600);
    fields.snodas_cells.get_mut(&1).unwrap().samples[0].epoch_s = i64::MIN;
    assert_eq!(
        build_from_decoded(generated(), &track, &fields),
        Err(EngineError::InvalidInterval)
    );
}

#[test]
fn extreme_station_values_return_structured_errors() {
    let mut fields = extreme_fields(0, 3_600);
    fields.provenance.awdb = Some(extreme_metadata("AWDB"));
    fields.stations.insert(
        7,
        StationWeatherFields {
            station_id: "SYNTHETIC_STATION".to_owned(),
            temperature_c: timed_pair(0, 3_600, 0.0),
            precipitation: Vec::new(),
            snow_depth_mm: Vec::new(),
            unavailable: vec![StationUnavailable {
                element: AwdbElement::Tobs,
                start_epoch_s: i64::MIN,
                end_epoch_s: i64::MAX,
                reason: ReasonCode::MissingSource,
                outcome: SourceOutcome::Missing,
            }],
        },
    );
    let mut interval = extreme_interval(0, 60);
    interval.station_key = Some(7);
    interval.station_distance_m = Some(100.0);
    interval.station_elevation_mismatch_m = Some(0.0);
    interval.station_selection = StationSelectionOutcome::Selected;
    assert_eq!(
        build_from_decoded(generated(), &[interval], &fields),
        Err(EngineError::InvalidInterval)
    );
    let station = fields.stations.get_mut(&7).unwrap();
    station.unavailable.clear();
    station.temperature_c = timed_pair(i64::MIN, i64::MAX, 0.0);
    assert_eq!(
        build_from_decoded(generated(), &[interval], &fields),
        Err(EngineError::InvalidInterval)
    );
}

#[test]
fn hourly_samples_at_both_extremes_return_structured_errors() {
    for (samples, epoch) in [
        (timed_pair(i64::MIN, i64::MAX, 1.0), 0),
        (timed_pair(i64::MIN, i64::MIN + 1, 1.0), i64::MIN),
        (timed_pair(i64::MAX - 1, i64::MAX, 1.0), i64::MAX),
        (timed_pair(0, 3_600, 1.0), i64::MIN),
        (timed_pair(0, 3_600, 1.0), i64::MAX),
    ] {
        assert_eq!(
            interpolate_hourly(&samples, epoch),
            Err(AlignmentError::InvalidInterval)
        );
    }
    assert_eq!(
        interpolate_hourly(
            &timed_pair(MAX_EPOCH_S - 3_600, MAX_EPOCH_S, 2.0),
            MAX_EPOCH_S - 1
        ),
        Ok(2.0)
    );
}

#[test]
fn daily_samples_at_both_extremes_return_structured_errors() {
    for (epoch, sample) in [
        (i64::MAX, i64::MIN),
        (i64::MAX, 0),
        (0, i64::MIN),
        (i64::MIN, i64::MIN),
    ] {
        let samples = [TimedValue {
            epoch_s: sample,
            value: 1.0,
        }];
        assert_eq!(
            hold_snodas_daily(&samples, epoch),
            Err(AlignmentError::InvalidInterval)
        );
    }
    let samples = [TimedValue {
        epoch_s: MIN_EPOCH_S,
        value: 1.0,
    }];
    assert_eq!(
        hold_snodas_daily(&samples, MAX_EPOCH_S),
        Err(AlignmentError::StaleSource)
    );
}

#[test]
fn source_intervals_at_extremes_return_structured_errors() {
    let intervals = [IntervalValue {
        start_epoch_s: i64::MIN,
        end_epoch_s: i64::MAX,
        value: 1_u8,
    }];
    assert_eq!(
        hold_interval(&intervals, 0),
        Err(AlignmentError::InvalidInterval)
    );
}

fn band<T>(start: i64, end: i64, value: T) -> BandSample<T> {
    BandSample {
        start_epoch_s: start,
        end_epoch_s: end,
        start_distance_m: 0.0,
        end_distance_m: 0.0,
        band: Some(value),
        confidence: Confidence::Medium,
        reasons: Vec::new(),
        provenance: Vec::new(),
        cell_id: 0,
        pass: 0,
        gap_before: false,
        filled: false,
    }
}

#[test]
fn segmentation_helpers_tolerate_extreme_intervals_without_overflow() {
    let mut samples = vec![
        band(i64::MIN, i64::MIN + 1, 1),
        band(i64::MIN + 1, i64::MAX, 2),
        band(i64::MAX, i64::MAX, 1),
    ];
    merge_short_excursions(&mut samples);
    assert_eq!(samples[1].band, Some(2));
    let mut snow = vec![
        BandSample {
            cell_id: 1,
            ..band(i64::MIN, i64::MIN + 1, SnowGround::Likely)
        },
        BandSample {
            cell_id: 1,
            end_distance_m: 1_000.0,
            ..band(i64::MIN + 1, i64::MAX, SnowGround::Unlikely)
        },
        BandSample {
            cell_id: 1,
            ..band(i64::MAX, i64::MAX, SnowGround::Likely)
        },
    ];
    stabilize_snow_samples(&mut snow);
    assert_eq!(snow[1].band, Some(SnowGround::Unlikely));
    assert_eq!(build_segments(&samples).len(), 3);
}
