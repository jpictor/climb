use super::AwdbError;
use chrono::{FixedOffset, LocalResult, NaiveDateTime, TimeZone};
use chrono_tz::Tz;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AmbiguousHour {
    Earlier,
    Later,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderTimeZone {
    Named(Tz),
    Fixed(FixedOffset),
}

impl ProviderTimeZone {
    pub fn parse(value: &str) -> Result<Self, AwdbError> {
        if let Ok(zone) = Tz::from_str(value) {
            return Ok(Self::Named(zone));
        }
        parse_fixed(value).map(Self::Fixed)
    }

    pub fn local_to_utc(
        &self,
        local: &str,
        ambiguous: Option<AmbiguousHour>,
    ) -> Result<i64, AwdbError> {
        let local = NaiveDateTime::parse_from_str(local, "%Y-%m-%dT%H:%M:%S")
            .map_err(|_| AwdbError::InvalidTime)?;
        match self {
            Self::Named(zone) => match zone.from_local_datetime(&local) {
                LocalResult::Single(value) => Ok(value.timestamp()),
                LocalResult::Ambiguous(first, second) => match ambiguous {
                    Some(AmbiguousHour::Earlier) => Ok(first.min(second).timestamp()),
                    Some(AmbiguousHour::Later) => Ok(first.max(second).timestamp()),
                    None => Err(AwdbError::AmbiguousTime),
                },
                LocalResult::None => Err(AwdbError::NonexistentTime),
            },
            Self::Fixed(offset) => match offset.from_local_datetime(&local) {
                LocalResult::Single(value) => Ok(value.timestamp()),
                _ => Err(AwdbError::InvalidTime),
            },
        }
    }
}

fn parse_fixed(value: &str) -> Result<FixedOffset, AwdbError> {
    let bytes = value.as_bytes();
    if bytes.len() != 6 || !matches!(bytes[0], b'+' | b'-') || bytes[3] != b':' {
        return Err(AwdbError::InvalidTimeZone);
    }
    let hour = value[1..3]
        .parse::<i32>()
        .map_err(|_| AwdbError::InvalidTimeZone)?;
    let minute = value[4..6]
        .parse::<i32>()
        .map_err(|_| AwdbError::InvalidTimeZone)?;
    if hour > 23 || minute > 59 {
        return Err(AwdbError::InvalidTimeZone);
    }
    let seconds = (hour * 60 + minute) * 60;
    let seconds = if bytes[0] == b'-' { -seconds } else { seconds };
    FixedOffset::east_opt(seconds).ok_or(AwdbError::InvalidTimeZone)
}
