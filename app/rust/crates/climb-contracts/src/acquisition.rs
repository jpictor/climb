use crate::{
    Version1,
    time::{CalendarDate, Hour},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Nohrsc,
    Nrcs,
    Noaa,
    Ncei,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Product {
    Snodas,
    Awdb,
    Hrrr,
    GlobalHourly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceVersion {
    G02158V1,
    AwdbV1,
    HrrrV1,
    GlobalHourlyV1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variable {
    SnowDepth,
    SnowWaterEquivalent,
    Temperature2m,
    WindU10m,
    WindV10m,
    Precipitation1h,
    CategoricalRain,
    CategoricalSnow,
    CategoricalIcePellets,
    CategoricalFreezingRain,
    SurfaceHeight,
    StationCatalog,
    StationObservations,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FixedRegion {
    Conus,
    PnwV1,
    PnwStations,
}

/// A route-independent request. Unknown fields are rejected by construction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionRequest {
    pub version: Version1,
    pub provider: Provider,
    pub product: Product,
    pub source_version: SourceVersion,
    pub date: CalendarDate,
    pub hour: Option<Hour>,
    pub variable: Variable,
    pub fixed_region: FixedRegion,
    pub chunk: Option<u16>,
}
