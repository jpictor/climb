//! The climb item's `weather_json` document. The Python API writes QUEUED (and the states it
//! decides without Rust); the enrichment Lambda writes every other state.
use crate::{Version1, time::UtcInstant, weather::Confidence};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WeatherItemState {
    Queued,
    WaitingCache,
    Processing,
    Ready,
    Partial,
    Failed,
    Stale,
    NotApplicable,
    OutsideCoverage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerAvailability {
    Available,
    Partial,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherSummary {
    pub temperature: LayerAvailability,
    pub precipitation: LayerAvailability,
    pub wind: LayerAvailability,
    pub snow_ground: LayerAvailability,
    pub overall_confidence: Confidence,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherItemError {
    pub code: String,
    pub at: UtcInstant,
    pub retryable: bool,
}

/// The document stored (as a JSON string) in the climb item's `weather_json` attribute.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherItem {
    pub version: Version1,
    pub state: WeatherItemState,
    pub weather_build: Option<String>,
    pub generated_at: Option<UtcInstant>,
    pub owner_key: Option<String>,
    pub private_key: Option<String>,
    pub summary: Option<WeatherSummary>,
    pub error: Option<WeatherItemError>,
    pub updated_at: UtcInstant,
}
