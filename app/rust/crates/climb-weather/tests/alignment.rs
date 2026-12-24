use climb_weather::{
    alignment::{
        AlignmentError, IntervalValue, MAX_HOURLY_GAP_SECONDS, MAX_SNODAS_AGE_SECONDS, TimedValue,
        hold_interval, hold_snodas_daily, interpolate_hourly, validate_monotonic_utc,
        wind_speed_kmh,
    },
    source::awdb::{AmbiguousHour, ProviderTimeZone},
    spatial::{GridCandidate, nearest_grid_cell},
};

#[test]
fn validates_monotonic_utc_and_hourly_boundaries() {
    assert_eq!(validate_monotonic_utc(&[0, 1, 2]), Ok(()));
    assert_eq!(
        validate_monotonic_utc(&[0, 0]),
        Err(AlignmentError::NonMonotonicTime)
    );
    let samples = [
        TimedValue {
            epoch_s: 0,
            value: 0.0,
        },
        TimedValue {
            epoch_s: 3_600,
            value: 10.0,
        },
    ];
    assert_eq!(interpolate_hourly(&samples, 0), Ok(0.0));
    assert_eq!(interpolate_hourly(&samples, 1_800), Ok(5.0));
    assert_eq!(interpolate_hourly(&samples, 3_600), Ok(10.0));
    assert_eq!(
        interpolate_hourly(&samples, -1),
        Err(AlignmentError::OutsideCoverage)
    );
}

#[test]
fn rejects_gap_beyond_boundary_but_accepts_boundary() {
    let at = [
        TimedValue {
            epoch_s: 0,
            value: 0.0,
        },
        TimedValue {
            epoch_s: MAX_HOURLY_GAP_SECONDS,
            value: 2.0,
        },
    ];
    assert_eq!(
        interpolate_hourly(&at, 1),
        Ok(2.0 / MAX_HOURLY_GAP_SECONDS as f64)
    );
    let beyond = [
        TimedValue {
            epoch_s: 0,
            value: 0.0,
        },
        TimedValue {
            epoch_s: MAX_HOURLY_GAP_SECONDS + 1,
            value: 2.0,
        },
    ];
    assert_eq!(
        interpolate_hourly(&beyond, 1),
        Err(AlignmentError::MissingInterval)
    );
}

#[test]
fn precipitation_interval_hold_respects_end_boundary_and_midnight() {
    let intervals = [
        IntervalValue {
            start_epoch_s: 86_399,
            end_epoch_s: 86_400,
            value: "rain",
        },
        IntervalValue {
            start_epoch_s: 86_400,
            end_epoch_s: 90_000,
            value: "snow",
        },
    ];
    assert_eq!(hold_interval(&intervals, 86_399), Ok("rain"));
    assert_eq!(hold_interval(&intervals, 86_400), Ok("snow"));
    assert_eq!(
        hold_interval(&intervals, 90_000),
        Err(AlignmentError::OutsideCoverage)
    );
}

#[test]
fn daily_hold_records_age_and_staleness_on_both_sides() {
    let samples = [TimedValue {
        epoch_s: 0,
        value: 12.0,
    }];
    assert_eq!(
        hold_snodas_daily(&samples, MAX_SNODAS_AGE_SECONDS)
            .unwrap()
            .age_seconds,
        MAX_SNODAS_AGE_SECONDS
    );
    assert_eq!(
        hold_snodas_daily(&samples, MAX_SNODAS_AGE_SECONDS + 1),
        Err(AlignmentError::StaleSource)
    );
}

#[test]
fn provider_timezone_controls_fixed_and_dst_hours() {
    let fixed = ProviderTimeZone::parse("-08:00").unwrap();
    assert_eq!(
        fixed.local_to_utc("2024-01-01T00:00:00", None).unwrap(),
        1_704_096_000
    );
    let pacific = ProviderTimeZone::parse("America/Los_Angeles").unwrap();
    assert!(pacific.local_to_utc("2024-03-10T02:30:00", None).is_err());
    let earlier = pacific
        .local_to_utc("2024-11-03T01:30:00", Some(AmbiguousHour::Earlier))
        .unwrap();
    let later = pacific
        .local_to_utc("2024-11-03T01:30:00", Some(AmbiguousHour::Later))
        .unwrap();
    assert_eq!(later - earlier, 3_600);
    assert!(pacific.local_to_utc("2024-11-03T01:30:00", None).is_err());
}

#[test]
fn local_grid_selection_is_nearest_and_wind_uses_uv() {
    let selected = nearest_grid_cell(&[
        GridCandidate {
            cell_index: 2,
            distance_m: 10.0,
            value: 2.0,
        },
        GridCandidate {
            cell_index: 1,
            distance_m: 10.0,
            value: 1.0,
        },
        GridCandidate {
            cell_index: 0,
            distance_m: 20.0,
            value: 0.0,
        },
    ])
    .unwrap();
    assert_eq!(selected.cell_index, 1);
    assert_eq!(wind_speed_kmh(3.0, 4.0), Ok(18.0));
    assert_eq!(
        wind_speed_kmh(f64::NAN, 0.0),
        Err(AlignmentError::NonFinite)
    );
}
