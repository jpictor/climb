use climb_contracts::{
    Version1,
    acquisition::{
        AcquisitionRequest, FixedRegion, Product, Provider, SourceVersion, Variable,
        validate_window,
    },
    time::{CalendarDate, Hour},
};
use thiserror::Error;
use time::{Date, Duration, OffsetDateTime};

pub const NOHRSC_HOST: &str = "noaadata.apps.nsidc.org";
pub const AWDB_HOST: &str = "wcc.sc.egov.usda.gov";
pub const HRRR_HOST: &str = "noaa-hrrr-bdp-pds.s3.amazonaws.com";

/// Every host the acquisition function may contact.
pub const ALLOWED_HOSTS: [&str; 3] = [NOHRSC_HOST, AWDB_HOST, HRRR_HOST];

/// HRRR fields read for every valid hour, in planning order (f01 of the run one hour earlier).
pub const HRRR_HOURLY_VARIABLES: [Variable; 9] = [
    Variable::Temperature2m,
    Variable::WindU10m,
    Variable::WindV10m,
    Variable::Precipitation1h,
    Variable::CategoricalRain,
    Variable::CategoricalSnow,
    Variable::CategoricalIcePellets,
    Variable::CategoricalFreezingRain,
    Variable::SnowDepth,
];

/// HRRR hours read on each side of a window.
pub const HRRR_MARGIN_SECONDS: i64 = 3_600;

/// SNODAS daily fields are valid at 06:00 UTC.
pub const SNODAS_VALID_OFFSET_SECONDS: i64 = 6 * 3_600;

/// AWDB days are requested by station-local standard date; Pacific standard time is UTC-8.
pub const AWDB_LOCAL_OFFSET_SECONDS: i64 = 8 * 3_600;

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
    #[error("time window is invalid")]
    InvalidWindow,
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
            // The provider refuses the full element list for three states; asking only for the
            // four hourly elements keeps the response small and accepted.
            path_and_query: "/awdbRestApi/services/v1/stations?stationTriplets=%2A%3AWA%3ASNTL%2C%2A%3AOR%3ASNTL%2C%2A%3AID%3ASNTL&activeOnly=true&returnStationElements=true&elements=TOBS%2CPREC%2CSNWD%2CWTEQ&durations=HOURLY".to_owned(),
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
                    "/awdbRestApi/services/v1/data?stationTriplets=%2A%3A{state}%3ASNTL&elements=TOBS%2CPREC%2CSNWD%2CWTEQ&duration=HOURLY&beginDate={date}%2000%3A00&endDate={date}%2023%3A59&periodRef=END&returnFlags=true"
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

/// The full-region requests a climb's time window needs, in a fixed order without duplicates:
/// for every valid hour from floor(start - 1 h) to ceil(end + 1 h), the nine HRRR fields of the
/// f01 forecast from the run one hour earlier (surface height once, after the first run's
/// fields); SNODAS snow depth for every UTC date d whose 06:00Z field covers part of the window,
/// utc_date(start - 6 h) through utc_date(end - 6 h); and the AWDB station catalog plus the three
/// state chunks for utc_date(start - 8 h) through utc_date(end). Only times are used.
pub fn requests_for_window(
    start_epoch_s: i64,
    end_epoch_s: i64,
) -> Result<Vec<AcquisitionRequest>, PlanError> {
    validate_window(start_epoch_s, end_epoch_s).map_err(|_| PlanError::InvalidWindow)?;
    let mut requests = Vec::new();
    let first_valid = (start_epoch_s - HRRR_MARGIN_SECONDS).div_euclid(3_600) * 3_600;
    let last_valid = ceil_hour(end_epoch_s + HRRR_MARGIN_SECONDS);
    let mut valid = first_valid;
    while valid <= last_valid {
        let run = valid - 3_600;
        let (date, hour) = date_hour(run)?;
        for variable in HRRR_HOURLY_VARIABLES {
            push_unique(&mut requests, hrrr_request(&date, hour, variable));
        }
        if valid == first_valid {
            push_unique(
                &mut requests,
                hrrr_request(&date, hour, Variable::SurfaceHeight),
            );
        }
        valid += 3_600;
    }
    for date in dates(
        start_epoch_s - SNODAS_VALID_OFFSET_SECONDS,
        end_epoch_s - SNODAS_VALID_OFFSET_SECONDS,
    )? {
        push_unique(&mut requests, snodas_request(&date));
    }
    for date in dates(start_epoch_s - AWDB_LOCAL_OFFSET_SECONDS, end_epoch_s)? {
        for request in awdb_requests(&date) {
            push_unique(&mut requests, request);
        }
    }
    Ok(requests)
}

