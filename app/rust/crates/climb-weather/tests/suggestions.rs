use climb_weather::{
    alignment::{IntervalValue, TimedValue},
    contracts::{
        cache::Sha256,
        time::{DecimalOne, UtcInstant},
        weather::{
            Confidence, LayerProvenance, PrecipitationKind, PrecipitationValue, ReasonCode,
            SnowGround, SuggestionKind, WeatherSource,
        },
    },
    engine::{
        DecodedProvenance, DecodedWeatherFields, DepthField, DepthUnit, EngineSample,
        GridCellWeather, LayerState, ModelPrecipitation, SourceMetadata, StationSelectionOutcome,
        StationUnavailable, StationWeatherFields, TemperatureField, TemperatureUnit, TrackInterval,
        build_from_decoded, build_snapshot,
    },
    precipitation::ModelPhaseFlags,
    source::awdb::{
        AwdbChunk, AwdbElement, AwdbObservation, AwdbRecord, AwdbUnavailableReason,
        PrecipitationIncrement,
    },
};
use std::collections::BTreeMap;

fn state<T>(value: T, confidence: Confidence, sources: Vec<WeatherSource>) -> LayerState<T> {
    LayerState {
        value,
        confidence,
        reasons: vec![ReasonCode::TwoModeledSourcesAgree],
        provenance: LayerProvenance {
            sources,
            evidence: vec![climb_weather::contracts::weather::EvidenceStatus::Modeled],
            modeled: true,
            filled: false,
        },
    }
}

fn sample(start: i64, snow: SnowGround, confidence: Confidence) -> EngineSample {
    EngineSample {
        start_epoch_s: start,
        end_epoch_s: start + 60,
        start_distance_m: start as f64,
        end_distance_m: start as f64 + 10.0,
        temperature_c: state(
            Some(DecimalOne::new(-1.0).unwrap()),
            Confidence::Low,
            vec![WeatherSource::Hrrr],
        ),
        wind_kmh: state(
            Some(DecimalOne::new(10.0).unwrap()),
            Confidence::Low,
            vec![WeatherSource::Hrrr],
        ),
        wind_chill_c: state(
            Some(DecimalOne::new(-4.0).unwrap()),
            Confidence::Low,
            vec![WeatherSource::Hrrr],
        ),
        precipitation: state(
            PrecipitationValue {
                amount_mm: Some(DecimalOne::new(0.0).unwrap()),
                kind: PrecipitationKind::None,
            },
            Confidence::Low,
            vec![WeatherSource::Hrrr],
        ),
        snow_ground: state(
            snow,
            confidence,
            vec![WeatherSource::Snodas, WeatherSource::Hrrr],
        ),
        filled: false,
        gap_before: false,
        pass: 0,
        cell_id: start as u64,
        snodas_cell_id: start as u64,
    }
}

fn metadata(source: &str) -> SourceMetadata {
    SourceMetadata {
        product: source.to_owned(),
        source_version: "SYNTHETIC_V1".to_owned(),
        source_sha256: Sha256::parse("a".repeat(64)).unwrap(),
        normalized_sha256: Some(Sha256::parse("b".repeat(64)).unwrap()),
        native_valid_from: UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        native_valid_to: UtcInstant::parse("2000-01-03T00:00:00Z").unwrap(),
        spatial_resolution_m: Some(3_000.0),
        temporal_resolution_s: 3_600,
        cache_object: Some(format!("SYNTHETIC_{source}_OBJECT")),
        source_url: Some(format!("SYNTHETIC_{source}_SOURCE")),
        limitations: vec!["synthetic source limitations".to_owned()],
    }
}

fn cell(temperature_c: f64, start: i64, end: i64) -> GridCellWeather {
    GridCellWeather {
        temperature: TemperatureField {
            unit: TemperatureUnit::Celsius,
            samples: vec![
                TimedValue {
                    epoch_s: start,
                    value: temperature_c,
                },
                TimedValue {
                    epoch_s: end,
                    value: temperature_c,
                },
            ],
        },
        wind_u_mps: vec![
            TimedValue {
                epoch_s: start,
                value: 2.0,
            },
            TimedValue {
                epoch_s: end,
                value: 2.0,
            },
        ],
        wind_v_mps: vec![
            TimedValue {
                epoch_s: start,
                value: 0.0,
            },
            TimedValue {
                epoch_s: end,
                value: 0.0,
            },
        ],
        precipitation: vec![IntervalValue {
            start_epoch_s: start,
            end_epoch_s: end,
            value: ModelPrecipitation {
                amount_mm: 0.2,
                flags: Some(ModelPhaseFlags {
                    snow: true,
                    ..Default::default()
                }),
            },
        }],
        hrrr_snow_depth: DepthField {
            unit: DepthUnit::Millimetres,
            samples: vec![
                TimedValue {
                    epoch_s: start,
                    value: 20.0,
                },
                TimedValue {
                    epoch_s: end,
                    value: 20.0,
                },
            ],
        },
    }
}

fn provenance() -> DecodedProvenance {
    DecodedProvenance {
        weather_build: "SYNTHETIC_WEATHER_BUILD".to_owned(),
        hrrr: metadata("HRRR"),
        snodas: metadata("SNODAS"),
        awdb: Some(metadata("AWDB")),
    }
}

#[test]
fn precipitation_boundaries_split_track_intervals_before_classification() {
    let mut weather = cell(0.0, 0, 7_200);
    weather.precipitation = vec![
        IntervalValue {
            start_epoch_s: 0,
            end_epoch_s: 3_600,
            value: ModelPrecipitation {
                amount_mm: 0.0,
                flags: Some(ModelPhaseFlags::default()),
            },
        },
        IntervalValue {
            start_epoch_s: 3_600,
            end_epoch_s: 7_200,
            value: ModelPrecipitation {
                amount_mm: 1.0,
                flags: Some(ModelPhaseFlags {
                    rain: true,
                    ..Default::default()
                }),
            },
        },
    ];
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, weather)]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 0.0,
                }],
            },
        )]),
        stations: BTreeMap::new(),
        provenance: provenance(),
    };
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &[TrackInterval {
            start_epoch_s: 0,
            end_epoch_s: 7_200,
            start_distance_m: 0.0,
            end_distance_m: 1_000.0,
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
        }],
        &fields,
    )
    .unwrap();
    assert_eq!(private.owner.layers.precipitation.len(), 2);
    assert_eq!(
        private.owner.layers.precipitation[0].value.kind,
        PrecipitationKind::None
    );
    assert_eq!(private.owner.layers.precipitation[0].end_epoch_s.0, 3_600);
    assert_eq!(
        private.owner.layers.precipitation[1].value.kind,
        PrecipitationKind::Rain
    );
    assert_eq!(private.precipitation_sources.len(), 2);
}

