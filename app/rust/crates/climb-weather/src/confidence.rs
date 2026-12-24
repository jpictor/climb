use climb_contracts::weather::{Confidence, ReasonCode};

pub const TEMPERATURE_DISAGREEMENT_C: f64 = 3.0;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfidenceAssessment {
    pub confidence: Confidence,
    pub reasons: Vec<ReasonCode>,
}

pub fn modeled_sources(
    valid_sources: usize,
    agree: bool,
    filled: bool,
    elevation_mismatch: bool,
) -> ConfidenceAssessment {
    let mut confidence = if valid_sources >= 2 && agree {
        Confidence::Medium
    } else {
        Confidence::Low
    };
    let mut reasons = vec![if valid_sources == 0 {
        ReasonCode::MissingSource
    } else if valid_sources >= 2 && agree {
        ReasonCode::TwoModeledSourcesAgree
    } else if valid_sources >= 2 {
        ReasonCode::SourcesDisagree
    } else {
        ReasonCode::ModeledSource
    }];
    if filled {
        confidence = Confidence::Low;
        reasons.push(ReasonCode::FilledInterval);
    }
    if elevation_mismatch {
        confidence = Confidence::Low;
        reasons.push(ReasonCode::ElevationMismatch);
    }
    ConfidenceAssessment {
        confidence,
        reasons,
    }
}

pub fn temperatures_agree(left_c: f64, right_c: f64) -> bool {
    left_c.is_finite()
        && right_c.is_finite()
        && (left_c - right_c).abs() <= TEMPERATURE_DISAGREEMENT_C
}
