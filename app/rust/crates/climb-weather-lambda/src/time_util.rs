use climb_weather::contracts::time::UtcInstant;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The UTC instant of an epoch second, as the contracts' whole-second RFC 3339 text.
pub fn instant(epoch_s: i64) -> Option<UtcInstant> {
    let value = OffsetDateTime::from_unix_timestamp(epoch_s).ok()?;
    let text = value.format(&Rfc3339).ok()?;
    UtcInstant::parse(text).ok()
}

pub fn now_epoch_s() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

/// Epoch second of 00:00 UTC on a contract calendar date.
pub fn date_start_epoch_s(date: &climb_weather::contracts::time::CalendarDate) -> Option<i64> {
    let text = format!("{}T00:00:00Z", date.as_str());
    OffsetDateTime::parse(&text, &Rfc3339)
        .ok()
        .map(OffsetDateTime::unix_timestamp)
}

/// Epoch second of a contract UTC instant.
pub fn epoch_of(instant: &UtcInstant) -> Option<i64> {
    OffsetDateTime::parse(instant.as_str(), &Rfc3339)
        .ok()
        .map(OffsetDateTime::unix_timestamp)
}
