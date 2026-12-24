use climb_weather::{
    confidence::{TEMPERATURE_DISAGREEMENT_C, modeled_sources, temperatures_agree},
    contracts::weather::{Confidence, ReasonCode},
};

#[test]
fn modeled_agreement_can_raise_only_to_medium() {
    let assessment = modeled_sources(2, true, false, false);
    assert_eq!(assessment.confidence, Confidence::Medium);
    assert_eq!(assessment.reasons, vec![ReasonCode::TwoModeledSourcesAgree]);
    assert_ne!(assessment.confidence, Confidence::High);
}

#[test]
fn every_disagreement_missing_filled_and_elevation_reason_is_explicit() {
    let disagreement = modeled_sources(2, false, false, false);
    assert_eq!(disagreement.confidence, Confidence::Low);
    assert!(disagreement.reasons.contains(&ReasonCode::SourcesDisagree));
    let single = modeled_sources(1, true, false, false);
    assert!(single.reasons.contains(&ReasonCode::ModeledSource));
    let missing = modeled_sources(0, false, false, false);
    assert!(missing.reasons.contains(&ReasonCode::MissingSource));
    let filled = modeled_sources(2, true, true, false);
    assert_eq!(filled.confidence, Confidence::Low);
    assert!(filled.reasons.contains(&ReasonCode::FilledInterval));
    let elevation = modeled_sources(2, true, false, true);
    assert_eq!(elevation.confidence, Confidence::Low);
    assert!(elevation.reasons.contains(&ReasonCode::ElevationMismatch));
}

#[test]
fn temperature_disagreement_threshold_is_tested_on_both_sides() {
    assert!(temperatures_agree(0.0, TEMPERATURE_DISAGREEMENT_C));
    assert!(!temperatures_agree(0.0, TEMPERATURE_DISAGREEMENT_C + 0.001));
    assert!(!temperatures_agree(f64::NAN, 0.0));
}

#[test]
fn contract_reason_codes_cover_invalid_unknown_outcomes() {
    let reasons = [
        ReasonCode::StaleSource,
        ReasonCode::OutsideCoverage,
        ReasonCode::InvalidQualityControl,
        ReasonCode::ImplausibleValue,
    ];
    assert_eq!(reasons.len(), 4);
}