/// The daily scheduled ingestion: SNODAS for `today` and AWDB (catalog and three chunks) for
/// the day before. HRRR is never fetched on a schedule.
pub fn daily_requests(today: &CalendarDate) -> Result<Vec<AcquisitionRequest>, PlanError> {
    let date = parse_date(today)?;
    let yesterday = date.previous_day().ok_or(PlanError::InvalidWindow)?;
    let yesterday = calendar_date(yesterday)?;
    let mut requests = vec![snodas_request(today)];
    requests.extend(awdb_requests(&yesterday));
    Ok(requests)
}

/// The UTC calendar date of an epoch second.
pub fn utc_date(epoch_s: i64) -> Result<CalendarDate, PlanError> {
    Ok(date_hour(epoch_s)?.0)
}

fn ceil_hour(epoch_s: i64) -> i64 {
    let floor = epoch_s.div_euclid(3_600) * 3_600;
    if floor == epoch_s {
        floor
    } else {
        floor + 3_600
    }
}

fn date_hour(epoch_s: i64) -> Result<(CalendarDate, Hour), PlanError> {
    let instant =
        OffsetDateTime::from_unix_timestamp(epoch_s).map_err(|_| PlanError::InvalidWindow)?;
    let date = calendar_date(instant.date())?;
    let hour = Hour::new(instant.hour()).map_err(|_| PlanError::InvalidWindow)?;
    Ok((date, hour))
}

fn calendar_date(date: Date) -> Result<CalendarDate, PlanError> {
    CalendarDate::parse(format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    ))
    .map_err(|_| PlanError::InvalidWindow)
}

fn parse_date(date: &CalendarDate) -> Result<Date, PlanError> {
    let text = date.as_str();
    let year = text[0..4]
        .parse::<i32>()
        .map_err(|_| PlanError::InvalidWindow)?;
    let month = text[5..7]
        .parse::<u8>()
        .map_err(|_| PlanError::InvalidWindow)?;
    let day = text[8..10]
        .parse::<u8>()
        .map_err(|_| PlanError::InvalidWindow)?;
    let month = time::Month::try_from(month).map_err(|_| PlanError::InvalidWindow)?;
    Date::from_calendar_date(year, month, day).map_err(|_| PlanError::InvalidWindow)
}

fn dates(start_epoch_s: i64, end_epoch_s: i64) -> Result<Vec<CalendarDate>, PlanError> {
    let first = OffsetDateTime::from_unix_timestamp(start_epoch_s)
        .map_err(|_| PlanError::InvalidWindow)?
        .date();
    let last = OffsetDateTime::from_unix_timestamp(end_epoch_s)
        .map_err(|_| PlanError::InvalidWindow)?
        .date();
    let mut output = Vec::new();
    let mut date = first;
    while date <= last {
        output.push(calendar_date(date)?);
        date = date
            .checked_add(Duration::days(1))
            .ok_or(PlanError::InvalidWindow)?;
    }
    Ok(output)
}

fn push_unique(requests: &mut Vec<AcquisitionRequest>, request: AcquisitionRequest) {
    if !requests.contains(&request) {
        requests.push(request);
    }
}

fn hrrr_request(date: &CalendarDate, hour: Hour, variable: Variable) -> AcquisitionRequest {
    AcquisitionRequest {
        version: Version1,
        provider: Provider::Noaa,
        product: Product::Hrrr,
        source_version: SourceVersion::HrrrV1,
        date: date.clone(),
        hour: Some(hour),
        variable,
        fixed_region: FixedRegion::Conus,
        chunk: None,
    }
}

fn snodas_request(date: &CalendarDate) -> AcquisitionRequest {
    AcquisitionRequest {
        version: Version1,
        provider: Provider::Nohrsc,
        product: Product::Snodas,
        source_version: SourceVersion::G02158V1,
        date: date.clone(),
        hour: None,
        variable: Variable::SnowDepth,
        fixed_region: FixedRegion::Conus,
        chunk: None,
    }
}

fn awdb_requests(date: &CalendarDate) -> Vec<AcquisitionRequest> {
    let request = |variable, chunk| AcquisitionRequest {
        version: Version1,
        provider: Provider::Nrcs,
        product: Product::Awdb,
        source_version: SourceVersion::AwdbV1,
        date: date.clone(),
        hour: None,
        variable,
        fixed_region: FixedRegion::PnwV1,
        chunk,
    };
    vec![
        request(Variable::StationCatalog, None),
        request(Variable::StationObservations, Some(1)),
        request(Variable::StationObservations, Some(2)),
        request(Variable::StationObservations, Some(3)),
    ]
}
