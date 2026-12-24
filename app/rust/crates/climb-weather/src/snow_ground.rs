use climb_contracts::weather::{Confidence, ReasonCode, SnowGround};

pub const SNOW_GROUND_DEPTH_THRESHOLD_MM: f64 = 10.0;
pub const MAX_PLAUSIBLE_SNOW_DEPTH_MM: f64 = 100_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SnowDepthOutcome {
    Available(f64),
    Unavailable(ReasonCode),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnowGroundInference {
    pub state: SnowGround,
    pub confidence: Confidence,
    pub reasons: Vec<ReasonCode>,
}

pub fn infer(
    snodas_depth_mm: Option<f64>,
    hrrr_depth_mm: Option<f64>,
    snotel_supports_state: Option<bool>,
) -> SnowGroundInference {
    infer_outcomes(
        option_outcome(snodas_depth_mm),
        option_outcome(hrrr_depth_mm),
        snotel_supports_state,
    )
}

pub fn infer_outcomes(
    snodas: SnowDepthOutcome,
    hrrr: SnowDepthOutcome,
    snotel_supports_state: Option<bool>,
) -> SnowGroundInference {
    let snodas = validate(snodas);
    let hrrr = validate(hrrr);
    let (SnowDepthOutcome::Available(snodas), SnowDepthOutcome::Available(hrrr)) = (snodas, hrrr)
    else {
        let mut reasons = Vec::new();
        if let SnowDepthOutcome::Unavailable(reason) = snodas {
            reasons.push(reason);
        }
        if let SnowDepthOutcome::Unavailable(reason) = hrrr
            && !reasons.contains(&reason)
        {
            reasons.push(reason);
        }
        return SnowGroundInference {
            state: SnowGround::Unknown,
            confidence: Confidence::Unknown,
            reasons,
        };
    };
    let left = snodas >= SNOW_GROUND_DEPTH_THRESHOLD_MM;
    let right = hrrr >= SNOW_GROUND_DEPTH_THRESHOLD_MM;
    let (state, mut confidence, mut reasons) = match (left, right) {
        (true, true) => (
            SnowGround::Likely,
            Confidence::Medium,
            vec![ReasonCode::TwoModeledSourcesAgree],
        ),
        (false, false) => (
            SnowGround::Unlikely,
            Confidence::Low,
            vec![ReasonCode::TwoModeledSourcesAgree],
        ),
        _ => (
            SnowGround::Possible,
            Confidence::Low,
            vec![ReasonCode::SourcesDisagree],
        ),
    };
    if let Some(supports) = snotel_supports_state {
        push_reason(&mut reasons, ReasonCode::DirectObservation);
        let agrees_with_snodas = supports == left;
        let agrees_with_hrrr = supports == right;
        if agrees_with_snodas && agrees_with_hrrr {
            push_reason(&mut reasons, ReasonCode::SourcesAgree);
        } else if !agrees_with_snodas && !agrees_with_hrrr {
            confidence = Confidence::Low;
            push_reason(&mut reasons, ReasonCode::SourcesDisagree);
        }
    }
    SnowGroundInference {
        state,
        confidence,
        reasons,
    }
}

fn push_reason(reasons: &mut Vec<ReasonCode>, reason: ReasonCode) {
    if !reasons.contains(&reason) {
        reasons.push(reason);
    }
}

fn option_outcome(value: Option<f64>) -> SnowDepthOutcome {
    value.map_or(
        SnowDepthOutcome::Unavailable(ReasonCode::MissingSource),
        SnowDepthOutcome::Available,
    )
}

fn validate(outcome: SnowDepthOutcome) -> SnowDepthOutcome {
    match outcome {
        SnowDepthOutcome::Available(value)
            if value.is_finite() && (0.0..=MAX_PLAUSIBLE_SNOW_DEPTH_MM).contains(&value) =>
        {
            outcome
        }
        SnowDepthOutcome::Available(_) => {
            SnowDepthOutcome::Unavailable(ReasonCode::ImplausibleValue)
        }
        SnowDepthOutcome::Unavailable(_) => outcome,
    }
}
