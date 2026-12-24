use climb_contracts::weather::PrecipitationKind;

pub const MIN_PRECIPITATION_MM: f64 = 0.1;
pub const STATION_SNOW_MAX_TEMPERATURE_C: f64 = 0.0;
pub const STATION_RAIN_MIN_TEMPERATURE_C: f64 = 2.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ModelPhaseFlags {
    pub rain: bool,
    pub snow: bool,
    pub ice_pellets: bool,
    pub freezing_rain: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrecipitationIssue {
    NonFinite,
    NegativeAmount,
    ImplausibleAmount,
    MissingType,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrecipitationClassification {
    pub amount_mm: Option<f64>,
    pub kind: PrecipitationKind,
    pub issue: Option<PrecipitationIssue>,
}

pub fn classify_model(
    amount_mm: f64,
    flags: Option<ModelPhaseFlags>,
) -> PrecipitationClassification {
    if !amount_mm.is_finite() {
        return unknown(PrecipitationIssue::NonFinite);
    }
    if amount_mm < 0.0 {
        return unknown(PrecipitationIssue::NegativeAmount);
    }
    if amount_mm > 500.0 {
        return unknown(PrecipitationIssue::ImplausibleAmount);
    }
    if amount_mm < MIN_PRECIPITATION_MM {
        return PrecipitationClassification {
            amount_mm: Some(amount_mm),
            kind: PrecipitationKind::None,
            issue: None,
        };
    }
    let Some(flags) = flags else {
        return PrecipitationClassification {
            amount_mm: Some(amount_mm),
            kind: PrecipitationKind::Unknown,
            issue: Some(PrecipitationIssue::MissingType),
        };
    };
    let selected = [
        flags.rain,
        flags.snow,
        flags.ice_pellets,
        flags.freezing_rain,
    ]
    .into_iter()
    .filter(|selected| *selected)
    .count();
    let kind = if flags.ice_pellets || flags.freezing_rain || selected > 1 {
        PrecipitationKind::Mixed
    } else if flags.snow {
        PrecipitationKind::Snow
    } else if flags.rain {
        PrecipitationKind::Rain
    } else {
        PrecipitationKind::Unknown
    };
    PrecipitationClassification {
        amount_mm: Some(amount_mm),
        kind,
        issue: (kind == PrecipitationKind::Unknown).then_some(PrecipitationIssue::MissingType),
    }
}

pub fn classify_station_increment(
    amount_mm: f64,
    adjusted_temperature_c: f64,
) -> PrecipitationClassification {
    if !amount_mm.is_finite() || !adjusted_temperature_c.is_finite() {
        return unknown(PrecipitationIssue::NonFinite);
    }
    if amount_mm < 0.0 {
        return unknown(PrecipitationIssue::NegativeAmount);
    }
    if amount_mm > 500.0 || !(-90.0..=60.0).contains(&adjusted_temperature_c) {
        return unknown(PrecipitationIssue::ImplausibleAmount);
    }
    let kind = if amount_mm < MIN_PRECIPITATION_MM {
        PrecipitationKind::None
    } else if adjusted_temperature_c <= STATION_SNOW_MAX_TEMPERATURE_C {
        PrecipitationKind::Snow
    } else if adjusted_temperature_c >= STATION_RAIN_MIN_TEMPERATURE_C {
        PrecipitationKind::Rain
    } else {
        PrecipitationKind::Mixed
    };
    PrecipitationClassification {
        amount_mm: Some(amount_mm),
        kind,
        issue: None,
    }
}

pub fn reconcile_valid_categories(
    model: PrecipitationKind,
    observed: PrecipitationKind,
) -> PrecipitationKind {
    if model == observed {
        model
    } else {
        PrecipitationKind::Mixed
    }
}

const fn unknown(issue: PrecipitationIssue) -> PrecipitationClassification {
    PrecipitationClassification {
        amount_mm: None,
        kind: PrecipitationKind::Unknown,
        issue: Some(issue),
    }
}
