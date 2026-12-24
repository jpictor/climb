use climb_weather::{
    alignment::{TimedValue, interpolate_hourly},
    contracts::weather::{PrecipitationKind, SnowGround},
    lapse::adjust_temperature,
    precipitation::{ModelPhaseFlags, classify_model},
    snow_ground::infer,
    wind_chill::calculate,
};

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
            assert_ne!(
                result.confidence,
                climb_weather::contracts::weather::Confidence::High
            );
        }
    }
}
