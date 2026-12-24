use crate::{
    ContractError, Version1,
    cache::Sha256,
    time::{DecimalOne, EpochSecond, UtcInstant},
};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Acquire,
    Normalize,
    BuildSnapshot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Complete,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherJob {
    pub version: Version1,
    pub job_kind: JobKind,
    pub state: JobState,
    pub queued_at: UtcInstant,
    pub updated_at: UtcInstant,
    pub attempt: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Unknown,
    Low,
    Medium,
    High,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    DirectObservation,
    ModeledSource,
    TwoModeledSourcesAgree,
    SourcesAgree,
    SourcesDisagree,
    MissingSource,
    StaleSource,
    OutsideCoverage,
    FilledInterval,
    ElevationMismatch,
    DistantSource,
    InvalidQualityControl,
    ImplausibleValue,
    CumulativeReset,
    NotApplicable,
    InferredSource,
    SpatialSmoothing,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeatherSource {
    Hrrr,
    Snodas,
    Awdb,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrecipitationKind {
    None,
    Rain,
    Snow,
    Mixed,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnowGround {
    Likely,
    Possible,
    Unlikely,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrecipitationValue {
    pub amount_mm: Option<DecimalOne>,
    pub kind: PrecipitationKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumericRange {
    pub minimum: DecimalOne,
    pub maximum: DecimalOne,
}

impl NumericRange {
    pub fn new(minimum: DecimalOne, maximum: DecimalOne) -> Result<Self, ContractError> {
        if minimum <= maximum {
            Ok(Self { minimum, maximum })
        } else {
            Err(ContractError::InvalidSegment)
        }
    }

    fn validate(&self) -> Result<(), ContractError> {
        if self.minimum <= self.maximum {
            Ok(())
        } else {
            Err(ContractError::InvalidSegment)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    Observed,
    Modeled,
    Inferred,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceOutcome {
    Used,
    Missing,
    Stale,
    OutsideCoverage,
    InvalidQualityControl,
    Duplicate,
    InvalidUnit,
    Implausible,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerProvenance {
    pub sources: Vec<WeatherSource>,
    pub evidence: Vec<EvidenceStatus>,
    pub modeled: bool,
    pub filled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerSegment<T> {
    pub start_epoch_s: EpochSecond,
    pub end_epoch_s: EpochSecond,
    pub value: T,
    pub confidence: Confidence,
    pub reasons: Vec<ReasonCode>,
    pub provenance: LayerProvenance,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLayerSegment<T> {
    start_epoch_s: EpochSecond,
    end_epoch_s: EpochSecond,
    value: T,
    confidence: Confidence,
    reasons: Vec<ReasonCode>,
    provenance: LayerProvenance,
}

impl<'de, T> Deserialize<'de> for LayerSegment<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawLayerSegment::<T>::deserialize(deserializer)?;
        if raw.end_epoch_s.0 <= raw.start_epoch_s.0 {
            return Err(serde::de::Error::custom("invalid weather interval"));
        }
        Ok(Self {
            start_epoch_s: raw.start_epoch_s,
            end_epoch_s: raw.end_epoch_s,
            value: raw.value,
            confidence: raw.confidence,
            reasons: raw.reasons,
            provenance: raw.provenance,
        })
    }
}

impl<T> LayerSegment<T> {
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.end_epoch_s.0 > self.start_epoch_s.0 {
            Ok(())
        } else {
            Err(ContractError::InvalidSegment)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherLayers {
    pub temperature_c: Vec<LayerSegment<Option<NumericRange>>>,
    pub wind_kmh: Vec<LayerSegment<Option<NumericRange>>>,
    pub wind_chill_c: Vec<LayerSegment<Option<NumericRange>>>,
    pub precipitation: Vec<LayerSegment<PrecipitationValue>>,
    pub snow_ground: Vec<LayerSegment<SnowGround>>,
}

impl WeatherLayers {
    pub fn validate(&self) -> Result<(), ContractError> {
        validate_numeric_segments(&self.temperature_c)?;
        validate_numeric_segments(&self.wind_kmh)?;
        validate_numeric_segments(&self.wind_chill_c)?;
        validate_segments(&self.precipitation)?;
        validate_segments(&self.snow_ground)
    }
}

fn validate_numeric_segments(
    segments: &[LayerSegment<Option<NumericRange>>],
) -> Result<(), ContractError> {
    validate_segments(segments)?;
    for range in segments.iter().filter_map(|segment| segment.value.as_ref()) {
        range.validate()?;
    }
    Ok(())
}

fn validate_segments<T>(segments: &[LayerSegment<T>]) -> Result<(), ContractError> {
    for segment in segments {
        segment.validate()?;
    }
    if segments
        .windows(2)
        .any(|pair| pair[0].end_epoch_s.0 > pair[1].start_epoch_s.0)
    {
        return Err(ContractError::InvalidSegment);
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSummary {
    pub available: bool,
    pub modeled: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicWeatherProduct {
    Hrrr,
    SnodasG02158,
    Awdb,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicSourceVersion {
    HrrrOperational,
    G02158V1,
    AwdbV1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceLimitation {
    ModeledEstimate,
    DailySnowAnalysis,
    StationCoverageVaries,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceDescription {
    pub source: WeatherSource,
    pub product: PublicWeatherProduct,
    pub source_version: PublicSourceVersion,
    pub evidence: Vec<EvidenceStatus>,
    pub modeled: bool,
    pub native_valid_from: UtcInstant,
    pub native_valid_to: UtcInstant,
    pub spatial_resolution_m: Option<DecimalOne>,
    pub temporal_resolution_s: u32,
    pub source_age_s: Option<u32>,
    pub interpolation: Vec<AlignmentMethod>,
    pub limitations: Vec<SourceLimitation>,
}

impl SourceDescription {
    fn validate(&self) -> Result<(), ContractError> {
        if self.native_valid_to <= self.native_valid_from || self.temporal_resolution_s == 0 {
            Err(ContractError::InvalidSegment)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionKind {
    SurfaceSnow,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WeatherSuggestion {
    pub version: Version1,
    pub kind: SuggestionKind,
    pub start_epoch_s: EpochSecond,
    pub end_epoch_s: EpochSecond,
    pub confidence: Confidence,
    pub reasons: Vec<ReasonCode>,
    pub sources: Vec<WeatherSource>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWeatherSuggestion {
    version: Version1,
    kind: SuggestionKind,
    start_epoch_s: EpochSecond,
    end_epoch_s: EpochSecond,
    confidence: Confidence,
    reasons: Vec<ReasonCode>,
    sources: Vec<WeatherSource>,
}

impl<'de> Deserialize<'de> for WeatherSuggestion {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawWeatherSuggestion::deserialize(deserializer)?;
        if raw.end_epoch_s.0 <= raw.start_epoch_s.0 {
            return Err(serde::de::Error::custom("invalid suggestion interval"));
        }
        Ok(Self {
            version: raw.version,
            kind: raw.kind,
            start_epoch_s: raw.start_epoch_s,
            end_epoch_s: raw.end_epoch_s,
            confidence: raw.confidence,
            reasons: raw.reasons,
            sources: raw.sources,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OwnerWeatherSnapshot {
    pub version: Version1,
    pub generated_at: UtcInstant,
    pub layers: WeatherLayers,
    pub suggestions: Vec<WeatherSuggestion>,
    pub source_summary: BTreeMap<WeatherSource, SourceSummary>,
    pub sources: Vec<SourceDescription>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOwnerWeatherSnapshot {
    version: Version1,
    generated_at: UtcInstant,
    layers: WeatherLayers,
    suggestions: Vec<WeatherSuggestion>,
    source_summary: BTreeMap<WeatherSource, SourceSummary>,
    sources: Vec<SourceDescription>,
}

impl<'de> Deserialize<'de> for OwnerWeatherSnapshot {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawOwnerWeatherSnapshot::deserialize(deserializer)?;
        raw.layers.validate().map_err(serde::de::Error::custom)?;
        validate_suggestions(&raw.suggestions).map_err(serde::de::Error::custom)?;
        validate_sources(&raw.sources).map_err(serde::de::Error::custom)?;
        Ok(Self {
            version: raw.version,
            generated_at: raw.generated_at,
            layers: raw.layers,
            suggestions: raw.suggestions,
            source_summary: raw.source_summary,
            sources: raw.sources,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PublicWeatherSnapshot {
    pub version: Version1,
    pub generated_at: UtcInstant,
    pub layers: WeatherLayers,
    pub suggestions: Vec<WeatherSuggestion>,
    pub sources: Vec<SourceDescription>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPublicWeatherSnapshot {
    version: Version1,
    generated_at: UtcInstant,
    layers: WeatherLayers,
    suggestions: Vec<WeatherSuggestion>,
    sources: Vec<SourceDescription>,
}

impl<'de> Deserialize<'de> for PublicWeatherSnapshot {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawPublicWeatherSnapshot::deserialize(deserializer)?;
        raw.layers.validate().map_err(serde::de::Error::custom)?;
        validate_suggestions(&raw.suggestions).map_err(serde::de::Error::custom)?;
        validate_sources(&raw.sources).map_err(serde::de::Error::custom)?;
        Ok(Self {
            version: raw.version,
            generated_at: raw.generated_at,
            layers: raw.layers,
            suggestions: raw.suggestions,
            sources: raw.sources,
        })
    }
}

fn validate_suggestions(suggestions: &[WeatherSuggestion]) -> Result<(), ContractError> {
    if suggestions
        .windows(2)
        .any(|pair| pair[0].end_epoch_s.0 > pair[1].start_epoch_s.0)
    {
        Err(ContractError::InvalidSegment)
    } else {
        Ok(())
    }
}

fn validate_sources(sources: &[SourceDescription]) -> Result<(), ContractError> {
    for source in sources {
        source.validate()?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeatherLayerKind {
    Temperature,
    Wind,
    WindChill,
    Precipitation,
    SnowGround,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlignmentMethod {
    LinearHourly,
    IntervalHold,
    DailyHold,
    CumulativeDifference,
    DirectObservation,
    Derived,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateLayerSource {
    pub layer: WeatherLayerKind,
    pub start_epoch_s: EpochSecond,
    pub end_epoch_s: EpochSecond,
    pub source: WeatherSource,
    pub product: String,
    pub source_version: String,
    pub source_sha256: Sha256,
    pub normalized_sha256: Option<Sha256>,
    pub native_valid_from: UtcInstant,
    pub native_valid_to: UtcInstant,
    pub spatial_resolution_m: Option<DecimalOne>,
    pub temporal_resolution_s: u32,
    pub alignment: AlignmentMethod,
    pub evidence: Vec<EvidenceStatus>,
    pub outcomes: Vec<SourceOutcome>,
    pub source_age_s: Option<u32>,
    pub lapse_adjustment_c: Option<DecimalOne>,
    pub grid_cell: Option<String>,
    pub station_id: Option<String>,
    pub distance_m: Option<DecimalOne>,
    pub elevation_mismatch_m: Option<DecimalOne>,
    pub cache_object: Option<String>,
    pub source_url: Option<String>,
    pub missing: bool,
    pub implausible: bool,
}

impl PrivateLayerSource {
    fn validate(&self) -> Result<(), ContractError> {
        if self.end_epoch_s.0 <= self.start_epoch_s.0
            || self.native_valid_to <= self.native_valid_from
            || self.product.trim().is_empty()
            || self.source_version.trim().is_empty()
            || self.temporal_resolution_s == 0
            || (self.grid_cell.is_some() && self.station_id.is_some())
        {
            return Err(ContractError::InvalidSegment);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivatePrecipitationSegment {
    pub start_epoch_s: EpochSecond,
    pub end_epoch_s: EpochSecond,
    pub hrrr: Option<PrecipitationValue>,
    pub awdb: Option<PrecipitationValue>,
}

impl PrivatePrecipitationSegment {
    fn validate(&self) -> Result<(), ContractError> {
        if self.end_epoch_s.0 > self.start_epoch_s.0 {
            Ok(())
        } else {
            Err(ContractError::InvalidSegment)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateSnowDepthSegment {
    pub start_epoch_s: EpochSecond,
    pub end_epoch_s: EpochSecond,
    pub snodas_depth_mm: Option<DecimalOne>,
    pub hrrr_depth_mm: Option<DecimalOne>,
}

impl PrivateSnowDepthSegment {
    fn validate(&self) -> Result<(), ContractError> {
        if self.end_epoch_s.0 > self.start_epoch_s.0 {
            Ok(())
        } else {
            Err(ContractError::InvalidSegment)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateSnapshotProvenance {
    pub weather_build: String,
    pub layer_sources: Vec<PrivateLayerSource>,
    pub internal_errors: Vec<String>,
    pub user_identifier: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrivateWeatherSnapshot {
    pub version: Version1,
    pub owner: OwnerWeatherSnapshot,
    pub precipitation_sources: Vec<PrivatePrecipitationSegment>,
    pub snow_depth: Vec<PrivateSnowDepthSegment>,
    pub provenance: PrivateSnapshotProvenance,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPrivateWeatherSnapshot {
    version: Version1,
    owner: OwnerWeatherSnapshot,
    precipitation_sources: Vec<PrivatePrecipitationSegment>,
    snow_depth: Vec<PrivateSnowDepthSegment>,
    provenance: PrivateSnapshotProvenance,
}

impl<'de> Deserialize<'de> for PrivateWeatherSnapshot {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawPrivateWeatherSnapshot::deserialize(deserializer)?;
        if raw.provenance.weather_build.trim().is_empty() {
            return Err(serde::de::Error::custom("missing weather build"));
        }
        for precipitation in &raw.precipitation_sources {
            precipitation.validate().map_err(serde::de::Error::custom)?;
        }
        if raw
            .precipitation_sources
            .windows(2)
            .any(|pair| pair[0].end_epoch_s.0 > pair[1].start_epoch_s.0)
        {
            return Err(serde::de::Error::custom(
                "overlapping private precipitation intervals",
            ));
        }
        for depth in &raw.snow_depth {
            depth.validate().map_err(serde::de::Error::custom)?;
        }
        if raw
            .snow_depth
            .windows(2)
            .any(|pair| pair[0].end_epoch_s.0 > pair[1].start_epoch_s.0)
        {
            return Err(serde::de::Error::custom(
                "overlapping private depth intervals",
            ));
        }
        for source in &raw.provenance.layer_sources {
            source.validate().map_err(serde::de::Error::custom)?;
        }
        Ok(Self {
            version: raw.version,
            owner: raw.owner,
            precipitation_sources: raw.precipitation_sources,
            snow_depth: raw.snow_depth,
            provenance: raw.provenance,
        })
    }
}

impl PrivateWeatherSnapshot {
    pub fn owner_projection(&self) -> OwnerWeatherSnapshot {
        self.owner.clone()
    }

    pub fn public_projection(&self) -> PublicWeatherSnapshot {
        PublicWeatherSnapshot::from(self.owner.clone())
    }
}

impl From<OwnerWeatherSnapshot> for PublicWeatherSnapshot {
    fn from(owner: OwnerWeatherSnapshot) -> Self {
        Self {
            version: owner.version,
            generated_at: owner.generated_at,
            layers: owner.layers,
            suggestions: owner.suggestions,
            sources: owner.sources,
        }
    }
}
