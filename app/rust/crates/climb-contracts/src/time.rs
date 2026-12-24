use crate::ContractError;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt;
use time::{Date, OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct UtcInstant(String);

impl UtcInstant {
    pub fn parse(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        let parsed =
            OffsetDateTime::parse(&value, &Rfc3339).map_err(|_| ContractError::InvalidUtc)?;
        if value.len() != 20
            || !value.ends_with('Z')
            || parsed.nanosecond() != 0
            || parsed.offset() != time::UtcOffset::UTC
        {
            return Err(ContractError::InvalidUtc);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for UtcInstant {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for UtcInstant {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CalendarDate(String);

impl CalendarDate {
    pub fn parse(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        if value.len() != 10 {
            return Err(ContractError::InvalidDate);
        }
        let with_time = format!("{value}T00:00:00Z");
        let parsed =
            OffsetDateTime::parse(&with_time, &Rfc3339).map_err(|_| ContractError::InvalidDate)?;
        let date: Date = parsed.date();
        if date.to_string() != value {
            return Err(ContractError::InvalidDate);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for CalendarDate {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for CalendarDate {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Hour(u8);

impl Hour {
    pub fn new(value: u8) -> Result<Self, ContractError> {
        if value <= 23 {
            Ok(Self(value))
        } else {
            Err(ContractError::InvalidHour)
        }
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

impl Serialize for Hour {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for Hour {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = u8::deserialize(deserializer)?;
        Self::new(value).map_err(de::Error::custom)
    }
}

/// A finite value serialized at one decimal place in its native SI unit.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct DecimalOne(f64);

impl DecimalOne {
    pub fn new(value: f64) -> Result<Self, ContractError> {
        if !value.is_finite() {
            return Err(ContractError::NonFinite);
        }
        let scaled = value * 10.0;
        if !scaled.is_finite() {
            return Err(ContractError::NonFinite);
        }
        let rounded = scaled.round() / 10.0;
        if !rounded.is_finite() {
            return Err(ContractError::NonFinite);
        }
        Ok(Self(if rounded == -0.0 { 0.0 } else { rounded }))
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl Serialize for DecimalOne {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_f64(self.0)
    }
}

impl<'de> Deserialize<'de> for DecimalOne {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = f64::deserialize(deserializer)?;
        Self::new(value).map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EpochSecond(pub i64);

impl fmt::Display for EpochSecond {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}
