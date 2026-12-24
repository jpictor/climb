use thiserror::Error;

pub const HRRR_CONUS_NX: usize = 1_799;
pub const HRRR_CONUS_NY: usize = 1_059;
pub const HRRR_CONUS_POINTS: usize = HRRR_CONUS_NX * HRRR_CONUS_NY;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HrrrFieldKind {
    Temperature2m,
    WindU10m,
    WindV10m,
    Precipitation1h,
    CategoricalRain,
    CategoricalSnow,
    CategoricalIcePellets,
    CategoricalFreezingRain,
    SnowDepth,
    SurfaceHeight,
}

impl HrrrFieldKind {
    pub(crate) const fn parameter(self) -> (u8, u8, u8) {
        match self {
            Self::Temperature2m => (0, 0, 0),
            Self::WindU10m => (0, 2, 2),
            Self::WindV10m => (0, 2, 3),
            Self::Precipitation1h => (0, 1, 8),
            Self::CategoricalRain => (0, 1, 33),
            Self::CategoricalFreezingRain => (0, 1, 34),
            Self::CategoricalIcePellets => (0, 1, 35),
            Self::CategoricalSnow => (0, 1, 36),
            Self::SnowDepth => (0, 1, 11),
            Self::SurfaceHeight => (0, 3, 5),
        }
    }

    pub(crate) const fn level(self) -> (u8, f64) {
        match self {
            Self::Temperature2m => (103, 2.0),
            Self::WindU10m | Self::WindV10m => (103, 10.0),
            _ => (1, 0.0),
        }
    }

    pub(crate) const fn product_template(self) -> u16 {
        match self {
            Self::Precipitation1h => 8,
            _ => 0,
        }
    }

    pub(crate) fn plausible(self, value: f32) -> bool {
        match self {
            Self::Temperature2m => (180.0..=340.0).contains(&value),
            Self::WindU10m | Self::WindV10m => (-150.0..=150.0).contains(&value),
            Self::Precipitation1h => (0.0..=500.0).contains(&value),
            Self::CategoricalRain
            | Self::CategoricalSnow
            | Self::CategoricalIcePellets
            | Self::CategoricalFreezingRain => value == 0.0 || value == 1.0,
            Self::SnowDepth => (0.0..=100.0).contains(&value),
            Self::SurfaceHeight => (-500.0..=10_000.0).contains(&value),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HrrrExpected {
    pub field: HrrrFieldKind,
    pub valid_at_epoch_second: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HrrrField {
    pub kind: HrrrFieldKind,
    pub valid_at_epoch_second: i64,
    pub shape: (usize, usize),
    pub values: Vec<f32>,
}

pub trait HrrrDecoder {
    fn decode(&self, bytes: &[u8], expected: HrrrExpected) -> Result<HrrrField, HrrrError>;
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum HrrrError {
    #[error("HRRR message exceeds the decoder byte bound")]
    MessageTooLarge,
    #[error("HRRR message is corrupt, truncated, or not a complete GRIB2 message")]
    CorruptMessage,
    #[error("HRRR field parameter is absent or wrong")]
    WrongParameter,
    #[error("HRRR product definition template {0} is unsupported")]
    UnsupportedProductTemplate(u16),
    #[error("HRRR grid template {0} is unsupported")]
    UnsupportedGridTemplate(u16),
    #[error("HRRR representation template {0} is unsupported")]
    UnsupportedRepresentationTemplate(u16),
    #[error("HRRR bitmap indicator {0} is unsupported")]
    UnsupportedBitmap(u8),
    #[error("HRRR field has the wrong vertical level")]
    WrongLevel,
    #[error("HRRR field validity time is {actual}, expected {expected}")]
    WrongValidity { expected: i64, actual: i64 },
    #[error("HRRR precipitation field is not an exact one-hour accumulation")]
    WrongAccumulationInterval,
    #[error("HRRR grid shape or point count is wrong")]
    WrongPointCount,
    #[error("HRRR grid definition does not match the approved full-CONUS geometry")]
    GridMismatch,
    #[error("HRRR message contains the requested field more than once")]
    DuplicateField,
    #[error("HRRR data representation cannot be decoded by the pure-Rust backend")]
    DecodeUnsupported,
    #[error("HRRR field contains a non-finite value")]
    NonFiniteValue,
    #[error("HRRR field contains a physically implausible value")]
    ImplausibleValue,
    #[error("HRRR reference decoder is contract-only and unavailable in R1")]
    ReferenceAdapterUnavailable,
}
