use climb_contracts::{
    Version1,
    time::EpochSecond,
    weather::{Confidence, LayerSegment, SnowGround, SuggestionKind, WeatherSuggestion},
};

pub fn surface_snow(segments: &[LayerSegment<SnowGround>]) -> Vec<WeatherSuggestion> {
    segments
        .iter()
        .filter(|segment| {
            segment.value == SnowGround::Likely && segment.confidence == Confidence::Medium
        })
        .map(|segment| WeatherSuggestion {
            version: Version1,
            kind: SuggestionKind::SurfaceSnow,
            start_epoch_s: EpochSecond(segment.start_epoch_s.0),
            end_epoch_s: EpochSecond(segment.end_epoch_s.0),
            confidence: Confidence::Medium,
            reasons: segment.reasons.clone(),
            sources: segment.provenance.sources.clone(),
        })
        .collect()
}
