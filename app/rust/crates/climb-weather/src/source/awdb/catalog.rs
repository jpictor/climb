use super::{AwdbElement, AwdbError, ProviderTimeZone};
use serde_json::Value;
use std::collections::BTreeSet;

const MAX_CATALOG_BYTES: usize = 8 * 1024 * 1024;
const MAX_STATIONS: usize = 4_096;

#[derive(Clone, Debug, PartialEq)]
pub struct AwdbStation {
    pub station_id: String,
    pub state: String,
    pub elevation_m: f64,
    /// Station position in degrees when the catalog lists one; a station without a position is
    /// never selected for a track.
    pub position: Option<(f64, f64)>,
    pub timezone: ProviderTimeZone,
    pub elements: BTreeSet<AwdbElement>,
    pub unsupported_elements: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AwdbCatalog {
    pub stations: Vec<AwdbStation>,
}

pub struct AwdbCatalogParser;

impl AwdbCatalogParser {
    pub fn parse(bytes: &[u8]) -> Result<AwdbCatalog, AwdbError> {
        if bytes.is_empty() || bytes.len() > MAX_CATALOG_BYTES {
            return Err(AwdbError::SizeLimit);
        }
        let root: Value = serde_json::from_slice(bytes).map_err(|_| AwdbError::InvalidJson)?;
        let stations = match &root {
            Value::Array(stations) => stations,
            Value::Object(object) => object
                .get("stations")
                .and_then(Value::as_array)
                .ok_or(AwdbError::InvalidJson)?,
            _ => return Err(AwdbError::InvalidJson),
        };
        if stations.len() > MAX_STATIONS {
            return Err(AwdbError::SizeLimit);
        }
        let mut ids = BTreeSet::new();
        let mut parsed = Vec::with_capacity(stations.len());
        for station in stations {
            let object = station.as_object().ok_or(AwdbError::InvalidStation)?;
            let station_id = text(object, &["stationTriplet", "station_id"])?;
            let state = optional_text(object, &["stateCode", "state"])
                .map(str::to_owned)
                .or_else(|| station_id.split(':').nth(1).map(str::to_owned))
                .ok_or(AwdbError::InvalidStation)?;
            let elevation = number(object, &["elevation"])?;
            let position = match (
                object.get("latitude").and_then(Value::as_f64),
                object.get("longitude").and_then(Value::as_f64),
            ) {
                (Some(lat), Some(lon))
                    if lat.is_finite()
                        && lon.is_finite()
                        && (-90.0..=90.0).contains(&lat)
                        && (-180.0..=180.0).contains(&lon) =>
                {
                    Some((lat, lon))
                }
                (None, None) => None,
                _ => return Err(AwdbError::InvalidStation),
            };
            let elevation_unit =
                optional_text(object, &["elevationUnitCode", "elevation_unit"]).unwrap_or("ft");
            let timezone = provider_timezone(
                object
                    .get("dataTimeZone")
                    .or_else(|| object.get("timezone"))
                    .ok_or(AwdbError::InvalidTimeZone)?,
            )?;
            let element_values = object
                .get("stationElements")
                .or_else(|| object.get("elements"))
                .and_then(Value::as_array)
                .ok_or(AwdbError::InvalidStation)?;
            let mut elements = BTreeSet::new();
            let mut unsupported_elements = BTreeSet::new();
            for element in element_values {
                let code = match element {
                    Value::String(code) => code.as_str(),
                    Value::Object(value) => value
                        .get("elementCode")
                        .and_then(Value::as_str)
                        .ok_or(AwdbError::InvalidStation)?,
                    _ => return Err(AwdbError::InvalidStation),
                };
                if let Some(element) = parse_element(code) {
                    elements.insert(element);
                } else if !code.is_empty() && code.is_ascii() {
                    unsupported_elements.insert(code.to_ascii_uppercase());
                } else {
                    return Err(AwdbError::InvalidStation);
                }
            }
            if !matches!(state.as_str(), "WA" | "OR" | "ID")
                || station_id.is_empty()
                || !station_id.is_ascii()
                || !ids.insert(station_id.to_owned())
                || !elevation.is_finite()
                || elements.is_empty()
            {
                return Err(AwdbError::InvalidStation);
            }
            let elevation_m = match elevation_unit {
                "m" | "M" => elevation,
                "ft" | "FT" => elevation * 0.3048,
                _ => return Err(AwdbError::InvalidUnit),
            };
            if !(-500.0..=6_000.0).contains(&elevation_m) {
                return Err(AwdbError::ImplausibleValue);
            }
            parsed.push(AwdbStation {
                station_id: station_id.to_owned(),
                state,
                elevation_m,
                position,
                timezone,
                elements,
                unsupported_elements,
            });
        }
        Ok(AwdbCatalog { stations: parsed })
    }
}

fn text<'a>(
    object: &'a serde_json::Map<String, Value>,
    names: &[&str],
) -> Result<&'a str, AwdbError> {
    optional_text(object, names).ok_or(AwdbError::InvalidStation)
}

fn optional_text<'a>(
    object: &'a serde_json::Map<String, Value>,
    names: &[&str],
) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| object.get(*name).and_then(Value::as_str))
}

fn number(object: &serde_json::Map<String, Value>, names: &[&str]) -> Result<f64, AwdbError> {
    names
        .iter()
        .find_map(|name| object.get(*name).and_then(Value::as_f64))
        .ok_or(AwdbError::InvalidStation)
}

pub(super) fn parse_element(code: &str) -> Option<AwdbElement> {
    match code.to_ascii_uppercase().as_str() {
        "TOBS" => Some(AwdbElement::Tobs),
        "PREC" => Some(AwdbElement::Prec),
        "SNWD" => Some(AwdbElement::Snwd),
        "WTEQ" => Some(AwdbElement::Wteq),
        _ => None,
    }
}

pub(super) fn provider_timezone(value: &Value) -> Result<ProviderTimeZone, AwdbError> {
    if let Some(text) = value.as_str() {
        return ProviderTimeZone::parse(text);
    }
    let offset = value
        .as_f64()
        .or_else(|| value.get("offset").and_then(Value::as_f64))
        .ok_or(AwdbError::InvalidTimeZone)?;
    if !offset.is_finite() || offset.fract() != 0.0 || !(-12.0..=14.0).contains(&offset) {
        return Err(AwdbError::InvalidTimeZone);
    }
    ProviderTimeZone::parse(&format!("{:+03}:00", offset as i8))
}
