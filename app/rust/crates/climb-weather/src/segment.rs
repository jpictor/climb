use climb_contracts::weather::{Confidence, ReasonCode, SnowGround};

pub const MAX_DISPLAY_EXCURSION_SECONDS: i64 = 5 * 60;
pub const MAX_SNOW_ISLAND_SECONDS: i64 = 10 * 60;
pub const MAX_SNOW_ISLAND_DISTANCE_M: f64 = 160.9344;

#[derive(Clone, Debug, PartialEq)]
pub struct BandSample<T> {
    pub start_epoch_s: i64,
    pub end_epoch_s: i64,
    pub start_distance_m: f64,
    pub end_distance_m: f64,
    pub band: Option<T>,
    pub confidence: Confidence,
    pub reasons: Vec<ReasonCode>,
    pub provenance: Vec<String>,
    pub cell_id: u64,
    pub pass: u16,
    pub gap_before: bool,
    pub filled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisplaySegment<T> {
    pub start_epoch_s: i64,
    pub end_epoch_s: i64,
    pub band: Option<T>,
    pub confidence: Confidence,
    pub reasons: Vec<ReasonCode>,
    pub provenance: Vec<String>,
    pub pass: u16,
    pub filled: bool,
}

fn barrier_between<T>(left: &BandSample<T>, right: &BandSample<T>) -> bool {
    right.gap_before
        || left.end_epoch_s != right.start_epoch_s
        || left.pass != right.pass
        || left.filled != right.filled
        || left.provenance != right.provenance
        || left.band.is_none()
        || right.band.is_none()
}

pub fn merge_short_excursions<T: Clone + Eq>(samples: &mut [BandSample<T>]) {
    if samples.len() < 3 {
        return;
    }
    for index in 1..samples.len() - 1 {
        let previous = &samples[index - 1];
        let current = &samples[index];
        let next = &samples[index + 1];
        let short = current
            .end_epoch_s
            .checked_sub(current.start_epoch_s)
            .is_some_and(|duration| duration < MAX_DISPLAY_EXCURSION_SECONDS);
        if short
            && previous.band.is_some()
            && previous.band == next.band
            && current.band != previous.band
            && !barrier_between(previous, current)
            && !barrier_between(current, next)
        {
            samples[index].band = previous.band.clone();
        }
    }
}

pub fn stabilize_snow_samples(samples: &mut [BandSample<SnowGround>]) {
    if samples.len() < 3 {
        return;
    }
    for index in 1..samples.len() - 1 {
        let previous = &samples[index - 1];
        let current = &samples[index];
        let next = &samples[index + 1];
        let three_unique_cells = previous.cell_id != current.cell_id
            && previous.cell_id != next.cell_id
            && current.cell_id != next.cell_id;
        let replacement = previous.band;
        let smooth = three_unique_cells
            && previous.band.is_some()
            && previous.band == next.band
            && current.band != previous.band
            && !barrier_between(previous, current)
            && !barrier_between(current, next);
        if smooth {
            apply_snow_smoothing(&mut samples[index], replacement);
        }
    }
    for index in 1..samples.len() - 1 {
        let previous = &samples[index - 1];
        let current = &samples[index];
        let next = &samples[index + 1];
        let short_time = current
            .end_epoch_s
            .checked_sub(current.start_epoch_s)
            .is_some_and(|duration| duration < MAX_SNOW_ISLAND_SECONDS);
        let short_distance =
            current.end_distance_m - current.start_distance_m < MAX_SNOW_ISLAND_DISTANCE_M;
        let replacement = previous.band;
        let smooth = (short_time || short_distance)
            && previous.band.is_some()
            && previous.band == next.band
            && current.band != previous.band
            && !barrier_between(previous, current)
            && !barrier_between(current, next);
        if smooth {
            apply_snow_smoothing(&mut samples[index], replacement);
        }
    }
}

fn apply_snow_smoothing(sample: &mut BandSample<SnowGround>, band: Option<SnowGround>) {
    sample.band = band;
    sample.confidence = Confidence::Low;
    if !sample.reasons.contains(&ReasonCode::SpatialSmoothing) {
        sample.reasons.push(ReasonCode::SpatialSmoothing);
    }
}

pub fn build_segments<T: Clone + Eq>(samples: &[BandSample<T>]) -> Vec<DisplaySegment<T>> {
    let mut segments: Vec<DisplaySegment<T>> = Vec::new();
    for sample in samples {
        let confidence = if sample.filled {
            Confidence::Low
        } else {
            sample.confidence
        };
        let mut reasons = sample.reasons.clone();
        if sample.filled && !reasons.contains(&ReasonCode::FilledInterval) {
            reasons.push(ReasonCode::FilledInterval);
        }
        let can_extend = segments.last().is_some_and(|segment| {
            !sample.gap_before
                && segment.end_epoch_s == sample.start_epoch_s
                && segment.band == sample.band
                && segment.confidence == confidence
                && segment.reasons == reasons
                && segment.provenance == sample.provenance
                && segment.pass == sample.pass
                && segment.filled == sample.filled
        });
        if can_extend {
            if let Some(segment) = segments.last_mut() {
                segment.end_epoch_s = sample.end_epoch_s;
            }
        } else {
            segments.push(DisplaySegment {
                start_epoch_s: sample.start_epoch_s,
                end_epoch_s: sample.end_epoch_s,
                band: sample.band.clone(),
                confidence,
                reasons,
                provenance: sample.provenance.clone(),
                pass: sample.pass,
                filled: sample.filled,
            });
        }
    }
    segments
}
