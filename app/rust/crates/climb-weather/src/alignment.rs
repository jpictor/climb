use climb_contracts::time::epoch_in_range;
use thiserror::Error;

pub const SECONDS_PER_HOUR: i64 = 3_600;
pub const SECONDS_PER_DAY: i64 = 86_400;
pub const MAX_HOURLY_GAP_SECONDS: i64 = SECONDS_PER_HOUR;
pub const MAX_SNODAS_AGE_SECONDS: i64 = 36 * SECONDS_PER_HOUR;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimedValue {
    pub epoch_s: i64,
    pub value: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntervalValue<T> {
    pub start_epoch_s: i64,
    pub end_epoch_s: i64,
    pub value: T,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldDailyValue {
    pub value: f64,
    pub native_epoch_s: i64,
    pub age_seconds: i64,
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum AlignmentError {
    #[error("track or source time is not strictly monotonic UTC")]
    NonMonotonicTime,
    #[error("weather time is outside source coverage")]
    OutsideCoverage,
    #[error("weather source has a missing interval")]
    MissingInterval,
    #[error("weather source is stale")]
    StaleSource,
    #[error("weather value is non-finite")]
    NonFinite,
    #[error("weather interval is invalid")]
    InvalidInterval,
}

pub fn validate_monotonic_utc(times: &[i64]) -> Result<(), AlignmentError> {
    if times.windows(2).any(|pair| pair[0] >= pair[1]) {
        Err(AlignmentError::NonMonotonicTime)
    } else {
        Ok(())
    }
}

fn validate_epochs(samples: &[TimedValue], epoch_s: i64) -> Result<(), AlignmentError> {
    if !epoch_in_range(epoch_s) || samples.iter().any(|sample| !epoch_in_range(sample.epoch_s)) {
        Err(AlignmentError::InvalidInterval)
    } else {
        Ok(())
    }
}

pub fn interpolate_hourly(samples: &[TimedValue], epoch_s: i64) -> Result<f64, AlignmentError> {
    validate_epochs(samples, epoch_s)?;
    if samples.iter().any(|sample| !sample.value.is_finite()) {
        return Err(AlignmentError::NonFinite);
    }
    validate_monotonic_utc(
        &samples
            .iter()
            .map(|sample| sample.epoch_s)
            .collect::<Vec<_>>(),
    )?;
    if let Some(exact) = samples.iter().find(|sample| sample.epoch_s == epoch_s) {
        return Ok(exact.value);
    }
    let pair = samples
        .windows(2)
        .find(|pair| pair[0].epoch_s < epoch_s && epoch_s < pair[1].epoch_s)
        .ok_or(AlignmentError::OutsideCoverage)?;
    let gap = pair[1]
        .epoch_s
        .checked_sub(pair[0].epoch_s)
        .ok_or(AlignmentError::InvalidInterval)?;
    if gap > MAX_HOURLY_GAP_SECONDS {
        return Err(AlignmentError::MissingInterval);
    }
    let offset = epoch_s
        .checked_sub(pair[0].epoch_s)
        .ok_or(AlignmentError::InvalidInterval)?;
    let fraction = offset as f64 / gap as f64;
    Ok(pair[0].value + fraction * (pair[1].value - pair[0].value))
}

pub fn hold_interval<T: Copy>(
    intervals: &[IntervalValue<T>],
    epoch_s: i64,
) -> Result<T, AlignmentError> {
    if !epoch_in_range(epoch_s)
        || intervals.iter().any(|interval| {
            interval.start_epoch_s >= interval.end_epoch_s
                || !epoch_in_range(interval.start_epoch_s)
                || !epoch_in_range(interval.end_epoch_s)
        })
    {
        return Err(AlignmentError::InvalidInterval);
    }
    if intervals
        .windows(2)
        .any(|pair| pair[0].end_epoch_s > pair[1].start_epoch_s)
    {
        return Err(AlignmentError::InvalidInterval);
    }
    intervals
        .iter()
        .find(|interval| interval.start_epoch_s <= epoch_s && epoch_s < interval.end_epoch_s)
        .map(|interval| interval.value)
        .ok_or(AlignmentError::OutsideCoverage)
}

pub fn hold_snodas_daily(
    samples: &[TimedValue],
    epoch_s: i64,
) -> Result<HeldDailyValue, AlignmentError> {
    validate_epochs(samples, epoch_s)?;
    if samples.iter().any(|sample| !sample.value.is_finite()) {
        return Err(AlignmentError::NonFinite);
    }
    validate_monotonic_utc(
        &samples
            .iter()
            .map(|sample| sample.epoch_s)
            .collect::<Vec<_>>(),
    )?;
    let sample = samples
        .iter()
        .rev()
        .find(|sample| sample.epoch_s <= epoch_s)
        .ok_or(AlignmentError::OutsideCoverage)?;
    let age_seconds = epoch_s
        .checked_sub(sample.epoch_s)
        .ok_or(AlignmentError::InvalidInterval)?;
    if age_seconds > MAX_SNODAS_AGE_SECONDS {
        return Err(AlignmentError::StaleSource);
    }
    Ok(HeldDailyValue {
        value: sample.value,
        native_epoch_s: sample.epoch_s,
        age_seconds,
    })
}

pub fn wind_speed_kmh(u_mps: f64, v_mps: f64) -> Result<f64, AlignmentError> {
    if !u_mps.is_finite() || !v_mps.is_finite() {
        return Err(AlignmentError::NonFinite);
    }
    Ok(u_mps.hypot(v_mps) * 3.6)
}
