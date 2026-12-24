use thiserror::Error;

pub const WIND_CHILL_MAX_TEMPERATURE_C: f64 = 10.0;
pub const WIND_CHILL_MIN_WIND_KMH: f64 = 4.8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindChill {
    Applicable(f64),
    NotApplicable { air_temperature_c: f64 },
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum WindChillError {
    #[error("air temperature or wind speed is non-finite")]
    NonFinite,
    #[error("wind speed cannot be negative")]
    NegativeWind,
}

pub fn calculate(air_temperature_c: f64, wind_kmh: f64) -> Result<WindChill, WindChillError> {
    if !air_temperature_c.is_finite() || !wind_kmh.is_finite() {
        return Err(WindChillError::NonFinite);
    }
    if wind_kmh < 0.0 {
        return Err(WindChillError::NegativeWind);
    }
    if air_temperature_c <= WIND_CHILL_MAX_TEMPERATURE_C && wind_kmh > WIND_CHILL_MIN_WIND_KMH {
        let power = wind_kmh.powf(0.16);
        Ok(WindChill::Applicable(
            13.12 + 0.6215 * air_temperature_c - 11.37 * power + 0.3965 * air_temperature_c * power,
        ))
    } else {
        Ok(WindChill::NotApplicable { air_temperature_c })
    }
}
