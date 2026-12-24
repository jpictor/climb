use climb_weather::{
    contracts::weather::{Confidence, PrecipitationKind, ReasonCode, SnowGround},
    segment::{
        BandSample, MAX_DISPLAY_EXCURSION_SECONDS, MAX_SNOW_ISLAND_DISTANCE_M,
        MAX_SNOW_ISLAND_SECONDS, build_segments, merge_short_excursions, stabilize_snow_samples,
    },
};

fn sample<T>(start: i64, end: i64, band: Option<T>) -> BandSample<T> {
    BandSample {
        start_epoch_s: start,
        end_epoch_s: end,
        start_distance_m: start as f64,
        end_distance_m: end as f64,
        band,
        confidence: Confidence::Medium,
        reasons: vec![ReasonCode::ModeledSource],
        provenance: vec!["modeled-product".to_owned()],
        cell_id: start as u64,
        pass: 0,
        gap_before: false,
        filled: false,
    }
}

#[test]
fn display_excursion_merges_only_below_five_minutes() {
    let mut below = vec![
        sample(0, 600, Some(1)),
        sample(600, 600 + MAX_DISPLAY_EXCURSION_SECONDS - 1, Some(2)),
        sample(899, 1_500, Some(1)),
    ];
    merge_short_excursions(&mut below);
    assert_eq!(below[1].band, Some(1));
    let mut at = vec![
        sample(0, 600, Some(1)),
        sample(600, 600 + MAX_DISPLAY_EXCURSION_SECONDS, Some(2)),
        sample(900, 1_500, Some(1)),
    ];
    merge_short_excursions(&mut at);
    assert_eq!(at[1].band, Some(2));
}

#[test]
fn unknown_gap_filled_provenance_and_pass_are_hard_barriers() {
    let mut unknown = vec![
        sample(0, 10, Some(1)),
        sample(10, 20, None),
        sample(20, 30, Some(1)),
    ];
    merge_short_excursions(&mut unknown);
    assert_eq!(unknown[1].band, None);
    let mut gap = vec![
        sample(0, 10, Some(1)),
        sample(10, 20, Some(2)),
        sample(20, 30, Some(1)),
    ];
    gap[1].gap_before = true;
    merge_short_excursions(&mut gap);
    assert_eq!(gap[1].band, Some(2));
    let mut filled = vec![
        sample(0, 10, Some(1)),
        sample(10, 20, Some(2)),
        sample(20, 30, Some(1)),
    ];
    filled[1].filled = true;
    merge_short_excursions(&mut filled);
    assert_eq!(filled[1].band, Some(2));
    let segments = build_segments(&filled);
    assert_eq!(segments[1].confidence, Confidence::Low);
    assert!(segments[1].reasons.contains(&ReasonCode::FilledInterval));
    let mut provenance = vec![
        sample(0, 10, Some(1)),
        sample(10, 20, Some(2)),
        sample(20, 30, Some(1)),
    ];
    provenance[1].provenance = vec!["other-modeled-product".to_owned()];
    merge_short_excursions(&mut provenance);
    assert_eq!(provenance[1].band, Some(2));
    let mut pass = vec![
        sample(0, 10, Some(1)),
        sample(10, 20, Some(2)),
        sample(20, 30, Some(1)),
    ];
    pass[1].pass = 1;
    pass[2].pass = 2;
    merge_short_excursions(&mut pass);
    assert_eq!(pass[1].band, Some(2));
}

#[test]
fn precipitation_interval_is_never_smoothed_away() {
    let samples = vec![
        sample(0, 3_600, Some(PrecipitationKind::None)),
        sample(3_600, 3_660, Some(PrecipitationKind::Snow)),
        sample(3_660, 7_200, Some(PrecipitationKind::None)),
    ];
    let segments = build_segments(&samples);
    assert_eq!(segments.len(), 3);
    assert_eq!(segments[1].band, Some(PrecipitationKind::Snow));
}

#[test]
fn three_unique_cell_majority_removes_an_interior_snow_cell() {
    let mut samples = vec![
        sample(0, 700, Some(SnowGround::Likely)),
        sample(700, 1_400, Some(SnowGround::Possible)),
        sample(1_400, 2_100, Some(SnowGround::Likely)),
    ];
    samples[0].cell_id = 1;
    samples[1].cell_id = 2;
    samples[2].cell_id = 3;
    stabilize_snow_samples(&mut samples);
    assert_eq!(samples[1].band, Some(SnowGround::Likely));
    assert_eq!(samples[1].confidence, Confidence::Low);
    assert!(samples[1].reasons.contains(&ReasonCode::SpatialSmoothing));
}

#[test]
fn snow_island_thresholds_are_strict_and_source_matched() {
    let mut below_time = vec![
        sample(0, 1_000, Some(SnowGround::Likely)),
        sample(
            1_000,
            1_000 + MAX_SNOW_ISLAND_SECONDS - 1,
            Some(SnowGround::Possible),
        ),
        sample(1_599, 2_500, Some(SnowGround::Likely)),
    ];
    for item in &mut below_time {
        item.cell_id = 1;
        item.end_distance_m = item.start_distance_m + MAX_SNOW_ISLAND_DISTANCE_M + 1.0;
    }
    stabilize_snow_samples(&mut below_time);
    assert_eq!(below_time[1].band, Some(SnowGround::Likely));

    let mut at_both = vec![
        sample(0, 1_000, Some(SnowGround::Likely)),
        sample(
            1_000,
            1_000 + MAX_SNOW_ISLAND_SECONDS,
            Some(SnowGround::Possible),
        ),
        sample(1_600, 2_500, Some(SnowGround::Likely)),
    ];
    for item in &mut at_both {
        item.cell_id = 1;
    }
    at_both[1].start_distance_m = 0.0;
    at_both[1].end_distance_m = MAX_SNOW_ISLAND_DISTANCE_M;
    stabilize_snow_samples(&mut at_both);
    assert_eq!(at_both[1].band, Some(SnowGround::Possible));

    let mut changed_source = below_time.clone();
    changed_source[1].band = Some(SnowGround::Possible);
    changed_source[1].provenance = vec!["changed-product".to_owned()];
    stabilize_snow_samples(&mut changed_source);
    assert_eq!(changed_source[1].band, Some(SnowGround::Possible));
}
