use climb_weather::{
    contracts::weather::{Confidence, PrecipitationKind, ReasonCode, SnowGround},
    lapse::{
        LOW_CONFIDENCE_ELEVATION_MISMATCH_M, MAX_LAPSE_CORRECTION_C, TEMPERATURE_LAPSE_C_PER_KM,
        adjust_temperature,
    },
    precipitation::{
        MIN_PRECIPITATION_MM, ModelPhaseFlags, STATION_RAIN_MIN_TEMPERATURE_C,
        STATION_SNOW_MAX_TEMPERATURE_C, classify_model, classify_station_increment,
        reconcile_valid_categories,
    },
    snow_ground::{SNOW_GROUND_DEPTH_THRESHOLD_MM, infer},
    wind_chill::{WIND_CHILL_MAX_TEMPERATURE_C, WIND_CHILL_MIN_WIND_KMH, WindChill, calculate},
};

#[test]
fn lapse_is_temperature_only_capped_and_flags_mismatch_boundary() {
    let at = adjust_temperature(10.0, LOW_CONFIDENCE_ELEVATION_MISMATCH_M).unwrap();
    assert!(!at.low_confidence);
    assert_eq!(at.correction_c, TEMPERATURE_LAPSE_C_PER_KM / 2.0);
    assert!(
        adjust_temperature(10.0, LOW_CONFIDENCE_ELEVATION_MISMATCH_M + 0.1)
            .unwrap()
            .low_confidence
    );
    assert_eq!(
        adjust_temperature(10.0, 10_000.0).unwrap().correction_c,
        -MAX_LAPSE_CORRECTION_C
    );
    assert_eq!(
        adjust_temperature(10.0, -10_000.0).unwrap().correction_c,
        MAX_LAPSE_CORRECTION_C
    );
}

#[test]
fn wind_chill_applies_only_on_nws_boundary() {
    assert!(matches!(
        calculate(WIND_CHILL_MAX_TEMPERATURE_C, WIND_CHILL_MIN_WIND_KMH).unwrap(),
        WindChill::NotApplicable { .. }
    ));
    assert!(matches!(
        calculate(WIND_CHILL_MAX_TEMPERATURE_C, WIND_CHILL_MIN_WIND_KMH + 0.01).unwrap(),
        WindChill::Applicable(_)
    ));
    assert!(matches!(
        calculate(WIND_CHILL_MAX_TEMPERATURE_C + 0.01, 20.0).unwrap(),
        WindChill::NotApplicable { .. }
    ));
}

#[test]
fn model_precipitation_threshold_and_types_are_exhaustive() {
    let rain = ModelPhaseFlags {
        rain: true,
        ..Default::default()
    };
    let snow = ModelPhaseFlags {
        snow: true,
        ..Default::default()
    };
    assert_eq!(
        classify_model(MIN_PRECIPITATION_MM - 0.001, Some(snow)).kind,
        PrecipitationKind::None
    );
    assert_eq!(
        classify_model(MIN_PRECIPITATION_MM, Some(rain)).kind,
        PrecipitationKind::Rain
    );
    assert_eq!(
        classify_model(1.0, Some(snow)).kind,
        PrecipitationKind::Snow
    );
    assert_eq!(
        classify_model(
            1.0,
            Some(ModelPhaseFlags {
                ice_pellets: true,
                ..Default::default()
            })
        )
        .kind,
        PrecipitationKind::Mixed
    );
    assert_eq!(
        classify_model(
            1.0,
            Some(ModelPhaseFlags {
                freezing_rain: true,
                ..Default::default()
            })
        )
        .kind,
        PrecipitationKind::Mixed
    );
    assert_eq!(
        classify_model(
            1.0,
            Some(ModelPhaseFlags {
                rain: true,
                snow: true,
                ..Default::default()
            })
        )
        .kind,
        PrecipitationKind::Mixed
    );
    assert_eq!(classify_model(1.0, None).kind, PrecipitationKind::Unknown);
    assert_eq!(
        classify_model(1.0, Some(Default::default())).kind,
        PrecipitationKind::Unknown
    );
}