#[test]
fn emits_only_likely_medium_surface_snow_suggestions() {
    let snapshot = build_snapshot(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &[
            sample(0, SnowGround::Likely, Confidence::Medium),
            sample(60, SnowGround::Likely, Confidence::Low),
            sample(120, SnowGround::Possible, Confidence::Medium),
        ],
    )
    .unwrap();
    assert_eq!(snapshot.suggestions.len(), 1);
    assert_eq!(snapshot.suggestions[0].kind, SuggestionKind::SurfaceSnow);
    assert_eq!(snapshot.suggestions[0].confidence, Confidence::Medium);
}

fn awdb_observation(element: AwdbElement, epoch_s: i64, value_si: f64) -> AwdbRecord {
    AwdbRecord::Available {
        observation: AwdbObservation {
            station_id: "SYNTHETIC_STATION".to_owned(),
            element,
            utc_epoch_second: epoch_s,
            value_si,
            provider_qc: vec!["A".to_owned()],
        },
    }
}

#[test]
fn route_cells_station_disagreement_reset_and_wind_chill_reach_private_snapshot() {
    let station = StationWeatherFields::from_awdb(
        "SYNTHETIC_STATION",
        &AwdbChunk {
            records: vec![
                awdb_observation(AwdbElement::Tobs, 0, 5.0),
                awdb_observation(AwdbElement::Tobs, 3_600, 5.0),
                awdb_observation(AwdbElement::Snwd, 0, 0.0),
                awdb_observation(AwdbElement::Snwd, 3_600, 0.0),
                AwdbRecord::Unavailable {
                    station_id: "SYNTHETIC_STATION".to_owned(),
                    element: AwdbElement::Tobs,
                    local_time: "SYNTHETIC_TIME".to_owned(),
                    utc_epoch_second: Some(0),
                    reason: AwdbUnavailableReason::InvalidQualityControl,
                    provider_qc: vec!["SYNTHETIC_REJECTED".to_owned()],
                },
                AwdbRecord::Unavailable {
                    station_id: "SYNTHETIC_STATION".to_owned(),
                    element: AwdbElement::Prec,
                    local_time: "SYNTHETIC_TIME".to_owned(),
                    utc_epoch_second: Some(3_600),
                    reason: AwdbUnavailableReason::InvalidQualityControl,
                    provider_qc: vec!["SYNTHETIC_REJECTED".to_owned()],
                },
                AwdbRecord::Unavailable {
                    station_id: "SYNTHETIC_STATION".to_owned(),
                    element: AwdbElement::Snwd,
                    local_time: "SYNTHETIC_TIME".to_owned(),
                    utc_epoch_second: Some(0),
                    reason: AwdbUnavailableReason::InvalidQualityControl,
                    provider_qc: vec!["SYNTHETIC_REJECTED".to_owned()],
                },
            ],
        },
        &[PrecipitationIncrement {
            station_id: "SYNTHETIC_STATION".to_owned(),
            utc_epoch_second: 3_600,
            amount_mm: 0.3,
            reset: true,
        }],
        0,
        3_600,
    )
    .unwrap();
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, 0, 3_600)), (2, cell(8.0, 0, 3_600))]),
        snodas_cells: BTreeMap::from([
            (
                1,
                DepthField {
                    unit: DepthUnit::Millimetres,
                    samples: vec![TimedValue {
                        epoch_s: 0,
                        value: 20.0,
                    }],
                },
            ),
            (
                2,
                DepthField {
                    unit: DepthUnit::Millimetres,
                    samples: vec![TimedValue {
                        epoch_s: 0,
                        value: 20.0,
                    }],
                },
            ),
        ]),
        stations: BTreeMap::from([(7, station)]),
        provenance: provenance(),
    };
    let track = [
        TrackInterval {
            start_epoch_s: 0,
            end_epoch_s: 60,
            start_distance_m: 0.0,
            end_distance_m: 10.0,
            hrrr_cell_distance_m: 0.0,
            hrrr_elevation_mismatch_m: 0.0,
            snodas_cell_distance_m: 0.0,
            station_distance_m: Some(0.0),
            station_elevation_mismatch_m: Some(0.0),
            filled: false,
            gap_before: false,
            pass: 0,
            hrrr_cell_id: 1,
            snodas_cell_id: 1,
            station_key: Some(7),
            station_selection: StationSelectionOutcome::Selected,
        },
        TrackInterval {
            start_epoch_s: 60,
            end_epoch_s: 120,
            start_distance_m: 10.0,
            end_distance_m: 20.0,
            hrrr_cell_distance_m: 0.0,
            hrrr_elevation_mismatch_m: 0.0,
            snodas_cell_distance_m: 0.0,
            station_distance_m: None,
            station_elevation_mismatch_m: None,
            filled: false,
            gap_before: false,
            pass: 1,
            hrrr_cell_id: 2,
            snodas_cell_id: 2,
            station_key: None,
            station_selection: StationSelectionOutcome::NotAttempted,
        },
    ];
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &track,
        &fields,
    )
    .unwrap();
    let snapshot = private.owner_projection();
    assert_eq!(snapshot.layers.temperature_c.len(), 2);
    assert_eq!(
        snapshot.layers.temperature_c[0]
            .value
            .as_ref()
            .unwrap()
            .minimum
            .get(),
        0.0
    );
    assert_eq!(
        snapshot.layers.temperature_c[1]
            .value
            .as_ref()
            .unwrap()
            .minimum
            .get(),
        8.0
    );
    assert!(snapshot.layers.wind_chill_c[0].value.is_some());
    assert!(
        snapshot.layers.temperature_c[0]
            .reasons
            .contains(&ReasonCode::SourcesDisagree)
    );
    assert!(
        snapshot.layers.temperature_c[0]
            .reasons
            .contains(&ReasonCode::InvalidQualityControl)
    );
    assert_eq!(
        snapshot.layers.precipitation[0].value.kind,
        PrecipitationKind::Mixed
    );
    assert!(snapshot.layers.precipitation[0].value.amount_mm.is_none());
    assert_eq!(
        private.precipitation_sources[0]
            .hrrr
            .as_ref()
            .unwrap()
            .amount_mm
            .unwrap()
            .get(),
        0.2
    );
    assert_eq!(
        private.precipitation_sources[0]
            .awdb
            .as_ref()
            .unwrap()
            .amount_mm
            .unwrap()
            .get(),
        0.3
    );
    assert_eq!(
        private.precipitation_sources[0].hrrr.as_ref().unwrap().kind,
        PrecipitationKind::Snow
    );
    assert_eq!(
        private.precipitation_sources[0].awdb.as_ref().unwrap().kind,
        PrecipitationKind::Rain
    );
    assert!(
        snapshot.layers.precipitation[0]
            .reasons
            .contains(&ReasonCode::CumulativeReset)
    );
    assert!(
        snapshot.layers.precipitation[0]
            .reasons
            .contains(&ReasonCode::InvalidQualityControl)
    );
    assert!(
        snapshot.layers.snow_ground[0]
            .reasons
            .contains(&ReasonCode::SourcesDisagree)
    );
    assert!(
        snapshot.layers.snow_ground[0]
            .reasons
            .contains(&ReasonCode::InvalidQualityControl)
    );
    assert!(private.provenance.layer_sources.iter().any(|source| {
        source.source == WeatherSource::Awdb
            && source.station_id.as_deref() == Some("SYNTHETIC_STATION")
    }));
    let station_precipitation = private
        .provenance
        .layer_sources
        .iter()
        .find(|source| {
            source.source == WeatherSource::Awdb
                && source.layer
                    == climb_weather::contracts::weather::WeatherLayerKind::Precipitation
        })
        .unwrap();
    assert_eq!(
        station_precipitation.alignment,
        climb_weather::contracts::weather::AlignmentMethod::CumulativeDifference
    );
    assert_eq!(
        station_precipitation.evidence,
        vec![
            climb_weather::contracts::weather::EvidenceStatus::Observed,
            climb_weather::contracts::weather::EvidenceStatus::Inferred,
        ]
    );
    assert_eq!(station_precipitation.source_age_s, Some(30));
    assert!(
        snapshot.layers.precipitation[0]
            .reasons
            .contains(&ReasonCode::InferredSource)
    );
    let awdb_description = snapshot
        .sources
        .iter()
        .find(|source| source.source == WeatherSource::Awdb)
        .unwrap();
    assert!(
        awdb_description
            .evidence
            .contains(&climb_weather::contracts::weather::EvidenceStatus::Inferred)
    );
    assert!(awdb_description.source_age_s.is_some());
    let owner_encoded = serde_json::to_string(&private.owner_projection()).unwrap();
    let public_encoded = serde_json::to_string(&private.public_projection()).unwrap();
    for private_value in [
        "SYNTHETIC_STATION",
        "SYNTHETIC_HRRR_OBJECT",
        "grid_cell",
        "snow_depth",
    ] {
        assert!(!owner_encoded.contains(private_value));
        assert!(!public_encoded.contains(private_value));
    }
    let encoded = serde_json::to_string(&private).unwrap();
    let decoded: climb_weather::contracts::weather::PrivateWeatherSnapshot =
        serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded.public_projection(), private.public_projection());
}

