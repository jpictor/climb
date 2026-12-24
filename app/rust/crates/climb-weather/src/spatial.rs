use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StationCandidate<'a> {
    pub station_id: &'a str,
    pub distance_m: f64,
    pub elevation_mismatch_m: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectedStation<'a> {
    pub station_id: &'a str,
    pub distance_m: f64,
    pub elevation_mismatch_m: f64,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum SpatialError {
    #[error("no station is inside the local selection bounds")]
    NoStationInBounds,
    #[error("station candidate has an invalid local distance or elevation mismatch")]
    InvalidCandidate,
}

pub trait StationSelector {
    fn select<'a>(
        &self,
        candidates: &'a [StationCandidate<'a>],
    ) -> Result<SelectedStation<'a>, SpatialError>;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridCandidate {
    pub cell_index: usize,
    pub distance_m: f64,
    pub value: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectedGridCell {
    pub cell_index: usize,
    pub distance_m: f64,
    pub value: f64,
}

pub fn nearest_grid_cell(candidates: &[GridCandidate]) -> Result<SelectedGridCell, SpatialError> {
    if candidates.iter().any(|candidate| {
        !candidate.distance_m.is_finite()
            || candidate.distance_m < 0.0
            || !candidate.value.is_finite()
    }) {
        return Err(SpatialError::InvalidCandidate);
    }
    candidates
        .iter()
        .min_by(|left, right| {
            left.distance_m
                .total_cmp(&right.distance_m)
                .then_with(|| left.cell_index.cmp(&right.cell_index))
        })
        .map(|candidate| SelectedGridCell {
            cell_index: candidate.cell_index,
            distance_m: candidate.distance_m,
            value: candidate.value,
        })
        .ok_or(SpatialError::NoStationInBounds)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearestStation {
    pub maximum_distance_m: f64,
    pub maximum_elevation_mismatch_m: f64,
}

impl StationSelector for NearestStation {
    fn select<'a>(
        &self,
        candidates: &'a [StationCandidate<'a>],
    ) -> Result<SelectedStation<'a>, SpatialError> {
        if !self.maximum_distance_m.is_finite()
            || !self.maximum_elevation_mismatch_m.is_finite()
            || self.maximum_distance_m < 0.0
            || self.maximum_elevation_mismatch_m < 0.0
        {
            return Err(SpatialError::InvalidCandidate);
        }
        if candidates.iter().any(|candidate| {
            !candidate.distance_m.is_finite()
                || !candidate.elevation_mismatch_m.is_finite()
                || candidate.distance_m < 0.0
        }) {
            return Err(SpatialError::InvalidCandidate);
        }
        candidates
            .iter()
            .filter(|candidate| {
                candidate.distance_m <= self.maximum_distance_m
                    && candidate.elevation_mismatch_m.abs() <= self.maximum_elevation_mismatch_m
            })
            .min_by(|left, right| {
                left.distance_m
                    .total_cmp(&right.distance_m)
                    .then_with(|| left.station_id.cmp(right.station_id))
            })
            .map(|candidate| SelectedStation {
                station_id: candidate.station_id,
                distance_m: candidate.distance_m,
                elevation_mismatch_m: candidate.elevation_mismatch_m,
            })
            .ok_or(SpatialError::NoStationInBounds)
    }
}
