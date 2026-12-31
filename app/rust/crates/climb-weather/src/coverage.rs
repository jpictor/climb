//! Weather coverage. `pnw-v1` is Washington, Oregon and Idaho plus about half a degree. A climb
//! is outside coverage when any point of its stored profile lies outside the box. The Python
//! service keeps a twin of these numbers (`PNW_V1_BOUNDS`); both are checked against
//! `fixtures/contracts/weather-window-requests-v1.json` ("pnw_v1_bounds").

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub south_deg: f64,
    pub north_deg: f64,
    pub west_deg: f64,
    pub east_deg: f64,
}

pub const PNW_V1: Bounds = Bounds {
    south_deg: 41.5,
    north_deg: 49.5,
    west_deg: -125.3,
    east_deg: -110.5,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Coverage {
    Inside,
    Outside,
}

impl Bounds {
    /// Inclusive on every edge; a non-finite coordinate is outside.
    pub fn contains(&self, lat_deg: f64, lon_deg: f64) -> bool {
        (self.south_deg..=self.north_deg).contains(&lat_deg)
            && (self.west_deg..=self.east_deg).contains(&lon_deg)
    }
}

/// Inside when no point lies outside `pnw-v1` (points are latitude, longitude in degrees).
pub fn track_coverage(points: &[(f64, f64)]) -> Coverage {
    if points.iter().all(|&(lat, lon)| PNW_V1.contains(lat, lon)) {
        Coverage::Inside
    } else {
        Coverage::Outside
    }
}
