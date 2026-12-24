use climb_contracts::{
    time::{DecimalOne, UtcInstant},
    weather::OwnerWeatherSnapshot,
};

const FIXTURE: &str = include_str!("../../../fixtures/contracts/weather-snapshot-v1.json");

#[test]
fn snapshot_round_trip_is_stable() {
    let snapshot: OwnerWeatherSnapshot = serde_json::from_str(FIXTURE).unwrap();
    snapshot.layers.validate().unwrap();
    let once = serde_json::to_string(&snapshot).unwrap();
    let twice =
        serde_json::to_string(&serde_json::from_str::<OwnerWeatherSnapshot>(&once).unwrap())
            .unwrap();
    assert_eq!(once, twice);
}

#[test]
fn serialized_intervals_reject_zero_reversed_and_overlapping_ranges() {
    let mut value: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    value["layers"]["temperature_c"][0]["end_epoch_s"] = 0.into();
    assert!(serde_json::from_value::<OwnerWeatherSnapshot>(value.clone()).is_err());
    value["layers"]["temperature_c"][0]["end_epoch_s"] = (-1).into();
    assert!(serde_json::from_value::<OwnerWeatherSnapshot>(value).is_err());

    let mut overlap: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let mut second = overlap["layers"]["temperature_c"][0].clone();
    second["start_epoch_s"] = 200.into();
    second["end_epoch_s"] = 400.into();
    overlap["layers"]["temperature_c"]
        .as_array_mut()
        .unwrap()
        .push(second);
    assert!(serde_json::from_value::<OwnerWeatherSnapshot>(overlap).is_err());
}

#[test]
fn native_values_round_to_one_decimal() {
    let value = DecimalOne::new(12.349).unwrap();
    assert_eq!(value.get(), 12.3);
    assert_eq!(serde_json::to_string(&value).unwrap(), "12.3");
    assert!(DecimalOne::new(f64::NAN).is_err());
    assert!(DecimalOne::new(f64::INFINITY).is_err());
    assert!(DecimalOne::new(f64::MAX).is_err());
    assert!(DecimalOne::new(-f64::MAX).is_err());
    assert!(serde_json::from_str::<DecimalOne>("1e308").is_err());
    assert!(serde_json::from_str::<DecimalOne>("1e400").is_err());
}

#[test]
fn utc_is_whole_second_z_only_and_timezone_independent() {
    assert!(UtcInstant::parse("2026-01-02T03:04:05Z").is_ok());
    for invalid in [
        "2026-01-02T03:04:05.1Z",
        "2026-01-02T03:04:05+00:00",
        "2026-01-02T03:04:05-08:00",
        "2026-02-30T03:04:05Z",
    ] {
        assert!(UtcInstant::parse(invalid).is_err(), "accepted {invalid}");
    }
}
