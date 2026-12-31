//! The `weather_json` documents the enrichment function writes, and the snapshot summary.

use climb_weather::contracts::{
    Version1,
    compat::{PreviousWeather, weather_context_keys},
    time::UtcInstant,
    weather::{Confidence, LayerSegment, OwnerWeatherSnapshot, PrecipitationKind, SnowGround},
    weather_item::{
        LayerAvailability, WeatherItem, WeatherItemError, WeatherItemState, WeatherSummary,
    },
};
use std::collections::BTreeMap;

/// A READY or PARTIAL document pointing at the snapshot objects just written.
pub fn snapshot_item(
    state: WeatherItemState,
    weather_build: &str,
    generated_at: UtcInstant,
    keys: (String, String),
    summary: WeatherSummary,
    now: UtcInstant,
) -> WeatherItem {
    WeatherItem {
        version: Version1,
        state,
        weather_build: Some(weather_build.to_owned()),
        generated_at: Some(generated_at),
        owner_key: Some(keys.0),
        private_key: Some(keys.1),
        summary: Some(summary),
        error: None,
        updated_at: now,
    }
}

/// Any other state. With `previous` (the snapshot the climb already had), its keys, build,
/// time and summary stay on the document so the API can keep serving it.
pub fn status_item(
    state: WeatherItemState,
    now: UtcInstant,
    error: Option<WeatherItemError>,
    previous: Option<(&str, &str, &PreviousWeather)>,
) -> WeatherItem {
    let previous = previous.and_then(|(user, climb_id, previous)| {
        weather_context_keys(user, climb_id, &previous.weather_build)
            .ok()
            .map(|keys| (keys, previous))
    });
    let previous = previous.as_ref();
    WeatherItem {
        version: Version1,
        state,
        weather_build: previous.map(|(_, previous)| previous.weather_build.clone()),
        generated_at: previous.map(|(_, previous)| previous.generated_at.clone()),
        owner_key: previous.map(|((owner, _), _)| owner.clone()),
        private_key: previous.map(|((_, private), _)| private.clone()),
        summary: previous.map(|(_, previous)| previous.summary.clone()),
        error,
        updated_at: now,
    }
}

/// The failure state: STALE when an earlier snapshot stays readable, FAILED otherwise.
pub fn failure_state(previous: Option<&PreviousWeather>) -> WeatherItemState {
    if previous.is_some() {
        WeatherItemState::Stale
    } else {
        WeatherItemState::Failed
    }
}

fn availability<T>(segments: &[LayerSegment<T>], known: impl Fn(&T) -> bool) -> LayerAvailability {
    let total: i64 = segments
        .iter()
        .map(|segment| segment.end_epoch_s.0 - segment.start_epoch_s.0)
        .sum();
    let covered: i64 = segments
        .iter()
        .filter(|segment| known(&segment.value))
        .map(|segment| segment.end_epoch_s.0 - segment.start_epoch_s.0)
        .sum();
    if total == 0 || covered == 0 {
        LayerAvailability::Unknown
    } else if covered == total {
        LayerAvailability::Available
    } else {
        LayerAvailability::Partial
    }
}

fn add_confidence<T>(
    totals: &mut BTreeMap<u8, i64>,
    segments: &[LayerSegment<T>],
    known: impl Fn(&T) -> bool,
) {
    for segment in segments.iter().filter(|segment| known(&segment.value)) {
        let rank = match segment.confidence {
            Confidence::Unknown => 0,
            Confidence::Low => 1,
            Confidence::Medium => 2,
            Confidence::High => 3,
        };
        *totals.entry(rank).or_default() += segment.end_epoch_s.0 - segment.start_epoch_s.0;
    }
}

/// Per-layer availability (by time covered with a known value), the overall confidence (the
/// confidence covering the most time among known values of all five layers; ties go to the
/// lower one), and the state: READY when temperature, precipitation, wind and snow on the
/// ground are all available, PARTIAL otherwise.
pub fn summarize(owner: &OwnerWeatherSnapshot) -> (WeatherItemState, WeatherSummary) {
    let layers = &owner.layers;
    let numeric = |value: &Option<_>| value.is_some();
    let precipitation = |value: &climb_weather::contracts::weather::PrecipitationValue| {
        value.kind != PrecipitationKind::Unknown
    };
    let snow = |value: &SnowGround| *value != SnowGround::Unknown;
    let summary_without_confidence = (
        availability(&layers.temperature_c, numeric),
        availability(&layers.precipitation, precipitation),
        availability(&layers.wind_kmh, numeric),
        availability(&layers.snow_ground, snow),
    );
    let mut totals = BTreeMap::new();
    add_confidence(&mut totals, &layers.temperature_c, numeric);
    add_confidence(&mut totals, &layers.wind_kmh, numeric);
    add_confidence(&mut totals, &layers.wind_chill_c, numeric);
    add_confidence(&mut totals, &layers.precipitation, precipitation);
    add_confidence(&mut totals, &layers.snow_ground, snow);
    let overall = totals
        .iter()
        .max_by(|left, right| left.1.cmp(right.1).then(right.0.cmp(left.0)))
        .map_or(Confidence::Unknown, |(rank, _)| match rank {
            1 => Confidence::Low,
            2 => Confidence::Medium,
            3 => Confidence::High,
            _ => Confidence::Unknown,
        });
    let (temperature, precipitation, wind, snow_ground) = summary_without_confidence;
    let ready = [temperature, precipitation, wind, snow_ground]
        .iter()
        .all(|value| *value == LayerAvailability::Available);
    (
        if ready {
            WeatherItemState::Ready
        } else {
            WeatherItemState::Partial
        },
        WeatherSummary {
            temperature,
            precipitation,
            wind,
            snow_ground,
            overall_confidence: overall,
        },
    )
}
