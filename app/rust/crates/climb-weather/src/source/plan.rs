use climb_contracts::acquisition::{
    AcquisitionRequest, FixedRegion, Product, Provider, SourceVersion, Variable,
};
use thiserror::Error;

const NOHRSC_HOST: &str = "noaadata.apps.nsidc.org";
const AWDB_HOST: &str = "wcc.sc.egov.usda.gov";
const HRRR_HOST: &str = "noaa-hrrr-bdp-pds.s3.amazonaws.com";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceMethod {
    Get,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceRange {
    pub start: u64,
    pub end_inclusive: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlannedObject {
    pub method: SourceMethod,
    pub host: &'static str,
    pub path_and_query: String,
    pub range: Option<SourceRange>,
    pub complete_fixed_region: FixedRegion,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcquisitionPlan {
    pub request: AcquisitionRequest,
    pub objects: Vec<PlannedObject>,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum PlanError {
    #[error("request is not an allowlisted provider/product/region combination")]
    NotAllowlisted,
    #[error("HRRR index is invalid or exceeds its bound")]
    InvalidHrrrIndex,
    #[error("HRRR variable is absent from the index")]
    HrrrVariableMissing,
    #[error("HRRR message range is invalid")]
    InvalidHrrrRange,
}

pub fn plan_acquisition(request: &AcquisitionRequest) -> Result<AcquisitionPlan, PlanError> {
    let date = request.date.as_str();
    let (year, month, day) = (&date[0..4], &date[5..7], &date[8..10]);
    let objects = match (
        request.provider,
        request.product,
        request.source_version,
        request.fixed_region,
        request.hour,
        request.variable,
        request.chunk,
    ) {
        (
            Provider::Nohrsc,
            Product::Snodas,
            SourceVersion::G02158V1,
            FixedRegion::Conus,
            None,
            Variable::SnowDepth | Variable::SnowWaterEquivalent,
            None,
        ) => {
            let month_name = month_name(month).ok_or(PlanError::NotAllowlisted)?;
            vec![PlannedObject {
                method: SourceMethod::Get,
                host: NOHRSC_HOST,
                path_and_query: format!(
                    "/NOAA/G02158/masked/{year}/{month}_{month_name}/SNODAS_{year}{month}{day}.tar"
                ),
                range: None,
                complete_fixed_region: FixedRegion::Conus,
            }]
        }
        (
            Provider::Nrcs,
            Product::Awdb,
            SourceVersion::AwdbV1,
            FixedRegion::PnwV1,
            None,
            Variable::StationCatalog,
            None,
        ) => vec![PlannedObject {
            method: SourceMethod::Get,
            host: AWDB_HOST,
            path_and_query: "/awdbRestApi/services/v1/stations?stationTriplets=%2A%3AWA%3ASNTL%2C%2A%3AOR%3ASNTL%2C%2A%3AID%3ASNTL&activeOnly=true&returnStationElements=true".to_owned(),
            range: None,
            complete_fixed_region: FixedRegion::PnwV1,
        }],
        (
            Provider::Nrcs,
            Product::Awdb,
            SourceVersion::AwdbV1,
            FixedRegion::PnwV1,
            None,
            Variable::StationObservations,
            Some(chunk @ 1..=3),
        ) => {
            let state = ["WA", "OR", "ID"][usize::from(chunk - 1)];
            vec![PlannedObject {
                method: SourceMethod::Get,
                host: AWDB_HOST,
                path_and_query: format!(
                    "/awdbRestApi/services/v1/data?stationTriplets=%2A%3A{state}%3ASNTL&elements=TOBS%2CPREC%2CSNWD%2CWTEQ&duration=HOURLY&beginDate={date}&endDate={date}&periodRef=END&returnFlags=true"
                ),
                range: None,
                complete_fixed_region: FixedRegion::PnwV1,
            }]
        }
        (
            Provider::Noaa,
            Product::Hrrr,
            SourceVersion::HrrrV1,
            FixedRegion::Conus,
            Some(hour),
            variable,
            None,
        ) if hrrr_match(variable).is_some() => {
            let run = hour.get();
            vec![PlannedObject {
                method: SourceMethod::Get,
                host: HRRR_HOST,
                path_and_query: format!(
                    "/hrrr.{year}{month}{day}/conus/hrrr.t{run:02}z.wrfsfcf01.grib2.idx"
                ),
                range: None,
                complete_fixed_region: FixedRegion::Conus,
            }]
        }
        _ => return Err(PlanError::NotAllowlisted),
    };
    Ok(AcquisitionPlan {
        request: request.clone(),
        objects,
    })
}

/// Converts one bounded provider index into a range for one complete full-CONUS message.
pub fn hrrr_message_from_index(
    request: &AcquisitionRequest,
    index: &[u8],
    object_bytes: u64,
) -> Result<PlannedObject, PlanError> {
    const MAX_INDEX_BYTES: usize = 128 * 1024;
    if index.is_empty() || index.len() > MAX_INDEX_BYTES {
        return Err(PlanError::InvalidHrrrIndex);
    }
    let plan = plan_acquisition(request)?;
    let index_object = plan.objects.first().ok_or(PlanError::NotAllowlisted)?;
    if request.product != Product::Hrrr {
        return Err(PlanError::NotAllowlisted);
    }
    let text = std::str::from_utf8(index).map_err(|_| PlanError::InvalidHrrrIndex)?;
    let needle = hrrr_match(request.variable).ok_or(PlanError::NotAllowlisted)?;
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut fields = line.split(':');
        let sequence = fields
            .next()
            .and_then(|value| value.parse::<u32>().ok())
            .ok_or(PlanError::InvalidHrrrIndex)?;
        let offset = fields
            .next()
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or(PlanError::InvalidHrrrIndex)?;
        let remainder = fields.collect::<Vec<_>>().join(":");
        rows.push((sequence, offset, remainder));
    }
    if rows.is_empty()
        || rows
            .windows(2)
            .any(|pair| pair[0].0 >= pair[1].0 || pair[0].1 >= pair[1].1)
    {
        return Err(PlanError::InvalidHrrrIndex);
    }
    let position = rows
        .iter()
        .position(|(_, _, text)| needle.iter().all(|part| text.contains(part)))
        .ok_or(PlanError::HrrrVariableMissing)?;
    let start = rows[position].1;
    let end_exclusive = rows
        .get(position + 1)
        .map(|row| row.1)
        .unwrap_or(object_bytes);
    if start >= end_exclusive || end_exclusive > object_bytes {
        return Err(PlanError::InvalidHrrrRange);
    }
    Ok(PlannedObject {
        method: SourceMethod::Get,
        host: index_object.host,
        path_and_query: index_object
            .path_and_query
            .trim_end_matches(".idx")
            .to_owned(),
        range: Some(SourceRange {
            start,
            end_inclusive: end_exclusive - 1,
        }),
        complete_fixed_region: FixedRegion::Conus,
    })
}

fn hrrr_match(variable: Variable) -> Option<&'static [&'static str]> {
    match variable {
        Variable::Temperature2m => Some(&["TMP", "2 m above ground"]),
        Variable::WindU10m => Some(&["UGRD", "10 m above ground"]),
        Variable::WindV10m => Some(&["VGRD", "10 m above ground"]),
        Variable::Precipitation1h => Some(&["APCP", "surface", "0-1 hour acc"]),
        Variable::CategoricalRain => Some(&["CRAIN", "surface"]),
        Variable::CategoricalSnow => Some(&["CSNOW", "surface"]),
        Variable::CategoricalIcePellets => Some(&["CICEP", "surface"]),
        Variable::CategoricalFreezingRain => Some(&["CFRZR", "surface"]),
        Variable::SnowDepth => Some(&["SNOD", "surface"]),
        Variable::SurfaceHeight => Some(&["HGT", "surface"]),
        _ => None,
    }
}

fn month_name(month: &str) -> Option<&'static str> {
    Some(match month {
        "01" => "Jan",
        "02" => "Feb",
        "03" => "Mar",
        "04" => "Apr",
        "05" => "May",
        "06" => "Jun",
        "07" => "Jul",
        "08" => "Aug",
        "09" => "Sep",
        "10" => "Oct",
        "11" => "Nov",
        "12" => "Dec",
        _ => return None,
    })
}
