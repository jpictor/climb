use climb_contracts::{
    acquisition::{AcquisitionRequest, FixedRegion, Product, Provider, SourceVersion, Variable},
    cache::Sha256,
};
use std::fmt;
use thiserror::Error;

const ROOT: &str = "weather-cache";

/// The cache buckets are deliberately separate. Environment never changes an object key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BucketScope {
    Dev,
    Prod,
}

impl BucketScope {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Prod => "prod",
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CacheKey(String);

impl CacheKey {
    pub fn parse(value: impl Into<String>) -> Result<Self, CacheKeyError> {
        let value = value.into();
        if value.is_empty()
            || value.starts_with('/')
            || value.ends_with('/')
            || value.contains('\\')
            || value.split('/').any(|part| {
                part.is_empty()
                    || part == "."
                    || part == ".."
                    || part.bytes().any(|byte| byte.is_ascii_control())
            })
        {
            return Err(CacheKeyError::UnsafePath);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn child(&self, relative: &str) -> Result<Self, CacheKeyError> {
        Self::parse(format!("{}/{relative}", self.0))
    }
}

impl fmt::Display for CacheKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HrrrObjectKind {
    RawMessage,
    NormalizedCube,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NceiStationId(String);

impl NceiStationId {
    pub fn parse(value: impl Into<String>) -> Result<Self, CacheKeyError> {
        let value = value.into();
        if (5..=16).contains(&value.len())
            && value
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'-')
        {
            Ok(Self(value))
        } else {
            Err(CacheKeyError::InvalidStationId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum CacheKeyError {
    #[error("request does not match an allowlisted cache identity")]
    InvalidIdentity,
    #[error("cache path is unsafe")]
    UnsafePath,
    #[error("NCEI station identifier is invalid")]
    InvalidStationId,
}

pub struct CacheKeys;

impl CacheKeys {
    pub fn identity(request: &AcquisitionRequest) -> Result<CacheKey, CacheKeyError> {
        let date = request.date.as_str();
        let (year, month, day) = (&date[0..4], &date[5..7], &date[8..10]);
        let path = match (
            request.provider,
            request.product,
            request.source_version,
            request.fixed_region,
            request.hour,
            request.chunk,
        ) {
            (
                Provider::Nohrsc,
                Product::Snodas,
                SourceVersion::G02158V1,
                FixedRegion::Conus,
                None,
                None,
            ) if matches!(
                request.variable,
                Variable::SnowDepth | Variable::SnowWaterEquivalent
            ) =>
            {
                format!("{ROOT}/nohrsc/snodas/g02158-v1/conus/{year}/{month}/{day}")
            }
            (
                Provider::Nrcs,
                Product::Awdb,
                SourceVersion::AwdbV1,
                FixedRegion::PnwV1,
                None,
                chunk,
            ) if matches!(
                (request.variable, chunk),
                (Variable::StationCatalog, None) | (Variable::StationObservations, Some(1..=3))
            ) =>
            {
                format!("{ROOT}/nrcs/awdb-v1/pnw-v1/{year}/{month}/{day}")
            }
            (
                Provider::Noaa,
                Product::Hrrr,
                SourceVersion::HrrrV1,
                FixedRegion::Conus | FixedRegion::PnwV1,
                Some(hour),
                None,
            ) if Self::hrrr_name(request.variable).is_some() => {
                let region = match request.fixed_region {
                    FixedRegion::Conus => "conus",
                    FixedRegion::PnwV1 => "pnw-v1",
                    FixedRegion::PnwStations => return Err(CacheKeyError::InvalidIdentity),
                };
                format!(
                    "{ROOT}/noaa/hrrr/hrrr-v1/{region}/{year}/{month}/{day}/{:02}",
                    hour.get()
                )
            }
            _ => return Err(CacheKeyError::InvalidIdentity),
        };
        CacheKey::parse(path)
    }

    pub fn source_object(request: &AcquisitionRequest) -> Result<CacheKey, CacheKeyError> {
        let base = Self::identity(request)?;
        match request.product {
            Product::Snodas => base.child("source.tar"),
            Product::Awdb => match (request.variable, request.chunk) {
                (Variable::StationCatalog, None) => base.child("chunk-0.json"),
                (Variable::StationObservations, Some(chunk @ 1..=3)) => {
                    base.child(&format!("chunk-{chunk}.json"))
                }
                _ => Err(CacheKeyError::InvalidIdentity),
            },
            Product::Hrrr if request.fixed_region == FixedRegion::Conus => base.child(&format!(
                "{}.grib2",
                Self::hrrr_name(request.variable).ok_or(CacheKeyError::InvalidIdentity)?
            )),
            Product::Hrrr if request.fixed_region == FixedRegion::PnwV1 => base.child(&format!(
                "cube-v1-{}.bin.zst",
                Self::hrrr_name(request.variable).ok_or(CacheKeyError::InvalidIdentity)?
            )),
            _ => Err(CacheKeyError::InvalidIdentity),
        }
    }

    pub fn manifest(request: &AcquisitionRequest) -> Result<CacheKey, CacheKeyError> {
        Self::state_identity(request)?.child("manifest.json")
    }

    pub fn lock(request: &AcquisitionRequest) -> Result<CacheKey, CacheKeyError> {
        Self::state_identity(request)?.child("lock.json")
    }

    pub fn staging(
        request: &AcquisitionRequest,
        writer_token: &str,
        filename: &str,
    ) -> Result<CacheKey, CacheKeyError> {
        Self::safe_token(writer_token)?;
        Self::safe_token(filename)?;
        Self::state_identity(request)?.child(&format!("_tmp/{writer_token}/{filename}"))
    }

    pub fn quarantined_revision(
        request: &AcquisitionRequest,
        checksum: &Sha256,
        filename: &str,
    ) -> Result<CacheKey, CacheKeyError> {
        Self::safe_token(filename)?;
        Self::state_identity(request)?.child(&format!(
            "revisions/sha256-{}/{filename}",
            checksum.as_str()
        ))
    }

    pub fn ncei_contract(
        archive_version: &str,
        year: u16,
        station: &NceiStationId,
    ) -> Result<CacheKey, CacheKeyError> {
        Self::safe_token(archive_version)?;
        if !(1900..=2200).contains(&year) {
            return Err(CacheKeyError::InvalidIdentity);
        }
        CacheKey::parse(format!(
            "{ROOT}/ncei/global-hourly/{archive_version}/pnw-stations/{year}/{}.csv.zst",
            station.as_str()
        ))
    }

    fn state_identity(request: &AcquisitionRequest) -> Result<CacheKey, CacheKeyError> {
        let base = Self::identity(request)?;
        let discriminator = match request.product {
            Product::Snodas => match request.variable {
                Variable::SnowDepth => "snow-depth".to_owned(),
                Variable::SnowWaterEquivalent => "snow-water-equivalent".to_owned(),
                _ => return Err(CacheKeyError::InvalidIdentity),
            },
            Product::Awdb => match (request.variable, request.chunk) {
                (Variable::StationCatalog, None) => "chunk-0".to_owned(),
                (Variable::StationObservations, Some(chunk @ 1..=3)) => {
                    format!("chunk-{chunk}")
                }
                _ => return Err(CacheKeyError::InvalidIdentity),
            },
            Product::Hrrr => {
                let field =
                    Self::hrrr_name(request.variable).ok_or(CacheKeyError::InvalidIdentity)?;
                match request.fixed_region {
                    FixedRegion::Conus => field.to_owned(),
                    FixedRegion::PnwV1 => format!("cube-v1-{field}"),
                    FixedRegion::PnwStations => return Err(CacheKeyError::InvalidIdentity),
                }
            }
            Product::GlobalHourly => return Err(CacheKeyError::InvalidIdentity),
        };
        base.child(&format!("_state/{discriminator}"))
    }

    fn hrrr_name(variable: Variable) -> Option<&'static str> {
        match variable {
            Variable::Temperature2m => Some("tmp-2m"),
            Variable::WindU10m => Some("ugrd-10m"),
            Variable::WindV10m => Some("vgrd-10m"),
            Variable::Precipitation1h => Some("apcp-1h"),
            Variable::CategoricalRain => Some("crain-surface"),
            Variable::CategoricalSnow => Some("csnow-surface"),
            Variable::CategoricalIcePellets => Some("cicep-surface"),
            Variable::CategoricalFreezingRain => Some("cfrzr-surface"),
            Variable::SnowDepth => Some("snod-surface"),
            Variable::SurfaceHeight => Some("hgt-surface"),
            _ => None,
        }
    }

    fn safe_token(value: &str) -> Result<(), CacheKeyError> {
        if !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            && value != "."
            && value != ".."
        {
            Ok(())
        } else {
            Err(CacheKeyError::UnsafePath)
        }
    }
}