#[test]
fn stale_snow_is_a_hard_unknown_barrier_with_typed_reason() {
    let start = 129_400;
    let end = 130_000;
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, start, end))]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![
                    TimedValue {
                        epoch_s: 0,
                        value: 20.0,
                    },
                    TimedValue {
                        epoch_s: 129_800,
                        value: 20.0,
                    },
                ],
            },
        )]),
        stations: BTreeMap::new(),
        provenance: provenance(),
    };
    let track = [
        (129_400, 129_600, 0),
        (129_600, 129_800, 0),
        (129_800, 130_000, 1),
    ]
    .map(|(start_epoch_s, end_epoch_s, pass)| TrackInterval {
        start_epoch_s,
        end_epoch_s,
        start_distance_m: start_epoch_s as f64,
        end_distance_m: end_epoch_s as f64,
        hrrr_cell_distance_m: 0.0,
        hrrr_elevation_mismatch_m: 0.0,
        snodas_cell_distance_m: 0.0,
        station_distance_m: None,
        station_elevation_mismatch_m: None,
        filled: false,
        gap_before: false,
        pass,
        hrrr_cell_id: 1,
        snodas_cell_id: 1,
        station_key: None,
        station_selection: StationSelectionOutcome::NotAttempted,
    });
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &track,
        &fields,
    )
    .unwrap();
    let snapshot = private.owner_projection();
    assert_eq!(snapshot.layers.snow_ground.len(), 3);
    assert_eq!(snapshot.layers.snow_ground[1].value, SnowGround::Unknown);
    assert!(
        snapshot.layers.snow_ground[1]
            .reasons
            .contains(&ReasonCode::StaleSource)
    );
    let stale = private
        .provenance
        .layer_sources
        .iter()
        .find(|source| {
            source.source == WeatherSource::Snodas
                && source.start_epoch_s.0 == 129_600
                && source.layer == climb_weather::contracts::weather::WeatherLayerKind::SnowGround
        })
        .unwrap();
    assert!(stale.missing);
    assert_eq!(
        stale.outcomes,
        vec![climb_weather::contracts::weather::SourceOutcome::Stale]
    );
}

#[test]
fn snow_smoothing_updates_category_confidence_reason_and_suggestion_atomically() {
    let build = |depths: [f64; 3]| {
        let mut cells = BTreeMap::new();
        let mut snodas_cells = BTreeMap::new();
        let mut track = Vec::new();
        for (index, depth) in depths.into_iter().enumerate() {
            let id = index as u64 + 1;
            let mut weather = cell(0.0, 0, 180);
            weather.hrrr_snow_depth.samples = vec![
                TimedValue {
                    epoch_s: 0,
                    value: depth,
                },
                TimedValue {
                    epoch_s: 180,
                    value: depth,
                },
            ];
            cells.insert(id, weather);
            snodas_cells.insert(
                id,
                DepthField {
                    unit: DepthUnit::Millimetres,
                    samples: vec![TimedValue {
                        epoch_s: 0,
                        value: depth,
                    }],
                },
            );
            track.push(TrackInterval {
                start_epoch_s: index as i64 * 60,
                end_epoch_s: index as i64 * 60 + 60,
                start_distance_m: index as f64 * 100.0,
                end_distance_m: index as f64 * 100.0 + 100.0,
                hrrr_cell_distance_m: 100.0,
                hrrr_elevation_mismatch_m: 0.0,
                snodas_cell_distance_m: 100.0,
                station_distance_m: None,
                station_elevation_mismatch_m: None,
                filled: false,
                gap_before: false,
                pass: 0,
                hrrr_cell_id: id,
                snodas_cell_id: id,
                station_key: None,
                station_selection: StationSelectionOutcome::NotAttempted,
            });
        }
        build_from_decoded(
            UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
            &track,
            &DecodedWeatherFields {
                cells,
                snodas_cells,
                stations: BTreeMap::new(),
                provenance: provenance(),
            },
        )
        .unwrap()
    };

    let likely = build([20.0, 0.0, 20.0]);
    let middle = likely
        .owner
        .layers
        .snow_ground
        .iter()
        .find(|segment| segment.start_epoch_s.0 == 60)
        .unwrap();
    assert_eq!(middle.value, SnowGround::Likely);
    assert_eq!(middle.confidence, Confidence::Low);
    assert!(middle.reasons.contains(&ReasonCode::SpatialSmoothing));
    assert_eq!(likely.snow_depth[1].snodas_depth_mm.unwrap().get(), 0.0);
    assert_eq!(likely.snow_depth[1].hrrr_depth_mm.unwrap().get(), 0.0);
    assert!(
        likely
            .owner
            .suggestions
            .iter()
            .all(|suggestion| suggestion.end_epoch_s.0 <= 60 || suggestion.start_epoch_s.0 >= 120)
    );

    let unlikely = build([0.0, 20.0, 0.0]);
    let middle = unlikely
        .owner
        .layers
        .snow_ground
        .iter()
        .find(|segment| segment.start_epoch_s.0 == 60)
        .unwrap();
    assert_eq!(middle.value, SnowGround::Unlikely);
    assert_eq!(middle.confidence, Confidence::Low);
    assert!(middle.reasons.contains(&ReasonCode::SpatialSmoothing));
    assert_eq!(unlikely.snow_depth[1].snodas_depth_mm.unwrap().get(), 20.0);
    assert!(unlikely.owner.suggestions.is_empty());
}

