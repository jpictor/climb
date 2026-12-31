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

/// Mean Earth radius used for distances between track points, cells and stations.
pub const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// Great-circle distance in metres between two points in degrees.
pub fn haversine_m(lat1_deg: f64, lon1_deg: f64, lat2_deg: f64, lon2_deg: f64) -> f64 {
    let (lat1, lat2) = (lat1_deg.to_radians(), lat2_deg.to_radians());
    let dlat = lat2 - lat1;
    let dlon = (lon2_deg - lon1_deg).to_radians();
    let a = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * a.sqrt().min(1.0).asin()
}

/// The HRRR CONUS grid: Lambert conformal on a sphere, from the GRIB2 grid section the decoder
/// approves (shape of the earth 6, LoV 262.5E, Latin1 = Latin2 = 38.5N, La1 21.138123N,
/// Lo1 237.280472E, Dx = Dy = 3 km, 1799 x 1059 points, scanning south to north). The decoder
/// returns values row by row from the south, so cell (i, j) is value index j * 1799 + i.
pub mod hrrr_grid {
    pub const RADIUS_M: f64 = 6_371_229.0;
    pub const LOV_DEG: f64 = 262.5;
    pub const LATIN_DEG: f64 = 38.5;
    pub const LA1_DEG: f64 = 21.138_123;
    pub const LO1_DEG: f64 = 237.280_472;
    pub const DX_M: f64 = 3_000.0;
    pub const NX: usize = 1_799;
    pub const NY: usize = 1_059;
}

/// A position on the HRRR grid in cell units, (0, 0) at the first grid point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridPosition {
    pub i: f64,
    pub j: f64,
}

/// One HRRR grid cell: its value index and the distance from the queried point to its centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HrrrCell {
    pub cell_id: u64,
    pub i: usize,
    pub j: usize,
    pub distance_m: f64,
}

struct LambertConstants {
    n: f64,
    rf: f64,
    x0: f64,
    y0: f64,
}

fn lambert_constants() -> LambertConstants {
    use hrrr_grid::*;
    let latin = LATIN_DEG.to_radians();
    let n = latin.sin();
    let f = latin.cos() * (std::f64::consts::FRAC_PI_4 + latin / 2.0).tan().powf(n) / n;
    let rf = RADIUS_M * f;
    let (x0, y0) = lambert_xy(n, rf, LA1_DEG, LO1_DEG);
    LambertConstants { n, rf, x0, y0 }
}

fn lambert_xy(n: f64, rf: f64, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
    let lat = lat_deg.to_radians();
    let rho = rf / (std::f64::consts::FRAC_PI_4 + lat / 2.0).tan().powf(n);
    let mut delta = lon_deg - hrrr_grid::LOV_DEG;
    delta = (delta + 180.0).rem_euclid(360.0) - 180.0;
    let theta = n * delta.to_radians();
    (rho * theta.sin(), -rho * theta.cos())
}

/// Forward projection of a point to fractional HRRR grid coordinates, or None for
/// non-finite input or a latitude outside (-90, 90).
pub fn hrrr_grid_position(lat_deg: f64, lon_deg: f64) -> Option<GridPosition> {
    if !lat_deg.is_finite() || !lon_deg.is_finite() || lat_deg.abs() >= 90.0 {
        return None;
    }
    let constants = lambert_constants();
    let (x, y) = lambert_xy(constants.n, constants.rf, lat_deg, lon_deg);
    Some(GridPosition {
        i: (x - constants.x0) / hrrr_grid::DX_M,
        j: (y - constants.y0) / hrrr_grid::DX_M,
    })
}

/// Inverse projection of fractional grid coordinates to latitude and longitude (east negative
/// west, in -180..180).
pub fn hrrr_grid_lat_lon(position: GridPosition) -> (f64, f64) {
    let constants = lambert_constants();
    let x = constants.x0 + position.i * hrrr_grid::DX_M;
    let y = constants.y0 + position.j * hrrr_grid::DX_M;
    let rho = x.hypot(y);
    let theta = x.atan2(-y);
    let lat =
        2.0 * (constants.rf / rho).powf(1.0 / constants.n).atan() - std::f64::consts::FRAC_PI_2;
    let lon = hrrr_grid::LOV_DEG + (theta / constants.n).to_degrees();
    (lat.to_degrees(), (lon + 180.0).rem_euclid(360.0) - 180.0)
}

