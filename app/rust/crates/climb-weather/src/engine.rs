use crate::{
    alignment::{
        AlignmentError, IntervalValue, TimedValue, hold_interval, hold_snodas_daily,
        interpolate_hourly, wind_speed_kmh,
    },
    confidence,
    lapse::{LOW_CONFIDENCE_ELEVATION_MISMATCH_M, adjust_temperature},
    precipitation::{
        ModelPhaseFlags, classify_model, classify_station_increment, reconcile_valid_categories,
    },
    segment::{BandSample, merge_short_excursions, stabilize_snow_samples},
    snow_ground::{
        self, MAX_PLAUSIBLE_SNOW_DEPTH_MM, SNOW_GROUND_DEPTH_THRESHOLD_MM, SnowDepthOutcome,
    },
    source::awdb::{
        AwdbChunk, AwdbElement, AwdbRecord, AwdbUnavailableReason, PrecipitationIncrement,
    },
    suggestion,
    wind_chill::{self, WindChill},
};
use climb_contracts::{
    Version1,
    cache::Sha256,
    time::{DecimalOne, EpochSecond, UtcInstant, epoch_in_range},
    weather::{
        AlignmentMethod, Confidence, EvidenceStatus, LayerProvenance, LayerSegment, NumericRange,
        OwnerWeatherSnapshot, PrecipitationKind, PrecipitationValue, PrivateLayerSource,
        PrivatePrecipitationSegment, PrivateSnapshotProvenance, PrivateSnowDepthSegment,
        PrivateWeatherSnapshot, PublicSourceVersion, PublicWeatherProduct, ReasonCode, SnowGround,
        SourceDescription, SourceLimitation, SourceOutcome, SourceSummary, WeatherLayerKind,
        WeatherLayers, WeatherSource,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub const TEMPERATURE_DISPLAY_BAND_C: f64 = 1.0;
pub const WIND_DISPLAY_BAND_KMH: f64 = 10.0;
pub const DISTANT_SOURCE_M: f64 = 10_000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct LayerState<T> {
    pub value: T,
    pub confidence: Confidence,
    pub reasons: Vec<ReasonCode>,
    pub provenance: LayerProvenance,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EngineSample {
    pub start_epoch_s: i64,
    pub end_epoch_s: i64,
    pub start_distance_m: f64,
    pub end_distance_m: f64,
    pub temperature_c: LayerState<Option<DecimalOne>>,
    pub wind_kmh: LayerState<Option<DecimalOne>>,
    pub wind_chill_c: LayerState<Option<DecimalOne>>,
    pub precipitation: LayerState<PrecipitationValue>,
    pub snow_ground: LayerState<SnowGround>,
    pub gap_before: bool,
    pub filled: bool,
    pub pass: u16,
    pub cell_id: u64,
    pub snodas_cell_id: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StationSelectionOutcome {
    NotAttempted,
    Selected,
    NoStationInBounds,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackInterval {
    pub start_epoch_s: i64,
    pub end_epoch_s: i64,
    pub start_distance_m: f64,
    pub end_distance_m: f64,
    pub hrrr_cell_distance_m: f64,
    pub hrrr_elevation_mismatch_m: f64,
    pub snodas_cell_distance_m: f64,
    pub station_distance_m: Option<f64>,
    pub station_elevation_mismatch_m: Option<f64>,
    pub filled: bool,
    pub gap_before: bool,
    pub pass: u16,
    pub hrrr_cell_id: u64,
    pub snodas_cell_id: u64,
    pub station_key: Option<u64>,
    pub station_selection: StationSelectionOutcome,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemperatureUnit {
    Kelvin,
    Celsius,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DepthUnit {
    Metres,
    Millimetres,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TemperatureField {
    pub unit: TemperatureUnit,
    pub samples: Vec<TimedValue>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DepthField {
    pub unit: DepthUnit,
    pub samples: Vec<TimedValue>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelPrecipitation {
    pub amount_mm: f64,
    pub flags: Option<ModelPhaseFlags>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StationPrecipitation {
    pub amount_mm: f64,
    pub reset: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GridCellWeather {
    pub temperature: TemperatureField,
    pub wind_u_mps: Vec<TimedValue>,
    pub wind_v_mps: Vec<TimedValue>,
    pub precipitation: Vec<IntervalValue<ModelPrecipitation>>,
    pub hrrr_snow_depth: DepthField,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StationUnavailable {
    pub element: AwdbElement,
    pub start_epoch_s: i64,
    pub end_epoch_s: i64,
    pub reason: ReasonCode,
    pub outcome: SourceOutcome,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StationWeatherFields {
    pub station_id: String,
    pub temperature_c: Vec<TimedValue>,
    pub precipitation: Vec<IntervalValue<StationPrecipitation>>,
    pub snow_depth_mm: Vec<TimedValue>,
    pub unavailable: Vec<StationUnavailable>,
}

impl StationWeatherFields {
    pub fn from_awdb(
        station_id: &str,
        chunk: &AwdbChunk,
        increments: &[PrecipitationIncrement],
        coverage_start_epoch_s: i64,
        coverage_end_epoch_s: i64,
    ) -> Result<Self, EngineError> {
        if station_id.is_empty()
            || coverage_start_epoch_s >= coverage_end_epoch_s
            || !epoch_in_range(coverage_start_epoch_s)
            || !epoch_in_range(coverage_end_epoch_s)
        {
            return Err(EngineError::InvalidInterval);
        }
        let mut temperature_c = Vec::new();
        let mut snow_depth_mm = Vec::new();
        let mut unavailable = Vec::new();
        for record in &chunk.records {
            match record {
                AwdbRecord::Available { observation } if observation.station_id == station_id => {
                    let target = match observation.element {
                        AwdbElement::Tobs => Some(&mut temperature_c),
                        AwdbElement::Snwd => Some(&mut snow_depth_mm),
                        AwdbElement::Prec | AwdbElement::Wteq => None,
                    };
                    if let Some(target) = target {
                        target.push(TimedValue {
                            epoch_s: observation.utc_epoch_second,
                            value: observation.value_si,
                        });
                    }
                }
                AwdbRecord::Unavailable {
                    station_id: record_station,
                    element,
                    utc_epoch_second: Some(epoch_s),
                    reason,
                    ..
                } if record_station == station_id => {
                    let (native_start, native_end) = if *element == AwdbElement::Prec {
                        (epoch_s.saturating_sub(3_600), *epoch_s)
                    } else {
                        (*epoch_s, epoch_s.saturating_add(3_600))
                    };
                    let start_epoch_s = native_start.max(coverage_start_epoch_s);
                    let end_epoch_s = native_end.min(coverage_end_epoch_s);
                    if start_epoch_s < end_epoch_s {
                        unavailable.push(StationUnavailable {
                            element: *element,
                            start_epoch_s,
                            end_epoch_s,
                            reason: awdb_reason(*reason),
                            outcome: awdb_outcome(*reason),
                        });
                    }
                }
                _ => {}
            }
        }
        temperature_c.sort_by_key(|value| value.epoch_s);
        snow_depth_mm.sort_by_key(|value| value.epoch_s);
        let mut precipitation = increments
            .iter()
            .filter(|increment| increment.station_id == station_id)
            .map(|increment| {
                Ok(IntervalValue {
                    start_epoch_s: increment
                        .utc_epoch_second
                        .checked_sub(3_600)
                        .ok_or(EngineError::InvalidInterval)?,
                    end_epoch_s: increment.utc_epoch_second,
                    value: StationPrecipitation {
                        amount_mm: increment.amount_mm,
                        reset: increment.reset,
                    },
                })
            })
            .collect::<Result<Vec<_>, EngineError>>()?;
        precipitation.sort_by_key(|value| value.start_epoch_s);
        Ok(Self {
            station_id: station_id.to_owned(),
            temperature_c,
            precipitation,
            snow_depth_mm,
            unavailable,
        })
    }
}

fn awdb_reason(reason: AwdbUnavailableReason) -> ReasonCode {
    match reason {
        AwdbUnavailableReason::InvalidQualityControl => ReasonCode::InvalidQualityControl,
        AwdbUnavailableReason::ImplausibleValue => ReasonCode::ImplausibleValue,
        AwdbUnavailableReason::InvalidTime => ReasonCode::OutsideCoverage,
        AwdbUnavailableReason::MissingValue
        | AwdbUnavailableReason::Duplicate
        | AwdbUnavailableReason::InvalidUnit => ReasonCode::MissingSource,
    }
}

fn awdb_outcome(reason: AwdbUnavailableReason) -> SourceOutcome {
    match reason {
        AwdbUnavailableReason::InvalidQualityControl => SourceOutcome::InvalidQualityControl,
        AwdbUnavailableReason::ImplausibleValue => SourceOutcome::Implausible,
        AwdbUnavailableReason::InvalidTime => SourceOutcome::OutsideCoverage,
        AwdbUnavailableReason::MissingValue => SourceOutcome::Missing,
        AwdbUnavailableReason::Duplicate => SourceOutcome::Duplicate,
        AwdbUnavailableReason::InvalidUnit => SourceOutcome::InvalidUnit,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceMetadata {
    pub product: String,
    pub source_version: String,
    pub source_sha256: Sha256,
    pub normalized_sha256: Option<Sha256>,
    pub native_valid_from: UtcInstant,
    pub native_valid_to: UtcInstant,
    pub spatial_resolution_m: Option<f64>,
    pub temporal_resolution_s: u32,
    pub cache_object: Option<String>,
    pub source_url: Option<String>,
    pub limitations: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedProvenance {
    pub weather_build: String,
    pub hrrr: SourceMetadata,
    pub snodas: SourceMetadata,
    pub awdb: Option<SourceMetadata>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedWeatherFields {
    pub cells: BTreeMap<u64, GridCellWeather>,
    pub snodas_cells: BTreeMap<u64, DepthField>,
    pub stations: BTreeMap<u64, StationWeatherFields>,
    pub provenance: DecodedProvenance,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum EngineError {
    #[error("weather sample interval is invalid")]
    InvalidInterval,
    #[error("weather samples overlap or are not monotonic")]
    NonMonotonic,
    #[error("weather source alignment failed")]
    Alignment,
    #[error("weather value cannot be represented")]
    InvalidValue,
    #[error("weather provenance is invalid")]
    InvalidProvenance,
    #[error("weather station selection is inconsistent with decoded sources")]
    InvalidStationSelection,
}

pub fn build_from_decoded(
    generated_at: UtcInstant,
    track: &[TrackInterval],
    fields: &DecodedWeatherFields,
) -> Result<PrivateWeatherSnapshot, EngineError> {
    validate_epochs(track, fields)?;
    validate_provenance(&fields.provenance)?;
    validate_station_selections(track, fields)?;
    let track = split_precipitation_boundaries(track, fields)?;
    let mut samples = Vec::with_capacity(track.len());
    let mut precipitation_sources = Vec::with_capacity(track.len());
    let mut snow_depth = Vec::with_capacity(track.len());
    let mut layer_sources = Vec::new();
    let mut previous_end = None;
    for interval in &track {
        validate_track_interval(interval, previous_end)?;
        let midpoint = midpoint_epoch(interval.start_epoch_s, interval.end_epoch_s)?;
        let cell = fields.cells.get(&interval.hrrr_cell_id);
        let snodas_field = fields.snodas_cells.get(&interval.snodas_cell_id);
        let station = interval
            .station_key
            .and_then(|key| fields.stations.get(&key));
        let temperature = temperature_state(midpoint, interval, cell, station);
        let wind = wind_state(midpoint, interval, cell);
        let wind_chill = wind_chill_state(&temperature, &wind, interval);
        let (precipitation, hrrr_precipitation, awdb_precipitation) =
            precipitation_state(midpoint, interval, cell, station);
        let (snow, snodas, hrrr, snodas_age) =
            snow_state(midpoint, interval, snodas_field, cell, station);
        let sample = EngineSample {
            start_epoch_s: interval.start_epoch_s,
            end_epoch_s: interval.end_epoch_s,
            start_distance_m: interval.start_distance_m,
            end_distance_m: interval.end_distance_m,
            temperature_c: temperature,
            wind_kmh: wind,
            wind_chill_c: wind_chill,
            precipitation,
            snow_ground: snow,
            gap_before: interval.gap_before,
            filled: interval.filled,
            pass: interval.pass,
            cell_id: interval.hrrr_cell_id,
            snodas_cell_id: interval.snodas_cell_id,
        };
        append_private_sources(
            &mut layer_sources,
            PrivateSourceContext {
                interval,
                epoch_s: midpoint,
                cell,
                snodas_field,
                station,
                snodas_age,
                provenance: &fields.provenance,
            },
        )?;
        precipitation_sources.push(PrivatePrecipitationSegment {
            start_epoch_s: EpochSecond(interval.start_epoch_s),
            end_epoch_s: EpochSecond(interval.end_epoch_s),
            hrrr: hrrr_precipitation,
            awdb: awdb_precipitation,
        });
        snow_depth.push(PrivateSnowDepthSegment {
            start_epoch_s: EpochSecond(interval.start_epoch_s),
            end_epoch_s: EpochSecond(interval.end_epoch_s),
            snodas_depth_mm: outcome_decimal(snodas),
            hrrr_depth_mm: outcome_decimal(hrrr),
        });
        samples.push(sample);
        previous_end = Some(interval.end_epoch_s);
    }
    stabilize_snow(&mut samples);
    let mut owner = build_snapshot(generated_at, &samples)?;
    owner.sources = source_descriptions(&fields.provenance, &layer_sources)?;
    Ok(PrivateWeatherSnapshot {
        version: Version1,
        owner,
        precipitation_sources,
        snow_depth,
        provenance: PrivateSnapshotProvenance {
            weather_build: fields.provenance.weather_build.clone(),
            layer_sources,
            internal_errors: Vec::new(),
            user_identifier: None,
        },
    })
}

/// Rejects any track or source time outside the contract range before any arithmetic, so the
/// sums and differences below cannot overflow.
fn validate_epochs(
    track: &[TrackInterval],
    fields: &DecodedWeatherFields,
) -> Result<(), EngineError> {
    fn timed(samples: &[TimedValue]) -> bool {
        samples.iter().all(|sample| epoch_in_range(sample.epoch_s))
    }
    fn intervals<T>(values: &[IntervalValue<T>]) -> bool {
        values
            .iter()
            .all(|value| epoch_in_range(value.start_epoch_s) && epoch_in_range(value.end_epoch_s))
    }
    let track_valid = track.iter().all(|interval| {
        epoch_in_range(interval.start_epoch_s) && epoch_in_range(interval.end_epoch_s)
    });
    let cells_valid = fields.cells.values().all(|cell| {
        timed(&cell.temperature.samples)
            && timed(&cell.wind_u_mps)
            && timed(&cell.wind_v_mps)
            && intervals(&cell.precipitation)
            && timed(&cell.hrrr_snow_depth.samples)
    });
    let snodas_valid = fields
        .snodas_cells
        .values()
        .all(|field| timed(&field.samples));
    let stations_valid = fields.stations.values().all(|station| {
        timed(&station.temperature_c)
            && intervals(&station.precipitation)
            && timed(&station.snow_depth_mm)
            && station.unavailable.iter().all(|outcome| {
                epoch_in_range(outcome.start_epoch_s) && epoch_in_range(outcome.end_epoch_s)
            })
    });
    if track_valid && cells_valid && snodas_valid && stations_valid {
        Ok(())
    } else {
        Err(EngineError::InvalidInterval)
    }
}

fn midpoint_epoch(start_epoch_s: i64, end_epoch_s: i64) -> Result<i64, EngineError> {
    let start = i128::from(start_epoch_s);
    let midpoint = start + (i128::from(end_epoch_s) - start) / 2;
    i64::try_from(midpoint).map_err(|_| EngineError::InvalidInterval)
}

fn split_precipitation_boundaries(
    track: &[TrackInterval],
    fields: &DecodedWeatherFields,
) -> Result<Vec<TrackInterval>, EngineError> {
    let mut output = Vec::new();
    let mut previous_end = None;
    for interval in track {
        validate_track_interval(interval, previous_end)?;
        let mut boundaries = BTreeSet::from([interval.start_epoch_s, interval.end_epoch_s]);
        if let Some(cell) = fields.cells.get(&interval.hrrr_cell_id) {
            for source in &cell.precipitation {
                if interval.start_epoch_s < source.start_epoch_s
                    && source.start_epoch_s < interval.end_epoch_s
                {
                    boundaries.insert(source.start_epoch_s);
                }
                if interval.start_epoch_s < source.end_epoch_s
                    && source.end_epoch_s < interval.end_epoch_s
                {
                    boundaries.insert(source.end_epoch_s);
                }
            }
        }
        if let Some(station) = interval
            .station_key
            .and_then(|key| fields.stations.get(&key))
        {
            for source in &station.precipitation {
                if interval.start_epoch_s < source.start_epoch_s
                    && source.start_epoch_s < interval.end_epoch_s
                {
                    boundaries.insert(source.start_epoch_s);
                }
                if interval.start_epoch_s < source.end_epoch_s
                    && source.end_epoch_s < interval.end_epoch_s
                {
                    boundaries.insert(source.end_epoch_s);
                }
            }
            for unavailable in station
                .unavailable
                .iter()
                .filter(|outcome| outcome.element == AwdbElement::Prec)
            {
                if interval.start_epoch_s < unavailable.start_epoch_s
                    && unavailable.start_epoch_s < interval.end_epoch_s
                {
                    boundaries.insert(unavailable.start_epoch_s);
                }
                if interval.start_epoch_s < unavailable.end_epoch_s
                    && unavailable.end_epoch_s < interval.end_epoch_s
                {
                    boundaries.insert(unavailable.end_epoch_s);
                }
            }
        }
        let boundaries = boundaries.into_iter().collect::<Vec<_>>();
        let duration = interval
            .end_epoch_s
            .checked_sub(interval.start_epoch_s)
            .ok_or(EngineError::InvalidInterval)? as f64;
        for (index, pair) in boundaries.windows(2).enumerate() {
            let fraction = |epoch_s: i64| {
                (i128::from(epoch_s) - i128::from(interval.start_epoch_s)) as f64 / duration
            };
            let distance = |epoch_s: i64| {
                interval.start_distance_m
                    + (interval.end_distance_m - interval.start_distance_m) * fraction(epoch_s)
            };
            output.push(TrackInterval {
                start_epoch_s: pair[0],
                end_epoch_s: pair[1],
                start_distance_m: distance(pair[0]),
                end_distance_m: distance(pair[1]),
                gap_before: index == 0 && interval.gap_before,
                ..*interval
            });
        }
        previous_end = Some(interval.end_epoch_s);
    }
    Ok(output)
}

fn validate_station_selections(
    track: &[TrackInterval],
    fields: &DecodedWeatherFields,
) -> Result<(), EngineError> {
    for interval in track {
        let valid = match interval.station_selection {
            StationSelectionOutcome::NotAttempted => true,
            StationSelectionOutcome::Selected => {
                fields.provenance.awdb.is_some()
                    && interval
                        .station_key
                        .is_some_and(|key| fields.stations.contains_key(&key))
            }
            StationSelectionOutcome::NoStationInBounds => fields.provenance.awdb.is_some(),
        };
        if !valid {
            return Err(EngineError::InvalidStationSelection);
        }
    }
    Ok(())
}

fn validate_track_interval(
    interval: &TrackInterval,
    previous_end: Option<i64>,
) -> Result<(), EngineError> {
    if interval.start_epoch_s >= interval.end_epoch_s
        || !epoch_in_range(interval.start_epoch_s)
        || !epoch_in_range(interval.end_epoch_s)
    {
        return Err(EngineError::InvalidInterval);
    }
    let station_context_valid = match (
        interval.station_selection,
        interval.station_key,
        interval.station_distance_m,
        interval.station_elevation_mismatch_m,
    ) {
        (StationSelectionOutcome::NotAttempted, None, None, None)
        | (StationSelectionOutcome::NoStationInBounds, None, None, None) => true,
        (StationSelectionOutcome::Selected, Some(_), Some(distance), Some(mismatch)) => {
            distance.is_finite() && distance >= 0.0 && mismatch.is_finite()
        }
        _ => false,
    };
    if previous_end.is_some_and(|end| interval.start_epoch_s < end)
        || !interval.start_distance_m.is_finite()
        || !interval.end_distance_m.is_finite()
        || interval.start_distance_m > interval.end_distance_m
        || !interval.hrrr_cell_distance_m.is_finite()
        || interval.hrrr_cell_distance_m < 0.0
        || !interval.hrrr_elevation_mismatch_m.is_finite()
        || !interval.snodas_cell_distance_m.is_finite()
        || interval.snodas_cell_distance_m < 0.0
        || !station_context_valid
    {
        return Err(EngineError::NonMonotonic);
    }
    Ok(())
}

fn validate_provenance(provenance: &DecodedProvenance) -> Result<(), EngineError> {
    if provenance.weather_build.trim().is_empty() {
        return Err(EngineError::InvalidProvenance);
    }
    for source in [
        Some(&provenance.hrrr),
        Some(&provenance.snodas),
        provenance.awdb.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if source.product.trim().is_empty()
            || source.source_version.trim().is_empty()
            || source.native_valid_to <= source.native_valid_from
            || source.temporal_resolution_s == 0
            || source
                .spatial_resolution_m
                .is_some_and(|value| !value.is_finite() || value <= 0.0)
            || source
                .limitations
                .iter()
                .any(|value| value.trim().is_empty())
        {
            return Err(EngineError::InvalidProvenance);
        }
    }
    Ok(())
}

fn temperature_state(
    epoch_s: i64,
    interval: &TrackInterval,
    cell: Option<&GridCellWeather>,
    station: Option<&StationWeatherFields>,
) -> LayerState<Option<DecimalOne>> {
    let model = cell
        .ok_or(AlignmentError::OutsideCoverage)
        .and_then(|cell| hrrr_temperature(cell, epoch_s, interval));
    let observed = station.map_or(Err(AlignmentError::OutsideCoverage), |station| {
        interpolate_hourly(&station.temperature_c, epoch_s).and_then(|value| {
            adjusted_temperature(
                value,
                interval.station_elevation_mismatch_m.unwrap_or_default(),
            )
        })
    });
    let filled = interval.filled;
    let mut state = match (model, observed) {
        (Ok(model), Ok(observed)) => {
            let agree = confidence::temperatures_agree(model, observed);
            let mut reasons = vec![ReasonCode::DirectObservation, ReasonCode::InferredSource];
            reasons.push(if agree {
                ReasonCode::SourcesAgree
            } else {
                ReasonCode::SourcesDisagree
            });
            add_filled_reason(&mut reasons, filled);
            LayerState {
                value: DecimalOne::new(model).ok(),
                confidence: if filled || !agree {
                    Confidence::Low
                } else {
                    Confidence::Medium
                },
                reasons,
                provenance: provenance(&[WeatherSource::Hrrr, WeatherSource::Awdb], filled),
            }
        }
        (Ok(model), Err(_)) => modeled_temperature(model, interval),
        (Err(_), Ok(observed)) => {
            let mut reasons = vec![ReasonCode::DirectObservation, ReasonCode::InferredSource];
            add_filled_reason(&mut reasons, filled);
            LayerState {
                value: DecimalOne::new(observed).ok(),
                confidence: Confidence::Low,
                reasons,
                provenance: provenance(&[WeatherSource::Awdb], filled),
            }
        }
        (Err(model_error), Err(_)) => unknown_numeric(model_error, filled),
    };
    if let Some(reason) = station_unavailable_reason(station, epoch_s, &[AwdbElement::Tobs]) {
        add_station_issue(&mut state, reason);
    }
    apply_spatial_confidence(&mut state, interval);
    state
}

fn hrrr_temperature(
    cell: &GridCellWeather,
    epoch_s: i64,
    interval: &TrackInterval,
) -> Result<f64, AlignmentError> {
    let value = interpolate_hourly(&cell.temperature.samples, epoch_s)?;
    let value_c = match cell.temperature.unit {
        TemperatureUnit::Kelvin => value - 273.15,
        TemperatureUnit::Celsius => value,
    };
    adjusted_temperature(value_c, interval.hrrr_elevation_mismatch_m)
}

fn modeled_temperature(value: f64, interval: &TrackInterval) -> LayerState<Option<DecimalOne>> {
    let mismatch = interval.hrrr_elevation_mismatch_m.abs() > LOW_CONFIDENCE_ELEVATION_MISMATCH_M;
    let assessment = confidence::modeled_sources(1, true, interval.filled, mismatch);
    LayerState {
        value: DecimalOne::new(value).ok(),
        confidence: assessment.confidence,
        reasons: assessment.reasons,
        provenance: provenance(&[WeatherSource::Hrrr], interval.filled),
    }
}

fn adjusted_temperature(value: f64, mismatch_m: f64) -> Result<f64, AlignmentError> {
    adjust_temperature(value, mismatch_m)
        .map(|adjusted| adjusted.temperature_c)
        .map_err(|_| AlignmentError::NonFinite)
}

fn wind_state(
    epoch_s: i64,
    interval: &TrackInterval,
    cell: Option<&GridCellWeather>,
) -> LayerState<Option<DecimalOne>> {
    let filled = interval.filled;
    let value = cell
        .ok_or(AlignmentError::OutsideCoverage)
        .and_then(|cell| hrrr_wind(cell, epoch_s));
    let mut state = match value {
        Ok(value) if (0.0..=500.0).contains(&value) => {
            let assessment = confidence::modeled_sources(1, true, filled, false);
            LayerState {
                value: DecimalOne::new(value).ok(),
                confidence: assessment.confidence,
                reasons: assessment.reasons,
                provenance: provenance(&[WeatherSource::Hrrr], filled),
            }
        }
        Ok(_) => unknown_numeric(AlignmentError::NonFinite, filled),
        Err(error) => unknown_numeric(error, filled),
    };
    apply_spatial_confidence(&mut state, interval);
    state
}

fn hrrr_wind(cell: &GridCellWeather, epoch_s: i64) -> Result<f64, AlignmentError> {
    let u = interpolate_hourly(&cell.wind_u_mps, epoch_s)?;
    let v = interpolate_hourly(&cell.wind_v_mps, epoch_s)?;
    wind_speed_kmh(u, v)
}

fn wind_chill_state(
    temperature_state: &LayerState<Option<DecimalOne>>,
    wind_state: &LayerState<Option<DecimalOne>>,
    interval: &TrackInterval,
) -> LayerState<Option<DecimalOne>> {
    let filled = interval.filled;
    let mut sources = temperature_state.provenance.sources.clone();
    for source in &wind_state.provenance.sources {
        if !sources.contains(source) {
            sources.push(*source);
        }
    }
    let mut state = match (temperature_state.value, wind_state.value) {
        (Some(temperature), Some(wind)) => {
            match wind_chill::calculate(temperature.get(), wind.get()) {
                Ok(WindChill::Applicable(value)) => LayerState {
                    value: DecimalOne::new(value).ok(),
                    confidence: if filled {
                        Confidence::Low
                    } else {
                        lower_confidence(temperature_state.confidence, wind_state.confidence)
                    },
                    reasons: combined_reasons(vec![ReasonCode::ModeledSource], filled),
                    provenance: provenance(&sources, filled),
                },
                Ok(WindChill::NotApplicable { .. }) => LayerState {
                    value: None,
                    confidence: Confidence::Low,
                    reasons: combined_reasons(vec![ReasonCode::NotApplicable], filled),
                    provenance: provenance(&sources, filled),
                },
                Err(_) => unknown_numeric(AlignmentError::NonFinite, filled),
            }
        }
        _ => LayerState {
            value: None,
            confidence: Confidence::Unknown,
            reasons: combined_reasons(vec![ReasonCode::MissingSource], filled),
            provenance: provenance(&[], filled),
        },
    };
    if !state
        .provenance
        .evidence
        .contains(&EvidenceStatus::Inferred)
    {
        state.provenance.evidence.push(EvidenceStatus::Inferred);
    }
    apply_spatial_confidence(&mut state, interval);
    state
}

fn lower_confidence(left: Confidence, right: Confidence) -> Confidence {
    let rank = |value| match value {
        Confidence::Unknown => 0,
        Confidence::Low => 1,
        Confidence::Medium => 2,
        Confidence::High => 3,
    };
    if rank(left) <= rank(right) {
        left
    } else {
        right
    }
}

fn station_unavailable_reason(
    station: Option<&StationWeatherFields>,
    epoch_s: i64,
    elements: &[AwdbElement],
) -> Option<ReasonCode> {
    station.and_then(|station| {
        station
            .unavailable
            .iter()
            .find(|outcome| {
                elements.contains(&outcome.element)
                    && outcome.start_epoch_s <= epoch_s
                    && epoch_s < outcome.end_epoch_s
            })
            .map(|outcome| outcome.reason)
    })
}

fn add_station_issue<T>(state: &mut LayerState<T>, reason: ReasonCode) {
    if !state.reasons.contains(&reason) {
        state.reasons.push(reason);
    }
    state
        .provenance
        .sources
        .retain(|source| *source != WeatherSource::Awdb);
    state.provenance = provenance(&state.provenance.sources.clone(), state.provenance.filled);
    if state.confidence != Confidence::Unknown {
        state.confidence = Confidence::Low;
    }
}

fn precipitation_state(
    epoch_s: i64,
    interval: &TrackInterval,
    cell: Option<&GridCellWeather>,
    station: Option<&StationWeatherFields>,
) -> (
    LayerState<PrecipitationValue>,
    Option<PrecipitationValue>,
    Option<PrecipitationValue>,
) {
    let filled = interval.filled;
    let model = cell
        .ok_or(AlignmentError::OutsideCoverage)
        .and_then(|cell| hold_interval(&cell.precipitation, epoch_s))
        .map(|source| classify_model(source.amount_mm, source.flags));
    let observed = station.and_then(|station| {
        let increment = hold_interval(&station.precipitation, epoch_s).ok()?;
        let classified = interpolate_hourly(&station.temperature_c, epoch_s)
            .ok()
            .and_then(|temperature| {
                adjusted_temperature(
                    temperature,
                    interval.station_elevation_mismatch_m.unwrap_or_default(),
                )
                .ok()
            })
            .map_or(
                crate::precipitation::PrecipitationClassification {
                    amount_mm: Some(increment.amount_mm),
                    kind: PrecipitationKind::Unknown,
                    issue: Some(crate::precipitation::PrecipitationIssue::MissingType),
                },
                |temperature| classify_station_increment(increment.amount_mm, temperature),
            );
        Some((classified, increment.reset))
    });
    let hrrr_outcome = model.as_ref().ok().copied().map(precipitation_value);
    let awdb_outcome = observed
        .as_ref()
        .map(|(classified, _)| precipitation_value(*classified));
    let mut state = match (model, observed) {
        (Ok(model), Some((observed, reset)))
            if model.issue.is_none() && observed.issue.is_none() =>
        {
            let agree = model.kind == observed.kind;
            let mut reasons = vec![ReasonCode::DirectObservation, ReasonCode::InferredSource];
            reasons.push(if agree {
                ReasonCode::SourcesAgree
            } else {
                ReasonCode::SourcesDisagree
            });
            if reset {
                reasons.push(ReasonCode::CumulativeReset);
            }
            add_filled_reason(&mut reasons, filled);
            LayerState {
                value: PrecipitationValue {
                    amount_mm: combined_precipitation_amount(model, observed),
                    kind: reconcile_valid_categories(model.kind, observed.kind),
                },
                confidence: if filled || !agree {
                    Confidence::Low
                } else {
                    Confidence::Medium
                },
                reasons,
                provenance: provenance(&[WeatherSource::Hrrr, WeatherSource::Awdb], filled),
            }
        }
        (Ok(model), Some((observed, reset))) if model.issue.is_none() => {
            let mut state = modeled_precipitation(model, filled);
            if let Some(issue) = observed.issue {
                push_reason(&mut state.reasons, precipitation_issue_reason(issue));
            }
            if reset {
                push_reason(&mut state.reasons, ReasonCode::CumulativeReset);
            }
            state
        }
        (Ok(model), Some((observed, reset))) if observed.issue.is_none() => {
            let mut state = observed_precipitation(observed, reset, filled);
            if let Some(issue) = model.issue {
                push_reason(&mut state.reasons, precipitation_issue_reason(issue));
            }
            state
        }
        (Ok(model), Some((observed, reset))) => {
            let mut reasons = Vec::new();
            if let Some(issue) = model.issue {
                push_reason(&mut reasons, precipitation_issue_reason(issue));
            }
            if let Some(issue) = observed.issue {
                push_reason(&mut reasons, precipitation_issue_reason(issue));
            }
            if reset {
                push_reason(&mut reasons, ReasonCode::CumulativeReset);
            }
            add_filled_reason(&mut reasons, filled);
            LayerState {
                value: PrecipitationValue {
                    amount_mm: None,
                    kind: PrecipitationKind::Unknown,
                },
                confidence: Confidence::Unknown,
                reasons,
                provenance: provenance(&[], filled),
            }
        }
        (Ok(model), None) => modeled_precipitation(model, filled),
        (Err(error), Some((observed, reset))) if observed.issue.is_none() => {
            let mut state = observed_precipitation(observed, reset, filled);
            push_reason(&mut state.reasons, reason_for_alignment(error));
            state
        }
        (Err(error), Some((observed, reset))) => {
            let mut reasons = reasons_for_alignment(error, filled);
            if let Some(issue) = observed.issue {
                push_reason(&mut reasons, precipitation_issue_reason(issue));
            }
            if reset {
                push_reason(&mut reasons, ReasonCode::CumulativeReset);
            }
            LayerState {
                value: PrecipitationValue {
                    amount_mm: None,
                    kind: PrecipitationKind::Unknown,
                },
                confidence: Confidence::Unknown,
                reasons,
                provenance: provenance(&[], filled),
            }
        }
        (Err(error), None) => LayerState {
            value: PrecipitationValue {
                amount_mm: None,
                kind: PrecipitationKind::Unknown,
            },
            confidence: Confidence::Unknown,
            reasons: reasons_for_alignment(error, filled),
            provenance: provenance(&[], filled),
        },
    };
    if let Some(reason) = station_unavailable_reason(station, epoch_s, &[AwdbElement::Prec]) {
        add_station_issue(&mut state, reason);
    }
    apply_spatial_confidence(&mut state, interval);
    (state, hrrr_outcome, awdb_outcome)
}

fn precipitation_value(
    classified: crate::precipitation::PrecipitationClassification,
) -> PrecipitationValue {
    PrecipitationValue {
        amount_mm: classified
            .amount_mm
            .and_then(|value| DecimalOne::new(value).ok()),
        kind: classified.kind,
    }
}

fn combined_precipitation_amount(
    model: crate::precipitation::PrecipitationClassification,
    observed: crate::precipitation::PrecipitationClassification,
) -> Option<DecimalOne> {
    let model = model
        .amount_mm
        .and_then(|value| DecimalOne::new(value).ok());
    let observed = observed
        .amount_mm
        .and_then(|value| DecimalOne::new(value).ok());
    (model == observed).then_some(model).flatten()
}

fn observed_precipitation(
    classified: crate::precipitation::PrecipitationClassification,
    reset: bool,
    filled: bool,
) -> LayerState<PrecipitationValue> {
    let mut reasons = vec![ReasonCode::DirectObservation];
    if reset {
        reasons.push(ReasonCode::CumulativeReset);
    }
    add_filled_reason(&mut reasons, filled);
    LayerState {
        value: PrecipitationValue {
            amount_mm: classified
                .amount_mm
                .and_then(|value| DecimalOne::new(value).ok()),
            kind: classified.kind,
        },
        confidence: Confidence::Low,
        reasons,
        provenance: provenance(&[WeatherSource::Awdb], filled),
    }
}

fn precipitation_issue_reason(issue: crate::precipitation::PrecipitationIssue) -> ReasonCode {
    match issue {
        crate::precipitation::PrecipitationIssue::MissingType => ReasonCode::MissingSource,
        crate::precipitation::PrecipitationIssue::NonFinite
        | crate::precipitation::PrecipitationIssue::NegativeAmount
        | crate::precipitation::PrecipitationIssue::ImplausibleAmount => {
            ReasonCode::ImplausibleValue
        }
    }
}

fn push_reason(reasons: &mut Vec<ReasonCode>, reason: ReasonCode) {
    if !reasons.contains(&reason) {
        reasons.push(reason);
    }
}

fn modeled_precipitation(
    classified: crate::precipitation::PrecipitationClassification,
    filled: bool,
) -> LayerState<PrecipitationValue> {
    let mut reasons = vec![
        classified
            .issue
            .map_or(ReasonCode::ModeledSource, precipitation_issue_reason),
    ];
    add_filled_reason(&mut reasons, filled);
    LayerState {
        value: PrecipitationValue {
            amount_mm: classified
                .amount_mm
                .and_then(|value| DecimalOne::new(value).ok()),
            kind: classified.kind,
        },
        confidence: if classified.issue.is_some() {
            Confidence::Unknown
        } else {
            Confidence::Low
        },
        reasons,
        provenance: if classified.issue.is_some() {
            provenance(&[], filled)
        } else {
            provenance(&[WeatherSource::Hrrr], filled)
        },
    }
}

fn snow_state(
    epoch_s: i64,
    interval: &TrackInterval,
    snodas_field: Option<&DepthField>,
    cell: Option<&GridCellWeather>,
    station: Option<&StationWeatherFields>,
) -> (
    LayerState<SnowGround>,
    SnowDepthOutcome,
    SnowDepthOutcome,
    Option<u32>,
) {
    let filled = interval.filled;
    let snodas_result = snodas_field
        .ok_or(AlignmentError::OutsideCoverage)
        .and_then(|field| {
            hold_snodas_daily(&field.samples, epoch_s).map(|held| (held, field.unit))
        });
    let snodas_age = snodas_result
        .as_ref()
        .ok()
        .and_then(|(held, _)| u32::try_from(held.age_seconds).ok());
    let snodas = match snodas_result {
        Ok((held, unit)) => SnowDepthOutcome::Available(depth_mm(held.value, unit)),
        Err(error) => SnowDepthOutcome::Unavailable(reason_for_alignment(error)),
    };
    let hrrr = match cell
        .ok_or(AlignmentError::OutsideCoverage)
        .and_then(|cell| {
            interpolate_hourly(&cell.hrrr_snow_depth.samples, epoch_s)
                .map(|value| depth_mm(value, cell.hrrr_snow_depth.unit))
        }) {
        Ok(value) => SnowDepthOutcome::Available(value),
        Err(error) => SnowDepthOutcome::Unavailable(reason_for_alignment(error)),
    };
    let station_support = station.and_then(|station| {
        interpolate_hourly(&station.snow_depth_mm, epoch_s)
            .ok()
            .map(|depth| depth >= SNOW_GROUND_DEPTH_THRESHOLD_MM)
    });
    let mut inference = snow_ground::infer_outcomes(snodas, hrrr, station_support);
    if let Some(reason) =
        station_unavailable_reason(station, epoch_s, &[AwdbElement::Snwd, AwdbElement::Wteq])
        && !inference.reasons.contains(&reason)
    {
        inference.reasons.push(reason);
    }
    add_filled_reason(&mut inference.reasons, filled);
    let mut sources = Vec::new();
    if usable_snow_depth(snodas) {
        sources.push(WeatherSource::Snodas);
    }
    if usable_snow_depth(hrrr) {
        sources.push(WeatherSource::Hrrr);
    }
    if station_support.is_some() {
        sources.push(WeatherSource::Awdb);
    }
    let mut state = LayerState {
        value: inference.state,
        confidence: if inference.state == SnowGround::Unknown {
            Confidence::Unknown
        } else if filled {
            Confidence::Low
        } else {
            inference.confidence
        },
        reasons: inference.reasons,
        provenance: provenance(&sources, filled),
    };
    apply_spatial_confidence(&mut state, interval);
    (state, snodas, hrrr, snodas_age)
}

fn usable_snow_depth(outcome: SnowDepthOutcome) -> bool {
    matches!(
        outcome,
        SnowDepthOutcome::Available(value)
            if value.is_finite() && (0.0..=MAX_PLAUSIBLE_SNOW_DEPTH_MM).contains(&value)
    )
}

fn depth_mm(value: f64, unit: DepthUnit) -> f64 {
    match unit {
        DepthUnit::Metres => value * 1_000.0,
        DepthUnit::Millimetres => value,
    }
}

fn outcome_decimal(outcome: SnowDepthOutcome) -> Option<DecimalOne> {
    match outcome {
        SnowDepthOutcome::Available(value) => DecimalOne::new(value).ok(),
        SnowDepthOutcome::Unavailable(_) => None,
    }
}

fn provenance(sources: &[WeatherSource], filled: bool) -> LayerProvenance {
    let mut evidence = Vec::new();
    if sources
        .iter()
        .any(|source| matches!(source, WeatherSource::Hrrr | WeatherSource::Snodas))
    {
        evidence.push(EvidenceStatus::Modeled);
    }
    if sources.contains(&WeatherSource::Awdb) {
        evidence.push(EvidenceStatus::Observed);
        evidence.push(EvidenceStatus::Inferred);
    }
    LayerProvenance {
        sources: sources.to_vec(),
        evidence,
        modeled: sources
            .iter()
            .any(|source| matches!(source, WeatherSource::Hrrr | WeatherSource::Snodas)),
        filled,
    }
}

fn apply_spatial_confidence<T>(state: &mut LayerState<T>, interval: &TrackInterval) {
    let uses_hrrr = state.provenance.sources.contains(&WeatherSource::Hrrr);
    let uses_snodas = state.provenance.sources.contains(&WeatherSource::Snodas);
    let uses_station = state.provenance.sources.contains(&WeatherSource::Awdb);
    let distant = (uses_hrrr && interval.hrrr_cell_distance_m > DISTANT_SOURCE_M)
        || (uses_snodas && interval.snodas_cell_distance_m > DISTANT_SOURCE_M)
        || (uses_station
            && interval
                .station_distance_m
                .is_some_and(|distance| distance > DISTANT_SOURCE_M));
    let elevation_mismatch = (uses_hrrr
        && interval.hrrr_elevation_mismatch_m.abs() > LOW_CONFIDENCE_ELEVATION_MISMATCH_M)
        || (uses_station
            && interval
                .station_elevation_mismatch_m
                .is_some_and(|mismatch| mismatch.abs() > LOW_CONFIDENCE_ELEVATION_MISMATCH_M));
    if distant {
        push_reason(&mut state.reasons, ReasonCode::DistantSource);
    }
    if elevation_mismatch {
        push_reason(&mut state.reasons, ReasonCode::ElevationMismatch);
    }
    if (distant || elevation_mismatch) && state.confidence != Confidence::Unknown {
        state.confidence = Confidence::Low;
    }
}

fn unknown_numeric(error: AlignmentError, filled: bool) -> LayerState<Option<DecimalOne>> {
    LayerState {
        value: None,
        confidence: Confidence::Unknown,
        reasons: reasons_for_alignment(error, filled),
        provenance: provenance(&[], filled),
    }
}

fn reason_for_alignment(error: AlignmentError) -> ReasonCode {
    match error {
        AlignmentError::OutsideCoverage => ReasonCode::OutsideCoverage,
        AlignmentError::StaleSource => ReasonCode::StaleSource,
        AlignmentError::NonFinite => ReasonCode::ImplausibleValue,
        AlignmentError::NonMonotonicTime
        | AlignmentError::MissingInterval
        | AlignmentError::InvalidInterval => ReasonCode::MissingSource,
    }
}

fn reasons_for_alignment(error: AlignmentError, filled: bool) -> Vec<ReasonCode> {
    combined_reasons(vec![reason_for_alignment(error)], filled)
}

fn combined_reasons(mut reasons: Vec<ReasonCode>, filled: bool) -> Vec<ReasonCode> {
    add_filled_reason(&mut reasons, filled);
    reasons
}

fn add_filled_reason(reasons: &mut Vec<ReasonCode>, filled: bool) {
    if filled && !reasons.contains(&ReasonCode::FilledInterval) {
        reasons.push(ReasonCode::FilledInterval);
    }
}

fn stabilize_snow(samples: &mut [EngineSample]) {
    let mut snow = samples
        .iter()
        .map(|sample| BandSample {
            start_epoch_s: sample.start_epoch_s,
            end_epoch_s: sample.end_epoch_s,
            start_distance_m: sample.start_distance_m,
            end_distance_m: sample.end_distance_m,
            band: (sample.snow_ground.value != SnowGround::Unknown)
                .then_some(sample.snow_ground.value),
            confidence: sample.snow_ground.confidence,
            reasons: sample.snow_ground.reasons.clone(),
            provenance: provenance_names(&sample.snow_ground.provenance),
            cell_id: sample.snodas_cell_id,
            pass: sample.pass,
            gap_before: sample.gap_before,
            filled: sample.filled,
        })
        .collect::<Vec<_>>();
    stabilize_snow_samples(&mut snow);
    for (sample, band) in samples.iter_mut().zip(snow) {
        sample.snow_ground.value = band.band.unwrap_or(SnowGround::Unknown);
        sample.snow_ground.confidence = band.confidence;
        sample.snow_ground.reasons = band.reasons;
    }
}

fn provenance_names(provenance: &LayerProvenance) -> Vec<String> {
    provenance
        .sources
        .iter()
        .map(|source| format!("{source:?}"))
        .collect()
}

pub fn build_snapshot(
    generated_at: UtcInstant,
    samples: &[EngineSample],
) -> Result<OwnerWeatherSnapshot, EngineError> {
    validate_samples(samples)?;
    let temperature_c = build_numeric_layer(
        samples,
        |sample| &sample.temperature_c,
        TEMPERATURE_DISPLAY_BAND_C,
    );
    let wind_kmh = build_numeric_layer(samples, |sample| &sample.wind_kmh, WIND_DISPLAY_BAND_KMH);
    let wind_chill_c = build_numeric_layer(
        samples,
        |sample| &sample.wind_chill_c,
        TEMPERATURE_DISPLAY_BAND_C,
    );
    let precipitation = build_layer(samples, |sample| &sample.precipitation);
    let snow_ground = build_layer(samples, |sample| &sample.snow_ground);
    let suggestions = suggestion::surface_snow(&snow_ground);
    let source_summary = BTreeMap::from([
        (
            WeatherSource::Hrrr,
            SourceSummary {
                available: samples.iter().any(|sample| {
                    (sample.temperature_c.value.is_some()
                        && sample
                            .temperature_c
                            .provenance
                            .sources
                            .contains(&WeatherSource::Hrrr))
                        || (sample.wind_kmh.value.is_some()
                            && sample
                                .wind_kmh
                                .provenance
                                .sources
                                .contains(&WeatherSource::Hrrr))
                        || (sample.precipitation.value.kind != PrecipitationKind::Unknown
                            && sample
                                .precipitation
                                .provenance
                                .sources
                                .contains(&WeatherSource::Hrrr))
                        || sample
                            .snow_ground
                            .provenance
                            .sources
                            .contains(&WeatherSource::Hrrr)
                }),
                modeled: true,
            },
        ),
        (
            WeatherSource::Snodas,
            SourceSummary {
                available: samples.iter().any(|sample| {
                    sample
                        .snow_ground
                        .provenance
                        .sources
                        .contains(&WeatherSource::Snodas)
                }),
                modeled: true,
            },
        ),
        (
            WeatherSource::Awdb,
            SourceSummary {
                available: samples.iter().any(|sample| {
                    sample
                        .temperature_c
                        .provenance
                        .sources
                        .contains(&WeatherSource::Awdb)
                        || sample
                            .precipitation
                            .provenance
                            .sources
                            .contains(&WeatherSource::Awdb)
                        || sample
                            .snow_ground
                            .provenance
                            .sources
                            .contains(&WeatherSource::Awdb)
                }),
                modeled: false,
            },
        ),
    ]);
    Ok(OwnerWeatherSnapshot {
        version: Version1,
        generated_at,
        layers: WeatherLayers {
            temperature_c,
            wind_kmh,
            wind_chill_c,
            precipitation,
            snow_ground,
        },
        suggestions,
        source_summary,
        sources: Vec::new(),
    })
}

fn validate_samples(samples: &[EngineSample]) -> Result<(), EngineError> {
    let mut previous_end = None;
    for sample in samples {
        if sample.start_epoch_s >= sample.end_epoch_s {
            return Err(EngineError::InvalidInterval);
        }
        if previous_end.is_some_and(|end| sample.start_epoch_s < end) {
            return Err(EngineError::NonMonotonic);
        }
        previous_end = Some(sample.end_epoch_s);
    }
    Ok(())
}

fn build_numeric_layer(
    samples: &[EngineSample],
    get: impl Fn(&EngineSample) -> &LayerState<Option<DecimalOne>>,
    band_width: f64,
) -> Vec<LayerSegment<Option<NumericRange>>> {
    let mut bands = samples
        .iter()
        .map(|sample| {
            let state = get(sample);
            BandSample {
                start_epoch_s: sample.start_epoch_s,
                end_epoch_s: sample.end_epoch_s,
                start_distance_m: sample.start_distance_m,
                end_distance_m: sample.end_distance_m,
                band: state
                    .value
                    .map(|value| (value.get() / band_width).floor() as i16),
                confidence: state.confidence,
                reasons: state.reasons.clone(),
                provenance: provenance_names(&state.provenance),
                cell_id: sample.cell_id,
                pass: sample.pass,
                gap_before: sample.gap_before,
                filled: sample.filled,
            }
        })
        .collect::<Vec<_>>();
    merge_short_excursions(&mut bands);
    let mut segments: Vec<(i16, LayerSegment<Option<NumericRange>>, u16)> = Vec::new();
    for ((sample, band), state) in samples.iter().zip(bands).zip(samples.iter().map(&get)) {
        let range = state.value.map(|value| NumericRange {
            minimum: value,
            maximum: value,
        });
        let can_extend = segments
            .last()
            .is_some_and(|(existing_band, segment, pass)| {
                band.band == Some(*existing_band)
                    && !sample.gap_before
                    && segment.end_epoch_s.0 == sample.start_epoch_s
                    && *pass == sample.pass
                    && segment.confidence == state.confidence
                    && segment.reasons == state.reasons
                    && segment.provenance == state.provenance
            });
        if can_extend {
            let (_, segment, _) = segments.last_mut().expect("checked non-empty");
            segment.end_epoch_s = EpochSecond(sample.end_epoch_s);
            if let (Some(existing), Some(value)) = (&mut segment.value, state.value) {
                if value < existing.minimum {
                    existing.minimum = value;
                }
                if value > existing.maximum {
                    existing.maximum = value;
                }
            }
        } else {
            segments.push((
                band.band.unwrap_or(i16::MIN),
                LayerSegment {
                    start_epoch_s: EpochSecond(sample.start_epoch_s),
                    end_epoch_s: EpochSecond(sample.end_epoch_s),
                    value: range,
                    confidence: state.confidence,
                    reasons: state.reasons.clone(),
                    provenance: state.provenance.clone(),
                },
                sample.pass,
            ));
        }
    }
    segments
        .into_iter()
        .map(|(_, segment, _)| segment)
        .collect()
}

fn build_layer<T: Clone + PartialEq>(
    samples: &[EngineSample],
    get: impl Fn(&EngineSample) -> &LayerState<T>,
) -> Vec<LayerSegment<T>> {
    let mut segments: Vec<LayerSegment<T>> = Vec::new();
    let mut previous_end = None;
    let mut previous_pass = None;
    for sample in samples {
        let state = get(sample);
        let can_extend = segments.last().is_some_and(|segment| {
            !sample.gap_before
                && previous_end == Some(sample.start_epoch_s)
                && previous_pass == Some(sample.pass)
                && segment.value == state.value
                && segment.confidence == state.confidence
                && segment.reasons == state.reasons
                && segment.provenance == state.provenance
        });
        if can_extend {
            if let Some(segment) = segments.last_mut() {
                segment.end_epoch_s = EpochSecond(sample.end_epoch_s);
            }
        } else {
            segments.push(LayerSegment {
                start_epoch_s: EpochSecond(sample.start_epoch_s),
                end_epoch_s: EpochSecond(sample.end_epoch_s),
                value: state.value.clone(),
                confidence: state.confidence,
                reasons: state.reasons.clone(),
                provenance: state.provenance.clone(),
            });
        }
        previous_end = Some(sample.end_epoch_s);
        previous_pass = Some(sample.pass);
    }
    segments
}

fn source_descriptions(
    provenance: &DecodedProvenance,
    layer_sources: &[PrivateLayerSource],
) -> Result<Vec<SourceDescription>, EngineError> {
    let sources = [
        (WeatherSource::Hrrr, Some(&provenance.hrrr)),
        (WeatherSource::Snodas, Some(&provenance.snodas)),
        (WeatherSource::Awdb, provenance.awdb.as_ref()),
    ];
    sources
        .into_iter()
        .filter_map(|(source, metadata)| {
            let metadata = metadata?;
            let matching = layer_sources
                .iter()
                .filter(|layer| layer.source == source)
                .collect::<Vec<_>>();
            (!matching.is_empty()).then_some((source, metadata, matching))
        })
        .map(|(source, metadata, matching)| {
            let mut interpolation = Vec::new();
            let mut evidence = Vec::new();
            for layer in &matching {
                if !interpolation.contains(&layer.alignment) {
                    interpolation.push(layer.alignment);
                }
                for status in &layer.evidence {
                    if !evidence.contains(status) {
                        evidence.push(*status);
                    }
                }
            }
            if evidence.is_empty() {
                evidence.push(
                    if matches!(source, WeatherSource::Hrrr | WeatherSource::Snodas) {
                        EvidenceStatus::Modeled
                    } else {
                        EvidenceStatus::Observed
                    },
                );
            }
            let source_age_s = matching.iter().filter_map(|layer| layer.source_age_s).max();
            let spatial_resolution_m = metadata
                .spatial_resolution_m
                .map(DecimalOne::new)
                .transpose()
                .map_err(|_| EngineError::InvalidProvenance)?;
            let (product, source_version, limitations) = public_source_fields(source);
            Ok(SourceDescription {
                source,
                product,
                source_version,
                evidence,
                modeled: matches!(source, WeatherSource::Hrrr | WeatherSource::Snodas),
                native_valid_from: metadata.native_valid_from.clone(),
                native_valid_to: metadata.native_valid_to.clone(),
                spatial_resolution_m,
                temporal_resolution_s: metadata.temporal_resolution_s,
                source_age_s,
                interpolation,
                limitations,
            })
        })
        .collect()
}

fn public_source_fields(
    source: WeatherSource,
) -> (
    PublicWeatherProduct,
    PublicSourceVersion,
    Vec<SourceLimitation>,
) {
    match source {
        WeatherSource::Hrrr => (
            PublicWeatherProduct::Hrrr,
            PublicSourceVersion::HrrrOperational,
            vec![SourceLimitation::ModeledEstimate],
        ),
        WeatherSource::Snodas => (
            PublicWeatherProduct::SnodasG02158,
            PublicSourceVersion::G02158V1,
            vec![
                SourceLimitation::ModeledEstimate,
                SourceLimitation::DailySnowAnalysis,
            ],
        ),
        WeatherSource::Awdb => (
            PublicWeatherProduct::Awdb,
            PublicSourceVersion::AwdbV1,
            vec![SourceLimitation::StationCoverageVaries],
        ),
    }
}

struct PrivateSourceContext<'a> {
    interval: &'a TrackInterval,
    epoch_s: i64,
    cell: Option<&'a GridCellWeather>,
    snodas_field: Option<&'a DepthField>,
    station: Option<&'a StationWeatherFields>,
    snodas_age: Option<u32>,
    provenance: &'a DecodedProvenance,
}

fn append_private_sources(
    output: &mut Vec<PrivateLayerSource>,
    context: PrivateSourceContext<'_>,
) -> Result<(), EngineError> {
    let PrivateSourceContext {
        interval,
        epoch_s,
        cell,
        snodas_field,
        station,
        snodas_age,
        provenance,
    } = context;
    for kind in [
        WeatherLayerKind::Temperature,
        WeatherLayerKind::Wind,
        WeatherLayerKind::WindChill,
        WeatherLayerKind::Precipitation,
        WeatherLayerKind::SnowGround,
    ] {
        let awdb_attempted = provenance.awdb.is_some()
            && interval.station_selection != StationSelectionOutcome::NotAttempted;
        for source in expected_sources(kind, awdb_attempted) {
            let metadata = match source {
                WeatherSource::Hrrr => &provenance.hrrr,
                WeatherSource::Snodas => &provenance.snodas,
                WeatherSource::Awdb => provenance
                    .awdb
                    .as_ref()
                    .ok_or(EngineError::InvalidProvenance)?,
            };
            let is_station = source == WeatherSource::Awdb;
            let alignment = source_alignment(kind, source);
            let (distance_m, elevation_mismatch_m, grid_cell) = match source {
                WeatherSource::Hrrr => (
                    Some(interval.hrrr_cell_distance_m),
                    Some(interval.hrrr_elevation_mismatch_m),
                    Some(format!("CELL_{}", interval.hrrr_cell_id)),
                ),
                WeatherSource::Snodas => (
                    Some(interval.snodas_cell_distance_m),
                    None,
                    Some(format!("CELL_{}", interval.snodas_cell_id)),
                ),
                WeatherSource::Awdb => (
                    interval.station_distance_m,
                    interval.station_elevation_mismatch_m,
                    None,
                ),
            };
            let lapse_adjusted = kind == WeatherLayerKind::Temperature
                || (kind == WeatherLayerKind::Precipitation && is_station);
            let station_issues = station_outcomes(kind, source, station, epoch_s);
            let outcomes = if station_issues.is_empty() {
                vec![source_outcome(
                    kind,
                    source,
                    epoch_s,
                    interval,
                    cell,
                    snodas_field,
                    station,
                )]
            } else {
                station_issues
            };
            let evidence = source_evidence(kind, source);
            let source_age_s = source_age(
                kind,
                source,
                epoch_s,
                cell,
                snodas_field,
                station,
                snodas_age,
            );
            output.push(PrivateLayerSource {
                layer: kind,
                start_epoch_s: EpochSecond(interval.start_epoch_s),
                end_epoch_s: EpochSecond(interval.end_epoch_s),
                source,
                product: metadata.product.clone(),
                source_version: metadata.source_version.clone(),
                source_sha256: metadata.source_sha256.clone(),
                normalized_sha256: metadata.normalized_sha256.clone(),
                native_valid_from: metadata.native_valid_from.clone(),
                native_valid_to: metadata.native_valid_to.clone(),
                spatial_resolution_m: metadata
                    .spatial_resolution_m
                    .and_then(|value| DecimalOne::new(value).ok()),
                temporal_resolution_s: metadata.temporal_resolution_s,
                alignment,
                evidence,
                source_age_s,
                lapse_adjustment_c: lapse_adjusted
                    .then(|| {
                        elevation_mismatch_m.and_then(|mismatch| {
                            adjust_temperature(0.0, mismatch)
                                .ok()
                                .and_then(|value| DecimalOne::new(value.correction_c).ok())
                        })
                    })
                    .flatten(),
                grid_cell,
                station_id: is_station
                    .then(|| station.map(|value| value.station_id.clone()))
                    .flatten(),
                distance_m: distance_m.and_then(|value| DecimalOne::new(value).ok()),
                elevation_mismatch_m: elevation_mismatch_m
                    .and_then(|value| DecimalOne::new(value).ok()),
                cache_object: metadata.cache_object.clone(),
                source_url: metadata.source_url.clone(),
                missing: !outcomes.contains(&SourceOutcome::Used),
                implausible: outcomes.contains(&SourceOutcome::Implausible),
                outcomes,
            });
        }
    }
    Ok(())
}

fn expected_sources(kind: WeatherLayerKind, awdb_attempted: bool) -> Vec<WeatherSource> {
    let mut sources = match kind {
        WeatherLayerKind::Temperature
        | WeatherLayerKind::Wind
        | WeatherLayerKind::WindChill
        | WeatherLayerKind::Precipitation => vec![WeatherSource::Hrrr],
        WeatherLayerKind::SnowGround => vec![WeatherSource::Hrrr, WeatherSource::Snodas],
    };
    if awdb_attempted
        && matches!(
            kind,
            WeatherLayerKind::Temperature
                | WeatherLayerKind::WindChill
                | WeatherLayerKind::Precipitation
                | WeatherLayerKind::SnowGround
        )
    {
        sources.push(WeatherSource::Awdb);
    }
    sources
}

fn source_alignment(kind: WeatherLayerKind, source: WeatherSource) -> AlignmentMethod {
    match (kind, source) {
        (WeatherLayerKind::WindChill, _) => AlignmentMethod::Derived,
        (WeatherLayerKind::Precipitation, WeatherSource::Hrrr) => AlignmentMethod::IntervalHold,
        (WeatherLayerKind::Precipitation, WeatherSource::Awdb) => {
            AlignmentMethod::CumulativeDifference
        }
        (WeatherLayerKind::SnowGround, WeatherSource::Snodas) => AlignmentMethod::DailyHold,
        (_, WeatherSource::Awdb) => AlignmentMethod::LinearHourly,
        _ => AlignmentMethod::LinearHourly,
    }
}

fn source_evidence(kind: WeatherLayerKind, source: WeatherSource) -> Vec<EvidenceStatus> {
    match source {
        WeatherSource::Hrrr | WeatherSource::Snodas => {
            if kind == WeatherLayerKind::WindChill {
                vec![EvidenceStatus::Modeled, EvidenceStatus::Inferred]
            } else {
                vec![EvidenceStatus::Modeled]
            }
        }
        WeatherSource::Awdb => vec![EvidenceStatus::Observed, EvidenceStatus::Inferred],
    }
}

fn station_outcomes(
    kind: WeatherLayerKind,
    source: WeatherSource,
    station: Option<&StationWeatherFields>,
    epoch_s: i64,
) -> Vec<SourceOutcome> {
    if source != WeatherSource::Awdb {
        return Vec::new();
    }
    station
        .into_iter()
        .flat_map(|station| &station.unavailable)
        .filter(|outcome| {
            station_element_matches(kind, outcome.element)
                && outcome.start_epoch_s <= epoch_s
                && epoch_s < outcome.end_epoch_s
        })
        .map(|outcome| outcome.outcome)
        .collect()
}

fn station_element_matches(kind: WeatherLayerKind, element: AwdbElement) -> bool {
    match kind {
        WeatherLayerKind::Temperature | WeatherLayerKind::WindChill => element == AwdbElement::Tobs,
        WeatherLayerKind::Precipitation => element == AwdbElement::Prec,
        WeatherLayerKind::SnowGround => matches!(element, AwdbElement::Snwd | AwdbElement::Wteq),
        WeatherLayerKind::Wind => false,
    }
}

fn source_outcome(
    kind: WeatherLayerKind,
    source: WeatherSource,
    epoch_s: i64,
    interval: &TrackInterval,
    cell: Option<&GridCellWeather>,
    snodas_field: Option<&DepthField>,
    station: Option<&StationWeatherFields>,
) -> SourceOutcome {
    let result = match source {
        WeatherSource::Hrrr => hrrr_source_result(kind, epoch_s, interval, cell),
        WeatherSource::Snodas => snodas_source_result(epoch_s, snodas_field),
        WeatherSource::Awdb => awdb_source_result(kind, epoch_s, interval, station),
    };
    match result {
        Ok(()) => SourceOutcome::Used,
        Err(error) => alignment_outcome(error),
    }
}

fn hrrr_source_result(
    kind: WeatherLayerKind,
    epoch_s: i64,
    interval: &TrackInterval,
    cell: Option<&GridCellWeather>,
) -> Result<(), AlignmentError> {
    let cell = cell.ok_or(AlignmentError::OutsideCoverage)?;
    match kind {
        WeatherLayerKind::Temperature => hrrr_temperature(cell, epoch_s, interval).map(|_| ()),
        WeatherLayerKind::Wind => hrrr_wind(cell, epoch_s).and_then(|value| {
            if (0.0..=500.0).contains(&value) {
                Ok(())
            } else {
                Err(AlignmentError::NonFinite)
            }
        }),
        WeatherLayerKind::WindChill => {
            let temperature = hrrr_temperature(cell, epoch_s, interval)?;
            let wind = hrrr_wind(cell, epoch_s)?;
            if !(0.0..=500.0).contains(&wind) {
                return Err(AlignmentError::NonFinite);
            }
            wind_chill::calculate(temperature, wind)
                .map(|_| ())
                .map_err(|_| AlignmentError::NonFinite)
        }
        WeatherLayerKind::Precipitation => {
            let source = hold_interval(&cell.precipitation, epoch_s)?;
            let classified = classify_model(source.amount_mm, source.flags);
            classified.issue.map_or(Ok(()), |issue| match issue {
                crate::precipitation::PrecipitationIssue::MissingType => {
                    Err(AlignmentError::MissingInterval)
                }
                _ => Err(AlignmentError::NonFinite),
            })
        }
        WeatherLayerKind::SnowGround => {
            let value = interpolate_hourly(&cell.hrrr_snow_depth.samples, epoch_s)?;
            let depth = depth_mm(value, cell.hrrr_snow_depth.unit);
            if depth.is_finite() && (0.0..=MAX_PLAUSIBLE_SNOW_DEPTH_MM).contains(&depth) {
                Ok(())
            } else {
                Err(AlignmentError::NonFinite)
            }
        }
    }
}

fn snodas_source_result(
    epoch_s: i64,
    snodas_field: Option<&DepthField>,
) -> Result<(), AlignmentError> {
    let field = snodas_field.ok_or(AlignmentError::OutsideCoverage)?;
    let held = hold_snodas_daily(&field.samples, epoch_s)?;
    let depth = depth_mm(held.value, field.unit);
    if depth.is_finite() && (0.0..=MAX_PLAUSIBLE_SNOW_DEPTH_MM).contains(&depth) {
        Ok(())
    } else {
        Err(AlignmentError::NonFinite)
    }
}

fn awdb_source_result(
    kind: WeatherLayerKind,
    epoch_s: i64,
    interval: &TrackInterval,
    station: Option<&StationWeatherFields>,
) -> Result<(), AlignmentError> {
    let station = station.ok_or(AlignmentError::OutsideCoverage)?;
    match kind {
        WeatherLayerKind::Temperature | WeatherLayerKind::WindChill => {
            let value = interpolate_hourly(&station.temperature_c, epoch_s)?;
            adjusted_temperature(
                value,
                interval.station_elevation_mismatch_m.unwrap_or_default(),
            )
            .map(|_| ())
        }
        WeatherLayerKind::Precipitation => {
            hold_interval(&station.precipitation, epoch_s)?;
            let value = interpolate_hourly(&station.temperature_c, epoch_s)?;
            adjusted_temperature(
                value,
                interval.station_elevation_mismatch_m.unwrap_or_default(),
            )
            .map(|_| ())
        }
        WeatherLayerKind::SnowGround => {
            let depth = interpolate_hourly(&station.snow_depth_mm, epoch_s)?;
            if depth.is_finite() && (0.0..=MAX_PLAUSIBLE_SNOW_DEPTH_MM).contains(&depth) {
                Ok(())
            } else {
                Err(AlignmentError::NonFinite)
            }
        }
        WeatherLayerKind::Wind => Err(AlignmentError::OutsideCoverage),
    }
}

fn alignment_outcome(error: AlignmentError) -> SourceOutcome {
    match error {
        AlignmentError::OutsideCoverage => SourceOutcome::OutsideCoverage,
        AlignmentError::StaleSource => SourceOutcome::Stale,
        AlignmentError::NonFinite => SourceOutcome::Implausible,
        AlignmentError::NonMonotonicTime
        | AlignmentError::MissingInterval
        | AlignmentError::InvalidInterval => SourceOutcome::Missing,
    }
}

fn source_age(
    kind: WeatherLayerKind,
    source: WeatherSource,
    epoch_s: i64,
    cell: Option<&GridCellWeather>,
    snodas_field: Option<&DepthField>,
    station: Option<&StationWeatherFields>,
    snodas_age: Option<u32>,
) -> Option<u32> {
    match source {
        WeatherSource::Snodas => {
            snodas_age.or_else(|| snodas_field.and_then(|field| timed_age(&field.samples, epoch_s)))
        }
        WeatherSource::Hrrr => cell.and_then(|cell| match kind {
            WeatherLayerKind::Temperature => timed_age(&cell.temperature.samples, epoch_s),
            WeatherLayerKind::Wind => max_age(
                timed_age(&cell.wind_u_mps, epoch_s),
                timed_age(&cell.wind_v_mps, epoch_s),
            ),
            WeatherLayerKind::WindChill => max_age(
                timed_age(&cell.temperature.samples, epoch_s),
                max_age(
                    timed_age(&cell.wind_u_mps, epoch_s),
                    timed_age(&cell.wind_v_mps, epoch_s),
                ),
            ),
            WeatherLayerKind::Precipitation => interval_age(&cell.precipitation, epoch_s),
            WeatherLayerKind::SnowGround => timed_age(&cell.hrrr_snow_depth.samples, epoch_s),
        }),
        WeatherSource::Awdb => station.and_then(|station| {
            let age = match kind {
                WeatherLayerKind::Temperature | WeatherLayerKind::WindChill => {
                    timed_age(&station.temperature_c, epoch_s)
                }
                WeatherLayerKind::Precipitation => max_age(
                    interval_age(&station.precipitation, epoch_s),
                    timed_age(&station.temperature_c, epoch_s),
                ),
                WeatherLayerKind::SnowGround => timed_age(&station.snow_depth_mm, epoch_s),
                WeatherLayerKind::Wind => None,
            };
            age.or_else(|| {
                station
                    .unavailable
                    .iter()
                    .filter(|outcome| {
                        outcome.start_epoch_s <= epoch_s
                            && epoch_s < outcome.end_epoch_s
                            && station_element_matches(kind, outcome.element)
                    })
                    .filter_map(|outcome| age_seconds(epoch_s, outcome.start_epoch_s))
                    .max()
            })
        }),
    }
}

fn timed_age(samples: &[TimedValue], epoch_s: i64) -> Option<u32> {
    samples
        .iter()
        .filter(|sample| sample.epoch_s <= epoch_s)
        .map(|sample| sample.epoch_s)
        .max()
        .and_then(|native| age_seconds(epoch_s, native))
}

fn interval_age<T>(samples: &[IntervalValue<T>], epoch_s: i64) -> Option<u32> {
    samples
        .iter()
        .find(|sample| sample.start_epoch_s <= epoch_s && epoch_s < sample.end_epoch_s)
        .and_then(|sample| age_seconds(epoch_s, sample.start_epoch_s))
}

fn age_seconds(epoch_s: i64, native_epoch_s: i64) -> Option<u32> {
    epoch_s
        .checked_sub(native_epoch_s)
        .and_then(|age| u32::try_from(age).ok())
}

fn max_age(left: Option<u32>, right: Option<u32>) -> Option<u32> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}