#[test]
fn display_smoothing_preserves_continuous_numeric_ranges() {
    let mut samples = vec![
        sample(0, SnowGround::Likely, Confidence::Medium),
        sample(60, SnowGround::Likely, Confidence::Medium),
        sample(120, SnowGround::Likely, Confidence::Medium),
    ];
    samples[0].temperature_c.value = Some(DecimalOne::new(4.1).unwrap());
    samples[1].temperature_c.value = Some(DecimalOne::new(5.2).unwrap());
    samples[2].temperature_c.value = Some(DecimalOne::new(4.8).unwrap());
    let snapshot =
        build_snapshot(UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(), &samples).unwrap();
    assert_eq!(snapshot.layers.temperature_c.len(), 1);
    let range = snapshot.layers.temperature_c[0].value.as_ref().unwrap();
    assert_eq!(range.minimum.get(), 4.1);
    assert_eq!(range.maximum.get(), 5.2);
}

#[test]
fn snapshot_is_versioned_utc_and_contains_no_confirmed_label_or_depth_path() {
    let snapshot = build_snapshot(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &[sample(0, SnowGround::Likely, Confidence::Medium)],
    )
    .unwrap();
    let encoded = serde_json::to_string(&snapshot).unwrap();
    assert!(encoded.contains("\"version\":1"));
    assert!(encoded.contains("surface_snow"));
    for forbidden in [
        "snow_depth_mm",
        "labels_json",
        "travel_mode",
        "snowshoe",
        "footwear",
        "base_terrain",
        "effort",
        "conditioning",
        "report_state",
        "confirmed_labels",
    ] {
        assert!(
            !encoded.contains(forbidden),
            "unexpected weather field: {forbidden}"
        );
    }
}

#[test]
fn gap_pass_and_filled_provenance_remain_explicit_per_layer() {
    let mut samples = vec![
        sample(0, SnowGround::Likely, Confidence::Medium),
        sample(60, SnowGround::Likely, Confidence::Medium),
        sample(120, SnowGround::Likely, Confidence::Medium),
    ];
    samples[1].gap_before = true;
    samples[1].snow_ground.confidence = Confidence::Low;
    samples[1].snow_ground.provenance.filled = true;
    samples[1]
        .snow_ground
        .reasons
        .push(ReasonCode::FilledInterval);
    samples[2].pass = 1;
    let snapshot =
        build_snapshot(UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(), &samples).unwrap();
    assert_eq!(snapshot.layers.snow_ground.len(), 3);
    assert_eq!(snapshot.layers.snow_ground[1].confidence, Confidence::Low);
    assert!(snapshot.layers.snow_ground[1].provenance.filled);
}

fn station_fields(temperature_c: f64, amount_mm: f64) -> StationWeatherFields {
    StationWeatherFields {
        station_id: "SYNTHETIC_STATION".to_owned(),
        temperature_c: vec![
            TimedValue {
                epoch_s: 0,
                value: temperature_c,
            },
            TimedValue {
                epoch_s: 3_600,
                value: temperature_c,
            },
        ],
        precipitation: vec![IntervalValue {
            start_epoch_s: 0,
            end_epoch_s: 60,
            value: climb_weather::engine::StationPrecipitation {
                amount_mm,
                reset: false,
            },
        }],
        snow_depth_mm: Vec::new(),
        unavailable: Vec::new(),
    }
}

fn track_interval(with_station: bool) -> TrackInterval {
    TrackInterval {
        start_epoch_s: 0,
        end_epoch_s: 60,
        start_distance_m: 0.0,
        end_distance_m: 10.0,
        hrrr_cell_distance_m: 100.0,
        hrrr_elevation_mismatch_m: 0.0,
        snodas_cell_distance_m: 100.0,
        station_distance_m: with_station.then_some(100.0),
        station_elevation_mismatch_m: with_station.then_some(0.0),
        filled: false,
        gap_before: false,
        pass: 0,
        hrrr_cell_id: 1,
        snodas_cell_id: 1,
        station_key: with_station.then_some(7),
        station_selection: if with_station {
            StationSelectionOutcome::Selected
        } else {
            StationSelectionOutcome::NotAttempted
        },
    }
}

#[test]
fn threshold_disagreement_omits_combined_amount_and_retains_source_outcomes() {
    let mut model = cell(0.0, 0, 3_600);
    model.precipitation[0].value = ModelPrecipitation {
        amount_mm: 0.0,
        flags: Some(ModelPhaseFlags {
            rain: true,
            ..Default::default()
        }),
    };
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, model)]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::from([(7, station_fields(5.0, 0.3))]),
        provenance: provenance(),
    };
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &[track_interval(true)],
        &fields,
    )
    .unwrap();
    let combined = &private.owner.layers.precipitation[0].value;
    assert_eq!(combined.kind, PrecipitationKind::Mixed);
    assert!(combined.amount_mm.is_none());
    let sources = &private.precipitation_sources[0];
    assert_eq!(sources.hrrr.as_ref().unwrap().kind, PrecipitationKind::None);
    assert_eq!(sources.hrrr.as_ref().unwrap().amount_mm.unwrap().get(), 0.0);
    assert_eq!(sources.awdb.as_ref().unwrap().kind, PrecipitationKind::Rain);
    assert_eq!(sources.awdb.as_ref().unwrap().amount_mm.unwrap().get(), 0.3);
}