/// The HRRR cell whose centre is nearest a point, or None outside the grid.
pub fn nearest_hrrr_cell(lat_deg: f64, lon_deg: f64) -> Option<HrrrCell> {
    let position = hrrr_grid_position(lat_deg, lon_deg)?;
    let (i, j) = (position.i.round(), position.j.round());
    if !(0.0..=(hrrr_grid::NX - 1) as f64).contains(&i)
        || !(0.0..=(hrrr_grid::NY - 1) as f64).contains(&j)
    {
        return None;
    }
    let (i, j) = (i as usize, j as usize);
    let (centre_lat, centre_lon) = hrrr_grid_lat_lon(GridPosition {
        i: i as f64,
        j: j as f64,
    });
    Some(HrrrCell {
        cell_id: (j * hrrr_grid::NX + i) as u64,
        i,
        j,
        distance_m: haversine_m(lat_deg, lon_deg, centre_lat, centre_lon),
    })
}

/// The SNODAS grid as its header describes it: cell edges, row 0 at the north edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnodasGrid {
    pub rows: usize,
    pub columns: usize,
    pub west_deg: f64,
    pub north_deg: f64,
    pub x_resolution_deg: f64,
    pub y_resolution_deg: f64,
}

/// One SNODAS cell: row, column, value index (row * columns + column) and centre distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnodasCell {
    pub cell_id: u64,
    pub row: usize,
    pub column: usize,
    pub distance_m: f64,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum GridError {
    #[error("SNODAS header lacks its grid origin or spacing")]
    MissingGridMetadata,
    #[error("SNODAS grid origin or spacing is invalid")]
    InvalidGridMetadata,
}

impl SnodasGrid {
    /// Reads the grid from a decoded header: the keys `minimum_x_axis_coordinate`,
    /// `maximum_y_axis_coordinate`, `x_axis_resolution` and `y_axis_resolution`.
    pub fn from_header(header: &crate::source::snodas::SnodasHeader) -> Result<Self, GridError> {
        let value = |key: &str| -> Result<f64, GridError> {
            header
                .metadata
                .get(key)
                .ok_or(GridError::MissingGridMetadata)?
                .trim()
                .parse::<f64>()
                .map_err(|_| GridError::InvalidGridMetadata)
        };
        let grid = Self {
            rows: header.rows,
            columns: header.columns,
            west_deg: value("minimum_x_axis_coordinate")?,
            north_deg: value("maximum_y_axis_coordinate")?,
            x_resolution_deg: value("x_axis_resolution")?,
            y_resolution_deg: value("y_axis_resolution")?,
        };
        let valid = [
            grid.west_deg,
            grid.north_deg,
            grid.x_resolution_deg,
            grid.y_resolution_deg,
        ]
        .iter()
        .all(|value| value.is_finite())
            && grid.x_resolution_deg > 0.0
            && grid.y_resolution_deg > 0.0
            && (-180.0..=180.0).contains(&grid.west_deg)
            && (-90.0..=90.0).contains(&grid.north_deg)
            && grid.rows > 0
            && grid.columns > 0;
        if valid {
            Ok(grid)
        } else {
            Err(GridError::InvalidGridMetadata)
        }
    }

    /// The cell containing a point, or None outside the grid.
    pub fn cell(&self, lat_deg: f64, lon_deg: f64) -> Option<SnodasCell> {
        if !lat_deg.is_finite() || !lon_deg.is_finite() {
            return None;
        }
        let row = ((self.north_deg - lat_deg) / self.y_resolution_deg).floor();
        let column = ((lon_deg - self.west_deg) / self.x_resolution_deg).floor();
        if row < 0.0 || column < 0.0 || row >= self.rows as f64 || column >= self.columns as f64 {
            return None;
        }
        let (row, column) = (row as usize, column as usize);
        let centre_lat = self.north_deg - (row as f64 + 0.5) * self.y_resolution_deg;
        let centre_lon = self.west_deg + (column as f64 + 0.5) * self.x_resolution_deg;
        Some(SnodasCell {
            cell_id: (row * self.columns + column) as u64,
            row,
            column,
            distance_m: haversine_m(lat_deg, lon_deg, centre_lat, centre_lon),
        })
    }
}
