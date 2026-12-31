use super::SnodasError;
use climb_contracts::time::UtcInstant;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct SnodasHeader {
    pub rows: usize,
    pub columns: usize,
    pub scale: f64,
    pub no_data: i16,
    pub valid_at: UtcInstant,
    pub product: String,
    pub version: String,
    pub metadata: BTreeMap<String, String>,
}

impl SnodasHeader {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, SnodasError> {
        let text = std::str::from_utf8(bytes).map_err(|_| SnodasError::InvalidHeader)?;
        let mut values = BTreeMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || !line.contains(':') {
                continue;
            }
            let (key, value) = line.split_once(':').ok_or(SnodasError::InvalidHeader)?;
            let key = key.trim().to_ascii_lowercase().replace([' ', '-'], "_");
            if values.insert(key, value.trim().to_owned()).is_some() {
                return Err(SnodasError::InvalidHeader);
            }
        }
        let rows = parse_usize_any(&values, &["rows", "number_of_rows"])?;
        let columns = parse_usize_any(&values, &["columns", "number_of_columns"])?;
        let scale = parse_scale(&values)?;
        if !scale.is_finite() || scale <= 0.0 || scale > 1_000.0 {
            return Err(SnodasError::InvalidScale);
        }
        let no_data = parse_no_data(required_any(&values, &["no_data", "no_data_value"])?)?;
        let valid_at = parse_valid_at(&values)?;
        if let Some(product) = values.get("product")
            && product != "G02158"
        {
            return Err(SnodasError::UnsupportedProduct);
        }
        if let Some(version) = values.get("version")
            && version != "v1"
        {
            return Err(SnodasError::UnsupportedProduct);
        }
        Ok(Self {
            rows,
            columns,
            scale,
            no_data,
            valid_at,
            product: "G02158".to_owned(),
            version: "v1".to_owned(),
            metadata: values,
        })
    }
}

fn required_any<'a>(
    values: &'a BTreeMap<String, String>,
    keys: &[&str],
) -> Result<&'a str, SnodasError> {
    keys.iter()
        .find_map(|key| values.get(*key))
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(SnodasError::InvalidHeader)
}

fn parse_usize_any(values: &BTreeMap<String, String>, keys: &[&str]) -> Result<usize, SnodasError> {
    required_any(values, keys)?
        .parse::<usize>()
        .map_err(|_| SnodasError::InvalidDimensions)
}

fn parse_scale(values: &BTreeMap<String, String>) -> Result<f64, SnodasError> {
    if let Some(scale) = values.get("scale") {
        return scale.parse::<f64>().map_err(|_| SnodasError::InvalidScale);
    }
    let units = required_any(values, &["data_units"])?;
    let (_, divisor) = units.split_once('/').ok_or(SnodasError::InvalidScale)?;
    let divisor = divisor
        .trim()
        .parse::<f64>()
        .map_err(|_| SnodasError::InvalidScale)?;
    if divisor == 0.0 {
        return Err(SnodasError::InvalidScale);
    }
    Ok(1.0 / divisor)
}

/// The mask value, written as an integer or as a float with an integral value
/// (`-9999.00000000000` in the provider's headers).
fn parse_no_data(value: &str) -> Result<i16, SnodasError> {
    if let Ok(value) = value.parse::<i16>() {
        return Ok(value);
    }
    let value = value.parse::<f64>().map_err(|_| SnodasError::InvalidMask)?;
    if value.is_finite()
        && value.fract() == 0.0
        && (f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&value)
    {
        Ok(value as i16)
    } else {
        Err(SnodasError::InvalidMask)
    }
}

fn parse_valid_at(values: &BTreeMap<String, String>) -> Result<UtcInstant, SnodasError> {
    if let Some(date) = values.get("valid_date") {
        return UtcInstant::parse(format!("{date}T06:00:00Z"))
            .map_err(|_| SnodasError::InvalidHeader);
    }
    // The provider's headers give the analysis time as separate start fields.
    if let Some(year) = values.get("start_year") {
        let part = |key: &str| -> Result<u32, SnodasError> {
            values
                .get(key)
                .ok_or(SnodasError::InvalidHeader)?
                .parse::<u32>()
                .map_err(|_| SnodasError::InvalidHeader)
        };
        let year = year
            .parse::<u32>()
            .map_err(|_| SnodasError::InvalidHeader)?;
        let (month, day, hour) = (
            part("start_month")?,
            part("start_day")?,
            part("start_hour")?,
        );
        if hour != 6 {
            return Err(SnodasError::InvalidHeader);
        }
        return UtcInstant::parse(format!("{year:04}-{month:02}-{day:02}T06:00:00Z"))
            .map_err(|_| SnodasError::InvalidHeader);
    }
    let source = required_any(values, &["data_start_date", "data_start_time"])?;
    let digits = source
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(char::from)
        .collect::<String>();
    if digits.len() < 8 {
        return Err(SnodasError::InvalidHeader);
    }
    let hour = digits.get(8..10).unwrap_or("06");
    if hour != "06" {
        return Err(SnodasError::InvalidHeader);
    }
    UtcInstant::parse(format!(
        "{}-{}-{}T06:00:00Z",
        &digits[0..4],
        &digits[4..6],
        &digits[6..8]
    ))
    .map_err(|_| SnodasError::InvalidHeader)
}