#[test]
fn ordinary_station_only_estimates_remain_low_confidence() {
    let fields = DecodedWeatherFields {
        cells: BTreeMap::new(),
        snodas_cells: BTreeMap::new(),
        stations: BTreeMap::from([(7, station_fields(5.0, 0.3))]),
        provenance: provenance(),
    };
    let snapshot = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &[track_interval(true)],
        &fields,
    )
    .unwrap()
    .owner_projection();
    assert_eq!(snapshot.layers.temperature_c[0].confidence, Confidence::Low);
    assert_eq!(snapshot.layers.precipitation[0].confidence, Confidence::Low);
    assert_eq!(
        snapshot.layers.precipitation[0].value.kind,
        PrecipitationKind::Rain
    );
}

#[test]
fn station_lapse_changes_phase_and_spatial_context_lowers_confidence() {
    let station = StationWeatherFields {
        station_id: "SYNTHETIC_STATION".to_owned(),
        temperature_c: vec![
            TimedValue {
                epoch_s: 0,
                value: 1.0,
            },
            TimedValue {
                epoch_s: 3_600,
                value: 1.0,
            },
        ],
        precipitation: vec![
            IntervalValue {
                start_epoch_s: 0,
                end_epoch_s: 60,
                value: climb_weather::engine::StationPrecipitation {
                    amount_mm: 0.3,
                    reset: false,
                },
            },
            IntervalValue {
                start_epoch_s: 60,
                end_epoch_s: 120,
                value: climb_weather::engine::StationPrecipitation {
                    amount_mm: 0.3,
                    reset: false,
                },
            },
        ],
        snow_depth_mm: Vec::new(),
        unavailable: Vec::new(),
    };
    let mut model = cell(0.0, 0, 3_600);
    model.precipitation = vec![
        IntervalValue {
            start_epoch_s: 0,
            end_epoch_s: 60,
            value: ModelPrecipitation {
                amount_mm: f64::NAN,
                flags: None,
            },
        },
        IntervalValue {
            start_epoch_s: 60,
            end_epoch_s: 120,
            value: ModelPrecipitation {
                amount_mm: f64::NAN,
                flags: None,
            },
        },
    ];
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, model)]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::from([(7, station)]),
        provenance: provenance(),
    };
    let track = [
        TrackInterval {
            start_epoch_s: 0,
            end_epoch_s: 60,
            start_distance_m: 0.0,
            end_distance_m: 10.0,
            hrrr_cell_distance_m: 100.0,
            hrrr_elevation_mismatch_m: 0.0,
            snodas_cell_distance_m: 100.0,
            station_distance_m: Some(20_000.0),
            station_elevation_mismatch_m: Some(200.0),
            filled: false,
            gap_before: false,
            pass: 0,
            hrrr_cell_id: 1,
            snodas_cell_id: 1,
            station_key: Some(7),
            station_selection: StationSelectionOutcome::Selected,
        },
        TrackInterval {
            start_epoch_s: 60,
            end_epoch_s: 120,
            start_distance_m: 10.0,
            end_distance_m: 20.0,
            hrrr_cell_distance_m: 100.0,
            hrrr_elevation_mismatch_m: 0.0,
            snodas_cell_distance_m: 100.0,
            station_distance_m: Some(20_000.0),
            station_elevation_mismatch_m: Some(-200.0),
            filled: false,
            gap_before: false,
            pass: 0,
            hrrr_cell_id: 1,
            snodas_cell_id: 1,
            station_key: Some(7),
            station_selection: StationSelectionOutcome::Selected,
        },
    ];
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &track,
        &fields,
    )
    .unwrap();
    let precipitation = &private.owner.layers.precipitation;
    assert_eq!(precipitation[0].value.kind, PrecipitationKind::Snow);
    assert_eq!(precipitation[1].value.kind, PrecipitationKind::Rain);
    assert!(precipitation.iter().all(|segment| {
        segment.confidence == Confidence::Low
            && segment.reasons.contains(&ReasonCode::DistantSource)
            && segment.reasons.contains(&ReasonCode::ImplausibleValue)
    }));
    let station_sources = private
        .provenance
        .layer_sources
        .iter()
        .filter(|source| {
            source.source == WeatherSource::Awdb
                && source.layer
                    == climb_weather::contracts::weather::WeatherLayerKind::Precipitation
        })
        .collect::<Vec<_>>();
    assert_eq!(station_sources.len(), 2);
    assert!(station_sources.iter().all(|source| {
        source.distance_m.unwrap().get() == 20_000.0
            && source.lapse_adjustment_c.is_some()
            && source.elevation_mismatch_m.is_some()
            && source.source_sha256.as_str()
                == "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            && source.normalized_sha256.is_some()
    }));
    assert_eq!(private.owner.sources.len(), 3);
    assert!(
        private
            .owner
            .sources
            .iter()
            .all(|source| { !source.interpolation.is_empty() && !source.limitations.is_empty() })
    );
    let public_json = serde_json::to_string(&private.public_projection()).unwrap();
    assert!(public_json.contains("native_valid_from"));
    assert!(public_json.contains("limitations"));
    for private_field in [
        "source_sha256",
        "normalized_sha256",
        "cache_object",
        "source_url",
        "station_id",
        "grid_cell",
        "distance_m",
        "elevation_mismatch_m",
    ] {
        assert!(!public_json.contains(private_field));
    }
}

