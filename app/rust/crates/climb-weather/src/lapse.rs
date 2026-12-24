use thiserror::Error;

pub const TEMPERATURE_LAPSE_C_PER_KM: f64 = -6.5;
pub const MAX_LAPSE_CORRECTION_C: f64 = 8.0;
pub const LOW_CONFIDENCE_ELEVATION_MISMATCH_M: f64 = 500.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LapseAdjustedTemperature {
    pub temperature_c: f64,
    pub correction_c: f64,
    pub low_confidence: bool,
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum LapseError {
    #[error("temperature or elevation mismatch is non-finite")]
    NonFinite,
    #[error("temperature is physically implausible")]
    ImplausibleTemperature,
}

pub fn adjust_temperature(
    temperature_c: f64,
    route_minus_source_elevation_m: f64,
) -> Result<LapseAdjustedTemperature, LapseError> {
    if !temperature_c.is_finite() || !route_minus_source_elevation_m.is_finite() {
        return Err(LapseError::NonFinite);
    }
    if !(-90.0..=60.0).contains(&temperature_c) {
        return Err(LapseError::ImplausibleTemperature);
    }
    let uncapped = TEMPERATURE_LAPSE_C_PER_KM * route_minus_source_elevation_m / 1_000.0;
    let correction_c = uncapped.clamp(-MAX_LAPSE_CORRECTION_C, MAX_LAPSE_CORRECTION_C);
    Ok(LapseAdjustedTemperature {
        temperature_c: temperature_c + correction_c,
        correction_c,
        low_confidence: route_minus_source_elevation_m.abs() > LOW_CONFIDENCE_ELEVATION_MISMATCH_M,
    })
}
