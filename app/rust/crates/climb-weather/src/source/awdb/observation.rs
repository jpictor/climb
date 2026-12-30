use super::{
    AmbiguousHour, ProviderTimeZone,
    catalog::{parse_element, provider_timezone},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use thiserror::Error;

const MAX_CHUNK_BYTES: usize = 8 * 1024 * 1024;
const MAX_OBSERVATIONS: usize = 100_000;
const MILLIMETRES_PER_INCH: f64 = 25.4;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AwdbElement {
    Tobs,
    Prec,
    Snwd,
    Wteq,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AwdbObservation {
    pub station_id: String,
    pub element: AwdbElement,
    pub utc_epoch_second: i64,
    pub value_si: f64,
    pub provider_qc: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AwdbUnavailableReason {
    MissingValue,
    InvalidQualityControl,
    Duplicate,
    InvalidTime,
    InvalidUnit,
    ImplausibleValue,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AwdbRecord {
    Available {
        observation: AwdbObservation,
    },
    Unavailable {
        station_id: String,
        element: AwdbElement,
        local_time: String,
        utc_epoch_second: Option<i64>,
        reason: AwdbUnavailableReason,
        provider_qc: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AwdbChunk {
    pub records: Vec<AwdbRecord>,
}

impl AwdbChunk {
    pub fn available(&self) -> impl Iterator<Item = &AwdbObservation> {
        self.records.iter().filter_map(|record| match record {
            AwdbRecord::Available { observation } => Some(observation),
            AwdbRecord::Unavailable { .. } => None,
        })
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrecipitationIncrement {
    pub station_id: String,
    pub utc_epoch_second: i64,
    pub amount_mm: f64,
    pub reset: bool,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum AwdbError {
    #[error("AWDB document exceeds its size or item bound")]
    SizeLimit,
    #[error("AWDB JSON is malformed or has unknown fields")]
    InvalidJson,
    #[error("AWDB station metadata is invalid")]
    InvalidStation,
    #[error("AWDB provider timezone is invalid")]
    InvalidTimeZone,
    #[error("AWDB local observation time is invalid")]
    InvalidTime,
    #[error("AWDB local observation time is ambiguous without a fold")]
    AmbiguousTime,
    #[error("AWDB local observation time does not exist")]
    NonexistentTime,
    #[error("AWDB provider quality-control flag rejects the value")]
    InvalidQualityControl,
    #[error("AWDB observation value is missing")]
    MissingValue,
    #[error("AWDB observation unit is invalid for its element")]
    InvalidUnit,
    #[error("AWDB observation value is physically implausible")]
    ImplausibleValue,
    #[error("AWDB chunk contains a duplicate station/element/time value")]
    DuplicateObservation,
    #[error("AWDB cumulative precipitation ordering is invalid")]
    InvalidPrecipitationSeries,
}

pub struct AwdbChunkParser;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SyntheticChunk {
    observations: Vec<SyntheticObservation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SyntheticObservation {
    station_id: String,
    timezone: String,
    element: AwdbElement,
    local_time: String,
    fold: Option<FoldDocument>,
    value: Option<f64>,
    unit: String,
    qc: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FoldDocument {
    Earlier,
    Later,
}

#[derive(Clone)]
struct Candidate {
    station_id: String,
    timezone: ProviderTimeZone,
    element: AwdbElement,
    local_time: String,
    fold: Option<AmbiguousHour>,
    value: Option<f64>,
    unit: String,
    qc: Vec<String>,
}

impl AwdbChunkParser {
    pub fn parse(bytes: &[u8]) -> Result<AwdbChunk, AwdbError> {
        Self::parse_with_timezones(bytes, |_| None)
    }

    /// Parses a chunk whose stations may omit `dataTimeZone` (the provider's data endpoint
    /// does): `timezone` supplies it, normally from the station catalog. A station with no
    /// time zone from either place is left out.
    pub fn parse_with_timezones(
        bytes: &[u8],
        timezone: impl Fn(&str) -> Option<ProviderTimeZone>,
    ) -> Result<AwdbChunk, AwdbError> {
        if bytes.is_empty() || bytes.len() > MAX_CHUNK_BYTES {
            return Err(AwdbError::SizeLimit);
        }
        let root: Value = serde_json::from_slice(bytes).map_err(|_| AwdbError::InvalidJson)?;
        let candidates = if root.get("observations").is_some() {
            parse_synthetic(root)?
        } else {
            parse_provider(root, &timezone)?
        };
        if candidates.len() > MAX_OBSERVATIONS {
            return Err(AwdbError::SizeLimit);
        }
        Ok(AwdbChunk {
            records: candidates_to_records(candidates),
        })
    }

    pub fn precipitation_increments(
        chunk: &AwdbChunk,
        prior_observations: &[AwdbObservation],
    ) -> Result<Vec<PrecipitationIncrement>, AwdbError> {
        let mut by_station: BTreeMap<&str, Vec<&AwdbObservation>> = BTreeMap::new();
        for observation in prior_observations
            .iter()
            .chain(chunk.available())
            .filter(|observation| observation.element == AwdbElement::Prec)
        {
            by_station
                .entry(&observation.station_id)
                .or_default()
                .push(observation);
        }
        let mut increments = Vec::new();
        for (station_id, mut series) in by_station {
            series.sort_by_key(|observation| observation.utc_epoch_second);
            if series
                .windows(2)
                .any(|pair| pair[0].utc_epoch_second >= pair[1].utc_epoch_second)
            {
                return Err(AwdbError::InvalidPrecipitationSeries);
            }
            for pair in series.windows(2) {
                let previous = pair[0];
                let observation = pair[1];
                if observation.utc_epoch_second - previous.utc_epoch_second != 3_600
                    || prior_observations
                        .iter()
                        .any(|prior| std::ptr::eq(prior, observation))
                {
                    continue;
                }
                let reset = observation.value_si < previous.value_si;
                let amount_mm = if reset {
                    observation.value_si
                } else {
                    observation.value_si - previous.value_si
                };
                if !amount_mm.is_finite() || amount_mm < 0.0 {
                    return Err(AwdbError::InvalidPrecipitationSeries);
                }
                increments.push(PrecipitationIncrement {
                    station_id: station_id.to_owned(),
                    utc_epoch_second: observation.utc_epoch_second,
                    amount_mm,
                    reset,
                });
            }
        }
        Ok(increments)
    }
}

fn parse_synthetic(root: Value) -> Result<Vec<Candidate>, AwdbError> {
    let document: SyntheticChunk =
        serde_json::from_value(root).map_err(|_| AwdbError::InvalidJson)?;
    document
        .observations
        .into_iter()
        .map(|source| {
            if source.station_id.is_empty() || !source.station_id.is_ascii() {
                return Err(AwdbError::InvalidStation);
            }
            Ok(Candidate {
                station_id: source.station_id,
                timezone: ProviderTimeZone::parse(&source.timezone)?,
                element: source.element,
                local_time: source.local_time,
                fold: source.fold.map(|fold| match fold {
                    FoldDocument::Earlier => AmbiguousHour::Earlier,
                    FoldDocument::Later => AmbiguousHour::Later,
                }),
                value: source.value,
                unit: source.unit,
                qc: vec![source.qc],
            })
        })
        .collect()
}

fn parse_provider(
    root: Value,
    fallback_timezone: &dyn Fn(&str) -> Option<ProviderTimeZone>,
) -> Result<Vec<Candidate>, AwdbError> {
    let stations = root.as_array().ok_or(AwdbError::InvalidJson)?;
    let mut candidates = Vec::new();
    for station in stations {
        let object = station.as_object().ok_or(AwdbError::InvalidJson)?;
        let station_id = object
            .get("stationTriplet")
            .and_then(Value::as_str)
            .ok_or(AwdbError::InvalidStation)?;
        if station_id.is_empty() || !station_id.is_ascii() {
            return Err(AwdbError::InvalidStation);
        }
        let timezone = match object.get("dataTimeZone") {
            Some(value) => provider_timezone(value)?,
            None => match fallback_timezone(station_id) {
                Some(timezone) => timezone,
                None => continue,
            },
        };
        if let Some(series) = object
            .get("data")
            .or_else(|| object.get("stationData"))
            .and_then(Value::as_array)
        {
            for item in series {
                parse_provider_series(
                    &mut candidates,
                    station_id,
                    &timezone,
                    item.as_object().ok_or(AwdbError::InvalidJson)?,
                )?;
            }
        } else {
            parse_provider_series(&mut candidates, station_id, &timezone, object)?;
        }
    }
    Ok(candidates)
}

fn parse_provider_series(
    candidates: &mut Vec<Candidate>,
    station_id: &str,
    timezone: &ProviderTimeZone,
    item: &serde_json::Map<String, Value>,
) -> Result<(), AwdbError> {
    let station_element = item.get("stationElement").and_then(Value::as_object);
    let element_code = station_element
        .and_then(|value| value.get("elementCode"))
        .or_else(|| item.get("elementCode"))
        .and_then(Value::as_str)
        .ok_or(AwdbError::InvalidJson)?;
    let Some(element) = parse_element(element_code) else {
        return Ok(());
    };
    let unit = station_element
        .and_then(|value| {
            value
                .get("storedUnitCode")
                .or_else(|| value.get("unitCode"))
                .or_else(|| value.get("unitName"))
        })
        .or_else(|| item.get("storedUnitCode"))
        .or_else(|| item.get("unitCode"))
        .or_else(|| item.get("unitName"))
        .and_then(Value::as_str)
        .ok_or(AwdbError::InvalidUnit)?;
    let values = item
        .get("values")
        .and_then(Value::as_array)
        .ok_or(AwdbError::InvalidJson)?;
    for value in values {
        let value = value.as_object().ok_or(AwdbError::InvalidJson)?;
        let local_time = value
            .get("date")
            .or_else(|| value.get("dateTime"))
            .and_then(Value::as_str)
            .ok_or(AwdbError::InvalidTime)?;
        // `qcFlag` is the provider's data-quality flag (V valid); `qaFlag` only records how far
        // a value has been reviewed, so it does not decide validity.
        let qc = provider_flags(
            value
                .get("flags")
                .or_else(|| value.get("flag"))
                .or_else(|| value.get("qcFlag")),
        );
        candidates.push(Candidate {
            station_id: station_id.to_owned(),
            timezone: timezone.clone(),
            element,
            local_time: normalize_local_time(local_time),
            fold: None,
            value: value.get("value").and_then(Value::as_f64),
            unit: unit.to_owned(),
            qc,
        });
    }
    Ok(())
}

fn provider_flags(value: Option<&Value>) -> Vec<String> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(flag)) if flag.is_empty() => Vec::new(),
        Some(Value::String(flag)) => vec![flag.clone()],
        Some(Value::Array(flags)) => flags
            .iter()
            .filter_map(Value::as_str)
            .filter(|flag| !flag.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => vec!["INVALID".to_owned()],
    }
}

fn normalize_local_time(value: &str) -> String {
    let mut normalized = value.replace(' ', "T");
    if normalized.len() == 16 {
        normalized.push_str(":00");
    }
    normalized
}

fn candidates_to_records(candidates: Vec<Candidate>) -> Vec<AwdbRecord> {
    let resolved = candidates
        .into_iter()
        .map(|source| {
            let utc_epoch_second = source
                .timezone
                .local_to_utc(&source.local_time, source.fold);
            (source, utc_epoch_second)
        })
        .collect::<Vec<_>>();
    let mut identity_counts = BTreeMap::new();
    for (source, utc_epoch_second) in &resolved {
        if let Ok(utc_epoch_second) = utc_epoch_second {
            *identity_counts
                .entry((source.station_id.clone(), source.element, *utc_epoch_second))
                .or_insert(0_usize) += 1;
        }
    }
    let mut records = Vec::with_capacity(resolved.len());
    for (source, utc_epoch_second) in resolved {
        let utc_epoch_second = match utc_epoch_second {
            Ok(value) => value,
            Err(_) => {
                records.push(unavailable(
                    &source,
                    None,
                    AwdbUnavailableReason::InvalidTime,
                ));
                continue;
            }
        };
        if identity_counts
            .get(&(source.station_id.clone(), source.element, utc_epoch_second))
            .copied()
            .unwrap_or_default()
            > 1
        {
            records.push(unavailable(
                &source,
                Some(utc_epoch_second),
                AwdbUnavailableReason::Duplicate,
            ));
            continue;
        }
        let qc_valid = source.qc.is_empty()
            || source
                .qc
                .iter()
                .all(|flag| matches!(flag.as_str(), "A" | "V"));
        if !qc_valid {
            records.push(unavailable(
                &source,
                Some(utc_epoch_second),
                AwdbUnavailableReason::InvalidQualityControl,
            ));
            continue;
        }
        let Some(value) = source.value else {
            records.push(unavailable(
                &source,
                Some(utc_epoch_second),
                AwdbUnavailableReason::MissingValue,
            ));
            continue;
        };
        let value_si = match convert(source.element, value, &source.unit) {
            Ok(value) => value,
            Err(AwdbError::InvalidUnit) => {
                records.push(unavailable(
                    &source,
                    Some(utc_epoch_second),
                    AwdbUnavailableReason::InvalidUnit,
                ));
                continue;
            }
            Err(_) => {
                records.push(unavailable(
                    &source,
                    Some(utc_epoch_second),
                    AwdbUnavailableReason::ImplausibleValue,
                ));
                continue;
            }
        };
        records.push(AwdbRecord::Available {
            observation: AwdbObservation {
                station_id: source.station_id,
                element: source.element,
                utc_epoch_second,
                value_si,
                provider_qc: source.qc,
            },
        });
    }
    records.sort_by(|left, right| record_key(left).cmp(&record_key(right)));
    records
}

fn unavailable(
    source: &Candidate,
    utc_epoch_second: Option<i64>,
    reason: AwdbUnavailableReason,
) -> AwdbRecord {
    AwdbRecord::Unavailable {
        station_id: source.station_id.clone(),
        element: source.element,
        local_time: source.local_time.clone(),
        utc_epoch_second,
        reason,
        provider_qc: source.qc.clone(),
    }
}

fn record_key(record: &AwdbRecord) -> (&str, AwdbElement, i64) {
    match record {
        AwdbRecord::Available { observation } => (
            &observation.station_id,
            observation.element,
            observation.utc_epoch_second,
        ),
        AwdbRecord::Unavailable {
            station_id,
            element,
            utc_epoch_second,
            ..
        } => (station_id, *element, utc_epoch_second.unwrap_or(i64::MAX)),
    }
}

fn convert(element: AwdbElement, value: f64, unit: &str) -> Result<f64, AwdbError> {
    if !value.is_finite() {
        return Err(AwdbError::ImplausibleValue);
    }
    let normalized_unit = unit.to_ascii_lowercase();
    let converted = match (element, normalized_unit.as_str()) {
        (AwdbElement::Tobs, "degf" | "degree fahrenheit" | "degrees fahrenheit") => {
            (value - 32.0) * 5.0 / 9.0
        }
        (AwdbElement::Tobs, "degc" | "degree celsius" | "degrees celsius") => value,
        (AwdbElement::Prec | AwdbElement::Snwd | AwdbElement::Wteq, "in" | "inch" | "inches") => {
            value * MILLIMETRES_PER_INCH
        }
        (
            AwdbElement::Prec | AwdbElement::Snwd | AwdbElement::Wteq,
            "mm" | "millimeter" | "millimeters",
        ) => value,
        _ => return Err(AwdbError::InvalidUnit),
    };
    let plausible = match element {
        AwdbElement::Tobs => (-90.0..=60.0).contains(&converted),
        AwdbElement::Prec => (0.0..=100_000.0).contains(&converted),
        AwdbElement::Snwd | AwdbElement::Wteq => (0.0..=20_000.0).contains(&converted),
    };
    if !plausible {
        return Err(AwdbError::ImplausibleValue);
    }
    Ok(converted)
}