#[test]
fn rejected_precipitation_windows_split_every_failure_interval() {
    use climb_weather::contracts::weather::SourceOutcome;

    let station = StationWeatherFields {
        station_id: "SYNTHETIC_STATION".to_owned(),
        temperature_c: (0..=5)
            .map(|hour| TimedValue {
                epoch_s: hour * 3_600,
                value: 1.0,
            })
            .collect(),
        precipitation: vec![IntervalValue {
            start_epoch_s: 10_800,
            end_epoch_s: 14_400,
            value: climb_weather::engine::StationPrecipitation {
                amount_mm: 0.3,
                reset: true,
            },
        }],
        snow_depth_mm: Vec::new(),
        unavailable: vec![
            StationUnavailable {
                element: AwdbElement::Prec,
                start_epoch_s: 0,
                end_epoch_s: 3_600,
                reason: ReasonCode::InvalidQualityControl,
                outcome: SourceOutcome::InvalidQualityControl,
            },
            StationUnavailable {
                element: AwdbElement::Prec,
                start_epoch_s: 3_600,
                end_epoch_s: 7_200,
                reason: ReasonCode::MissingSource,
                outcome: SourceOutcome::Missing,
            },
            StationUnavailable {
                element: AwdbElement::Prec,
                start_epoch_s: 7_200,
                end_epoch_s: 10_800,
                reason: ReasonCode::MissingSource,
                outcome: SourceOutcome::Duplicate,
            },
            StationUnavailable {
                element: AwdbElement::Prec,
                start_epoch_s: 14_400,
                end_epoch_s: 18_000,
                reason: ReasonCode::MissingSource,
                outcome: SourceOutcome::InvalidUnit,
            },
        ],
    };
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, 0, 18_000))]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::from([(7, station)]),
        provenance: provenance(),
    };
    let track = [TrackInterval {
        start_epoch_s: 0,
        end_epoch_s: 18_000,
        start_distance_m: 0.0,
        end_distance_m: 1_000.0,
        hrrr_cell_distance_m: 100.0,
        hrrr_elevation_mismatch_m: 0.0,
        snodas_cell_distance_m: 100.0,
        station_distance_m: Some(100.0),
        station_elevation_mismatch_m: Some(0.0),
        filled: false,
        gap_before: false,
        pass: 0,
        hrrr_cell_id: 1,
        snodas_cell_id: 1,
        station_key: Some(7),
        station_selection: StationSelectionOutcome::Selected,
    }];
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &track,
        &fields,
    )
    .unwrap();
    assert_eq!(private.precipitation_sources.len(), 5);
    let station_outcomes = private
        .provenance
        .layer_sources
        .iter()
        .filter(|source| {
            source.source == WeatherSource::Awdb
                && source.layer
                    == climb_weather::contracts::weather::WeatherLayerKind::Precipitation
        })
        .map(|source| {
            (
                source.start_epoch_s.0,
                source.end_epoch_s.0,
                source.outcomes.clone(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        station_outcomes,
        vec![
            (0, 3_600, vec![SourceOutcome::InvalidQualityControl]),
            (3_600, 7_200, vec![SourceOutcome::Missing]),
            (7_200, 10_800, vec![SourceOutcome::Duplicate]),
            (10_800, 14_400, vec![SourceOutcome::Used]),
            (14_400, 18_000, vec![SourceOutcome::InvalidUnit]),
        ]
    );
}

#[test]
fn rejected_station_hour_does_not_contaminate_adjacent_valid_hours() {
    let station = StationWeatherFields::from_awdb(
        "SYNTHETIC_STATION",
        &AwdbChunk {
            records: vec![
                awdb_observation(AwdbElement::Tobs, 0, 0.0),
                AwdbRecord::Unavailable {
                    station_id: "SYNTHETIC_STATION".to_owned(),
                    element: AwdbElement::Tobs,
                    local_time: "SYNTHETIC_TIME".to_owned(),
                    utc_epoch_second: Some(3_600),
                    reason: AwdbUnavailableReason::InvalidQualityControl,
                    provider_qc: vec!["SYNTHETIC_REJECTED".to_owned()],
                },
                awdb_observation(AwdbElement::Tobs, 7_200, 0.0),
            ],
        },
        &[],
        0,
        10_800,
    )
    .unwrap();
    assert_eq!(
        station.unavailable,
        vec![StationUnavailable {
            element: AwdbElement::Tobs,
            start_epoch_s: 3_600,
            end_epoch_s: 7_200,
            reason: ReasonCode::InvalidQualityControl,
            outcome: climb_weather::contracts::weather::SourceOutcome::InvalidQualityControl,
        }]
    );
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, 0, 7_200))]),
        snodas_cells: BTreeMap::from([(
            2,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::from([(7, station)]),
        provenance: provenance(),
    };
    let track = [(0, 60), (3_600, 3_660), (7_199, 7_201)].map(|(start_epoch_s, end_epoch_s)| {
        TrackInterval {
            start_epoch_s,
            end_epoch_s,
            start_distance_m: start_epoch_s as f64,
            end_distance_m: end_epoch_s as f64,
            hrrr_cell_distance_m: 100.0,
            hrrr_elevation_mismatch_m: 0.0,
            snodas_cell_distance_m: 100.0,
            station_distance_m: Some(100.0),
            station_elevation_mismatch_m: Some(0.0),
            filled: false,
            gap_before: false,
            pass: 0,
            hrrr_cell_id: 1,
            snodas_cell_id: 2,
            station_key: Some(7),
            station_selection: StationSelectionOutcome::Selected,
        }
    });
    let snapshot = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &track,
        &fields,
    )
    .unwrap()
    .owner_projection();
    assert_eq!(snapshot.layers.temperature_c.len(), 4);
    assert!(
        !snapshot.layers.temperature_c[0]
            .reasons
            .contains(&ReasonCode::InvalidQualityControl)
    );
    assert!(
        snapshot.layers.temperature_c[1]
            .reasons
            .contains(&ReasonCode::InvalidQualityControl)
    );
    assert!(
        snapshot.layers.temperature_c[2]
            .reasons
            .contains(&ReasonCode::InvalidQualityControl)
    );
    assert!(
        !snapshot.layers.temperature_c[3]
            .reasons
            .contains(&ReasonCode::InvalidQualityControl)
    );
}

#[test]
fn hrrr_and_snodas_keep_independent_spatial_context() {
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, 0, 3_600))]),
        snodas_cells: BTreeMap::from([(
            2,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::new(),
        provenance: provenance(),
    };
    let track = [TrackInterval {
        start_epoch_s: 0,
        end_epoch_s: 60,
        start_distance_m: 0.0,
        end_distance_m: 10.0,
        hrrr_cell_distance_m: 100.0,
        hrrr_elevation_mismatch_m: 0.0,
        snodas_cell_distance_m: 20_000.0,
        station_distance_m: None,
        station_elevation_mismatch_m: None,
        filled: false,
        gap_before: false,
        pass: 0,
        hrrr_cell_id: 1,
        snodas_cell_id: 2,
        station_key: None,
        station_selection: StationSelectionOutcome::NotAttempted,
    }];
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &track,
        &fields,
    )
    .unwrap();
    assert!(
        !private.owner.layers.temperature_c[0]
            .reasons
            .contains(&ReasonCode::DistantSource)
    );
    assert!(
        private.owner.layers.snow_ground[0]
            .reasons
            .contains(&ReasonCode::DistantSource)
    );
    let hrrr = private
        .provenance
        .layer_sources
        .iter()
        .find(|source| {
            source.source == WeatherSource::Hrrr
                && source.layer == climb_weather::contracts::weather::WeatherLayerKind::SnowGround
        })
        .unwrap();
    let snodas = private
        .provenance
        .layer_sources
        .iter()
        .find(|source| source.source == WeatherSource::Snodas)
        .unwrap();
    assert_eq!(hrrr.grid_cell.as_deref(), Some("CELL_1"));
    assert_eq!(hrrr.distance_m.unwrap().get(), 100.0);
    assert_eq!(hrrr.elevation_mismatch_m.unwrap().get(), 0.0);
    assert_eq!(snodas.grid_cell.as_deref(), Some("CELL_2"));
    assert_eq!(snodas.distance_m.unwrap().get(), 20_000.0);
    assert!(snodas.elevation_mismatch_m.is_none());
    assert!(snodas.lapse_adjustment_c.is_none());
}