#[test]
fn valid_precipitation_disagreement_never_selects_one_source_category() {
    for (model, observed) in [
        (PrecipitationKind::Rain, PrecipitationKind::Snow),
        (PrecipitationKind::Rain, PrecipitationKind::Mixed),
        (PrecipitationKind::None, PrecipitationKind::Rain),
    ] {
        assert_eq!(
            reconcile_valid_categories(model, observed),
            PrecipitationKind::Mixed
        );
    }
    for agreed in [
        PrecipitationKind::None,
        PrecipitationKind::Rain,
        PrecipitationKind::Snow,
        PrecipitationKind::Mixed,
    ] {
        assert_eq!(reconcile_valid_categories(agreed, agreed), agreed);
    }
    assert_eq!(
        classify_model(
            MIN_PRECIPITATION_MM - 0.001,
            Some(ModelPhaseFlags {
                rain: true,
                ..Default::default()
            })
        )
        .kind,
        PrecipitationKind::None
    );
    assert_eq!(
        classify_model(
            MIN_PRECIPITATION_MM,
            Some(ModelPhaseFlags {
                rain: true,
                ..Default::default()
            })
        )
        .kind,
        PrecipitationKind::Rain
    );
}

#[test]
fn station_phase_uses_adjusted_temperature_boundaries() {
    assert_eq!(
        classify_station_increment(1.0, STATION_SNOW_MAX_TEMPERATURE_C).kind,
        PrecipitationKind::Snow
    );
    assert_eq!(
        classify_station_increment(1.0, STATION_SNOW_MAX_TEMPERATURE_C + 0.01).kind,
        PrecipitationKind::Mixed
    );
    assert_eq!(
        classify_station_increment(1.0, STATION_RAIN_MIN_TEMPERATURE_C - 0.01).kind,
        PrecipitationKind::Mixed
    );
    assert_eq!(
        classify_station_increment(1.0, STATION_RAIN_MIN_TEMPERATURE_C).kind,
        PrecipitationKind::Rain
    );
}

#[test]
fn snow_ground_keeps_cover_independent_from_falling_precipitation() {
    let threshold = SNOW_GROUND_DEPTH_THRESHOLD_MM;
    let likely = infer(Some(threshold), Some(threshold), None);
    assert_eq!(
        (likely.state, likely.confidence),
        (SnowGround::Likely, Confidence::Medium)
    );
    assert!(likely.reasons.contains(&ReasonCode::TwoModeledSourcesAgree));
    let possible = infer(Some(threshold), Some(threshold - 0.01), None);
    assert_eq!(
        (possible.state, possible.confidence),
        (SnowGround::Possible, Confidence::Low)
    );
    assert!(possible.reasons.contains(&ReasonCode::SourcesDisagree));
    let unlikely = infer(Some(threshold - 0.01), Some(threshold - 0.01), None);
    assert_eq!(
        (unlikely.state, unlikely.confidence),
        (SnowGround::Unlikely, Confidence::Low)
    );
    assert_eq!(
        infer(None, Some(threshold), None).state,
        SnowGround::Unknown
    );
    assert_eq!(
        infer(Some(f64::NAN), Some(threshold), None).state,
        SnowGround::Unknown
    );
}

#[test]
fn station_evidence_changes_reasons_not_route_state_without_contradictions() {
    for (left, right, station_support) in [
        (20.0, 20.0, true),
        (20.0, 20.0, false),
        (20.0, 0.0, true),
        (20.0, 0.0, false),
        (0.0, 0.0, true),
        (0.0, 0.0, false),
    ] {
        let without = infer(Some(left), Some(right), None);
        let with_station = infer(Some(left), Some(right), Some(station_support));
        assert_eq!(without.state, with_station.state);
        assert!(
            with_station
                .reasons
                .contains(&ReasonCode::DirectObservation)
        );
        assert_eq!(
            with_station
                .reasons
                .iter()
                .filter(|reason| **reason == ReasonCode::SourcesDisagree)
                .count(),
            usize::from(with_station.reasons.contains(&ReasonCode::SourcesDisagree))
        );
        assert!(
            !(with_station.reasons.contains(&ReasonCode::SourcesAgree)
                && with_station.reasons.contains(&ReasonCode::SourcesDisagree))
        );
    }
}