#[test]
fn source_summary_uses_each_sources_own_usable_values() {
    let generated_at = UtcInstant::parse("2000-01-01T00:00:00Z").unwrap();
    let mut unavailable = sample(0, SnowGround::Unknown, Confidence::Unknown);
    unavailable.temperature_c = state(None, Confidence::Unknown, vec![]);
    unavailable.wind_kmh = state(None, Confidence::Unknown, vec![]);
    unavailable.wind_chill_c = state(None, Confidence::Unknown, vec![]);
    unavailable.precipitation = state(
        PrecipitationValue {
            amount_mm: None,
            kind: PrecipitationKind::Unknown,
        },
        Confidence::Unknown,
        vec![],
    );
    unavailable.snow_ground = state(SnowGround::Unknown, Confidence::Unknown, vec![]);
    let snapshot = build_snapshot(generated_at.clone(), &[unavailable.clone()]).unwrap();
    assert!(!snapshot.source_summary[&WeatherSource::Hrrr].available);
    assert!(!snapshot.source_summary[&WeatherSource::Snodas].available);

    let mut awdb_temperature_only = unavailable.clone();
    awdb_temperature_only.temperature_c = state(
        Some(DecimalOne::new(2.0).unwrap()),
        Confidence::High,
        vec![WeatherSource::Awdb],
    );
    let snapshot = build_snapshot(generated_at.clone(), &[awdb_temperature_only]).unwrap();
    assert!(!snapshot.source_summary[&WeatherSource::Hrrr].available);
    assert!(snapshot.source_summary[&WeatherSource::Awdb].available);

    let mut precipitation_only = unavailable.clone();
    precipitation_only.precipitation = state(
        PrecipitationValue {
            amount_mm: Some(DecimalOne::new(0.2).unwrap()),
            kind: PrecipitationKind::Rain,
        },
        Confidence::Low,
        vec![WeatherSource::Hrrr],
    );
    let snapshot = build_snapshot(generated_at.clone(), &[precipitation_only]).unwrap();
    assert!(snapshot.source_summary[&WeatherSource::Hrrr].available);

    let mut hrrr_snow_only = unavailable.clone();
    hrrr_snow_only.snow_ground = state(
        SnowGround::Unknown,
        Confidence::Unknown,
        vec![WeatherSource::Hrrr],
    );
    let snapshot = build_snapshot(generated_at.clone(), &[hrrr_snow_only]).unwrap();
    assert!(snapshot.source_summary[&WeatherSource::Hrrr].available);
    assert!(!snapshot.source_summary[&WeatherSource::Snodas].available);

    let mut snodas_only = unavailable;
    snodas_only.snow_ground = state(
        SnowGround::Unknown,
        Confidence::Unknown,
        vec![WeatherSource::Snodas],
    );
    let snapshot = build_snapshot(generated_at, &[snodas_only]).unwrap();
    assert!(!snapshot.source_summary[&WeatherSource::Hrrr].available);
    assert!(snapshot.source_summary[&WeatherSource::Snodas].available);
}

#[test]
fn unmatched_station_selection_records_private_awdb_outcomes_only() {
    use climb_weather::contracts::weather::{SourceOutcome, WeatherLayerKind};

    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, 0, 3_600))]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::new(),
        provenance: provenance(),
    };
    let mut interval = track_interval(false);
    interval.station_selection = StationSelectionOutcome::NoStationInBounds;
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &[interval],
        &fields,
    )
    .unwrap();
    let awdb = private
        .provenance
        .layer_sources
        .iter()
        .filter(|source| source.source == WeatherSource::Awdb)
        .collect::<Vec<_>>();
    assert_eq!(awdb.len(), 4);
    assert!(awdb.iter().all(|source| {
        source.outcomes == vec![SourceOutcome::OutsideCoverage]
            && source.station_id.is_none()
            && source.distance_m.is_none()
    }));
    assert!(
        awdb.iter()
            .any(|source| source.layer == WeatherLayerKind::WindChill)
    );
    for sources in [
        &private.owner.layers.temperature_c[0].provenance.sources,
        &private.owner.layers.wind_chill_c[0].provenance.sources,
        &private.owner.layers.precipitation[0].provenance.sources,
        &private.owner.layers.snow_ground[0].provenance.sources,
    ] {
        assert!(!sources.contains(&WeatherSource::Awdb));
    }
}

#[test]
fn station_selection_states_round_trip_with_consistent_provenance() {
    use climb_weather::{
        contracts::weather::{PrivateWeatherSnapshot, SourceOutcome, WeatherLayerKind},
        engine::EngineError,
    };

    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, 0, 3_600))]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::from([(7, station_fields(0.0, 0.2))]),
        provenance: provenance(),
    };
    let generated_at = UtcInstant::parse("2000-01-01T00:00:00Z").unwrap();

    let selected =
        build_from_decoded(generated_at.clone(), &[track_interval(true)], &fields).unwrap();
    let encoded = serde_json::to_vec(&selected).unwrap();
    let round_trip: PrivateWeatherSnapshot = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(round_trip, selected);
    assert!(
        selected
            .owner
            .sources
            .iter()
            .any(|source| source.source == WeatherSource::Awdb)
    );
    assert!(selected.owner.source_summary[&WeatherSource::Awdb].available);
    assert!(selected.provenance.layer_sources.iter().any(|source| {
        source.source == WeatherSource::Awdb && source.outcomes.contains(&SourceOutcome::Used)
    }));

    let mut unmatched_interval = track_interval(false);
    unmatched_interval.station_selection = StationSelectionOutcome::NoStationInBounds;
    let unmatched =
        build_from_decoded(generated_at.clone(), &[unmatched_interval], &fields).unwrap();
    let encoded = serde_json::to_vec(&unmatched).unwrap();
    let unmatched_round_trip: PrivateWeatherSnapshot = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(unmatched_round_trip, unmatched);
    assert!(
        unmatched
            .owner
            .sources
            .iter()
            .any(|source| source.source == WeatherSource::Awdb)
    );
    assert!(!unmatched.owner.source_summary[&WeatherSource::Awdb].available);
    assert!(unmatched.provenance.layer_sources.iter().any(|source| {
        source.source == WeatherSource::Awdb
            && source.layer == WeatherLayerKind::Temperature
            && source.outcomes == vec![SourceOutcome::OutsideCoverage]
    }));

    let not_attempted =
        build_from_decoded(generated_at.clone(), &[track_interval(false)], &fields).unwrap();
    let encoded = serde_json::to_vec(&not_attempted).unwrap();
    let not_attempted_round_trip: PrivateWeatherSnapshot =
        serde_json::from_slice(&encoded).unwrap();
    assert_eq!(not_attempted_round_trip, not_attempted);
    assert!(
        not_attempted
            .owner
            .sources
            .iter()
            .all(|source| source.source != WeatherSource::Awdb)
    );
    assert!(
        not_attempted
            .owner
            .source_summary
            .get(&WeatherSource::Awdb)
            .is_none_or(|summary| !summary.available)
    );
    assert!(
        not_attempted
            .provenance
            .layer_sources
            .iter()
            .all(|source| source.source != WeatherSource::Awdb)
    );

    let mut missing_metadata = fields.clone();
    missing_metadata.provenance.awdb = None;
    assert_eq!(
        build_from_decoded(
            generated_at.clone(),
            &[track_interval(true)],
            &missing_metadata,
        ),
        Err(EngineError::InvalidStationSelection)
    );
    assert_eq!(
        build_from_decoded(
            generated_at.clone(),
            &[unmatched_interval],
            &missing_metadata
        ),
        Err(EngineError::InvalidStationSelection)
    );

    let mut unresolved = track_interval(true);
    unresolved.station_key = Some(8);
    assert_eq!(
        build_from_decoded(generated_at, &[unresolved], &fields),
        Err(EngineError::InvalidStationSelection)
    );
}

#[test]
fn hrrr_composite_outcomes_require_normalized_temperature_and_complete_wind() {
    use climb_weather::contracts::weather::{SourceOutcome, WeatherLayerKind};

    let make_fields = |model: GridCellWeather| DecodedWeatherFields {
        cells: BTreeMap::from([(1, model)]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::new(),
        provenance: provenance(),
    };
    let mut kelvin = cell(0.0, 0, 3_600);
    kelvin.temperature.unit = TemperatureUnit::Kelvin;
    for sample in &mut kelvin.temperature.samples {
        sample.value = 268.15;
    }
    let valid = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &[track_interval(false)],
        &make_fields(kelvin.clone()),
    )
    .unwrap();
    assert_eq!(
        valid.owner.layers.temperature_c[0]
            .value
            .as_ref()
            .unwrap()
            .minimum
            .get(),
        -5.0
    );
    let valid_outcomes = valid
        .provenance
        .layer_sources
        .iter()
        .find(|source| {
            source.source == WeatherSource::Hrrr && source.layer == WeatherLayerKind::WindChill
        })
        .unwrap();
    assert_eq!(valid_outcomes.outcomes, vec![SourceOutcome::Used]);

    for mutation in 0..3 {
        let mut partial = kelvin.clone();
        match mutation {
            0 => partial.temperature.samples.clear(),
            1 => partial.wind_u_mps.clear(),
            _ => {
                partial.wind_u_mps.clear();
                partial.wind_v_mps.clear();
            }
        }
        let snapshot = build_from_decoded(
            UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
            &[track_interval(false)],
            &make_fields(partial),
        )
        .unwrap();
        let wind_chill = &snapshot.owner.layers.wind_chill_c[0];
        assert!(wind_chill.value.is_none());
        assert!(!wind_chill.provenance.sources.contains(&WeatherSource::Hrrr));
        let outcome = snapshot
            .provenance
            .layer_sources
            .iter()
            .find(|source| {
                source.source == WeatherSource::Hrrr && source.layer == WeatherLayerKind::WindChill
            })
            .unwrap();
        assert!(!outcome.outcomes.contains(&SourceOutcome::Used));
    }
}

#[test]
fn public_source_descriptions_cannot_serialize_private_metadata_strings() {
    let sentinel = "SYNTHETIC_PRIVATE_SENTINEL";
    let mut provenance = provenance();
    for metadata in [
        &mut provenance.hrrr,
        &mut provenance.snodas,
        provenance.awdb.as_mut().unwrap(),
    ] {
        metadata.product = sentinel.to_owned();
        metadata.source_version = sentinel.to_owned();
        metadata.limitations = vec![sentinel.to_owned()];
        metadata.cache_object = Some(sentinel.to_owned());
        metadata.source_url = Some(sentinel.to_owned());
    }
    let mut station = station_fields(0.0, 0.2);
    station.station_id = sentinel.to_owned();
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, 0, 3_600))]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::from([(7, station)]),
        provenance,
    };
    let private = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &[track_interval(true)],
        &fields,
    )
    .unwrap();
    assert!(serde_json::to_string(&private).unwrap().contains(sentinel));
    assert!(
        !serde_json::to_string(&private.owner_projection())
            .unwrap()
            .contains(sentinel)
    );
    assert!(
        !serde_json::to_string(&private.public_projection())
            .unwrap()
            .contains(sentinel)
    );
}

#[test]
fn rejected_station_records_do_not_report_awdb_available() {
    let station = StationWeatherFields {
        station_id: "SYNTHETIC_STATION".to_owned(),
        temperature_c: Vec::new(),
        precipitation: Vec::new(),
        snow_depth_mm: Vec::new(),
        unavailable: vec![StationUnavailable {
            element: AwdbElement::Prec,
            start_epoch_s: 0,
            end_epoch_s: 3_600,
            reason: ReasonCode::InvalidQualityControl,
            outcome: climb_weather::contracts::weather::SourceOutcome::InvalidQualityControl,
        }],
    };
    let fields = DecodedWeatherFields {
        cells: BTreeMap::from([(1, cell(0.0, 0, 3_600))]),
        snodas_cells: BTreeMap::from([(
            1,
            DepthField {
                unit: DepthUnit::Millimetres,
                samples: vec![TimedValue {
                    epoch_s: 0,
                    value: 20.0,
                }],
            },
        )]),
        stations: BTreeMap::from([(7, station)]),
        provenance: provenance(),
    };
    let track = [TrackInterval {
        start_epoch_s: 0,
        end_epoch_s: 60,
        start_distance_m: 0.0,
        end_distance_m: 10.0,
        hrrr_cell_distance_m: 100.0,
        hrrr_elevation_mismatch_m: 0.0,
        snodas_cell_distance_m: 100.0,
        station_distance_m: Some(100.0),
        station_elevation_mismatch_m: Some(0.0),
        filled: false,
        gap_before: false,
        pass: 0,
        hrrr_cell_id: 1,
        snodas_cell_id: 1,
        station_key: Some(7),
        station_selection: StationSelectionOutcome::Selected,
    }];
    let snapshot = build_from_decoded(
        UtcInstant::parse("2000-01-01T00:00:00Z").unwrap(),
        &track,
        &fields,
    )
    .unwrap()
    .owner_projection();
    assert!(!snapshot.source_summary[&WeatherSource::Awdb].available);
    assert!(
        snapshot.layers.precipitation[0]
            .reasons
            .contains(&ReasonCode::InvalidQualityControl)
    );
    assert!(
        !snapshot.layers.precipitation[0]
            .provenance
            .sources
            .contains(&WeatherSource::Awdb)
    );
}
