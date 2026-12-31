//! Enrichment core: one climb's stored analysis profile plus the weather cache become a private
//! weather snapshot. Pure apart from cache reads, so tests run it over an in-memory cache with
//! synthetic decoded fields.

use crate::{
    acquire::native_validity,
    decode::{FieldDecoder, hrrr_field_kind},
    document,
    s3_cache::sha256_hex,
    time_util::instant,
};
use climb_weather::{
    alignment::{IntervalValue, TimedValue},
    cache::{CacheCoordinator, CacheKeys, CacheStore, StateError, StoreError},
    contracts::{
        acquisition::{AcquisitionRequest, Product, Variable},
        cache::Sha256,
        time::UtcInstant,
        weather::PrivateWeatherSnapshot,
        weather_item::{WeatherItemState, WeatherSummary},
    },
    coverage::{Coverage, track_coverage},
    engine::{
        DecodedProvenance, DecodedWeatherFields, DepthField, DepthUnit, EngineError,
        GridCellWeather, ModelPrecipitation, SourceMetadata, StationSelectionOutcome,
        StationWeatherFields, TemperatureField, TemperatureUnit, TrackInterval, build_from_decoded,
    },
    precipitation::ModelPhaseFlags,
    source::{
        awdb::{AwdbCatalog, AwdbCatalogParser, AwdbChunk, AwdbChunkParser, AwdbRecord},
        hrrr::HrrrExpected,
        plan::{AWDB_HOST, HRRR_HOST, NOHRSC_HOST},
        requests_for_window,
    },
    spatial::{
        NearestStation, SnodasCell, SnodasGrid, StationCandidate, StationSelector, haversine_m,
        nearest_hrrr_cell,
    },
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub const STATION_MAX_DISTANCE_M: f64 = 25_000.0;
pub const STATION_MAX_ELEVATION_MISMATCH_M: f64 = 1_000.0;
const METRES_PER_MILE: f64 = 1_609.344;
const METRES_PER_FOOT: f64 = 0.3048;
/// Cell id for a point without an HRRR or SNODAS cell; no decoded field uses it.
const NO_CELL: u64 = u64::MAX;
/// From this receive of an enrichment message on, missing HRRR or SNODAS objects no longer make
/// it wait: the snapshot is built from what is cached (the queue's maxReceiveCount is 12).
pub const PROCEED_WITH_MISSING_FROM_RECEIVE: u32 = 10;

pub struct EnrichInput<'a> {
    /// The stored analysis result (`results/<sub>/<id>.json`), None when it does not exist.
    pub result_json: Option<&'a [u8]>,
    pub weather_build: &'a str,
    pub now: UtcInstant,
    /// Build from what the cache holds even when HRRR or SNODAS objects are missing (the last
    /// receives of a message), instead of waiting.
    pub proceed_with_missing: bool,
}

#[derive(Debug)]
pub enum EnrichOutcome {
    NotApplicable,
    OutsideCoverage,
    WaitingCache {
        missing: usize,
    },
    Snapshot {
        snapshot: Box<PrivateWeatherSnapshot>,
        state: WeatherItemState,
        summary: WeatherSummary,
        missing: usize,
    },
}

#[derive(Debug, Error)]
pub enum EnrichError {
    #[error("stored analysis result is malformed")]
    MalformedResult,
    #[error("the climb lasts longer than one acquisition window")]
    WindowTooLong,
    #[error("weather cache is unavailable")]
    CacheUnavailable,
    #[error("weather cache object is invalid")]
    CacheInvalid,
    #[error("required weather sources are missing")]
    SourcesMissing,
    #[error("weather source could not be decoded")]
    Decode(&'static str),
    #[error("weather snapshot could not be built")]
    Engine(EngineError),
}

impl EnrichError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::MalformedResult => "RESULT_MALFORMED",
            Self::WindowTooLong => "WINDOW_TOO_LONG",
            Self::CacheUnavailable => "CACHE_UNAVAILABLE",
            Self::CacheInvalid => "CACHE_INVALID",
            Self::SourcesMissing => "SOURCES_MISSING",
            Self::Decode(code) => code,
            Self::Engine(EngineError::InvalidInterval) => "ENGINE_INVALID_INTERVAL",
            Self::Engine(EngineError::NonMonotonic) => "ENGINE_NON_MONOTONIC",
            Self::Engine(EngineError::Alignment) => "ENGINE_ALIGNMENT",
            Self::Engine(EngineError::InvalidValue) => "ENGINE_INVALID_VALUE",
            Self::Engine(EngineError::InvalidProvenance) => "ENGINE_INVALID_PROVENANCE",
            Self::Engine(EngineError::InvalidStationSelection) => "ENGINE_STATION_SELECTION",
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(self, Self::CacheUnavailable)
    }
}

#[derive(Deserialize)]
struct StoredResult {
    start_epoch: Option<f64>,
    end_epoch: Option<f64>,
    #[serde(default)]
    profile: Option<Vec<ProfilePoint>>,
}

/// One analysis profile sample: t minutes from `start_epoch`, d miles, e feet.
#[derive(Deserialize)]
struct ProfilePoint {
    t: f64,
    d: f64,
    e: Option<f64>,
    lat: Option<f64>,
    lon: Option<f64>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    phase: String,
}

/// One track interval between consecutive profile samples, before source cells are chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntervalGeometry {
    pub start_epoch_s: i64,
    pub end_epoch_s: i64,
    pub start_distance_m: f64,
    pub end_distance_m: f64,
    pub lat: f64,
    pub lon: f64,
    pub elevation_m: Option<f64>,
    pub filled: bool,
    pub gap_before: bool,
    pub pass: u16,
}

pub enum ParsedProfile {
    NotApplicable,
    Track {
        positions: Vec<(f64, f64)>,
        intervals: Vec<IntervalGeometry>,
        /// The acquisition window: floor(start_epoch) to ceil(end_epoch) of the stored result
        /// (the window the API sends to the acquisition queue), widened to the intervals.
        window: (i64, i64),
    },
}

/// Builds track intervals from the stored profile: epoch = start_epoch + t * 60 s; distance and
/// elevation in metres; filled when the interval is a pause or a filled-in gap; a gap before
/// and after each pause; pass 1 on the descent, 0 before it.
pub fn parse_profile(result_json: &[u8]) -> Result<ParsedProfile, EnrichError> {
    let result: StoredResult =
        serde_json::from_slice(result_json).map_err(|_| EnrichError::MalformedResult)?;
    let (Some(start_epoch), Some(profile)) = (result.start_epoch, result.profile) else {
        return Ok(ParsedProfile::NotApplicable);
    };
    if !start_epoch.is_finite() {
        return Err(EnrichError::MalformedResult);
    }
    let positions = profile
        .iter()
        .filter_map(|point| Some((point.lat?, point.lon?)))
        .collect::<Vec<_>>();
    let mut intervals = Vec::new();
    let mut gap_pending = false;
    let mut previous_end = None;
    for pair in profile.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let epoch = |point: &ProfilePoint| (start_epoch + point.t * 60.0).round();
        let (start, end) = (epoch(a), epoch(b));
        let usable = [a.t, a.d, b.t, b.d].iter().all(|value| value.is_finite())
            && start.is_finite()
            && end.is_finite()
            && end > start
            && start.abs() < 1e15;
        let (Some(a_lat), Some(a_lon), Some(b_lat), Some(b_lon)) = (a.lat, a.lon, b.lat, b.lon)
        else {
            gap_pending = true;
            continue;
        };
        if !usable {
            gap_pending = true;
            continue;
        }
        let (start, end) = (start as i64, end as i64);
        if previous_end.is_some_and(|previous| start < previous) {
            gap_pending = true;
            continue;
        }
        let pause = a.state == "pause";
        let elevation = match (a.e, b.e) {
            (Some(left), Some(right)) => Some((left + right) / 2.0),
            (Some(value), None) | (None, Some(value)) => Some(value),
            (None, None) => None,
        }
        .filter(|value| value.is_finite())
        .map(|feet| feet * METRES_PER_FOOT);
        let start_distance_m = a.d * METRES_PER_MILE;
        intervals.push(IntervalGeometry {
            start_epoch_s: start,
            end_epoch_s: end,
            start_distance_m,
            end_distance_m: (b.d * METRES_PER_MILE).max(start_distance_m),
            lat: (a_lat + b_lat) / 2.0,
            lon: (a_lon + b_lon) / 2.0,
            elevation_m: elevation,
            filled: pause || a.state == "fill",
            gap_before: gap_pending || pause,
            pass: u16::from(a.phase == "descent"),
        });
        gap_pending = pause;
        previous_end = Some(end);
    }
    if intervals.is_empty() {
        return Ok(ParsedProfile::NotApplicable);
    }
    let first = intervals[0].start_epoch_s;
    let last = intervals[intervals.len() - 1].end_epoch_s;
    let stored_end = result
        .end_epoch
        .filter(|end| end.is_finite() && end.abs() < 1e15)
        .map_or(last, |end| end.ceil() as i64);
    let window = (
        (start_epoch.floor() as i64).min(first),
        stored_end.max(last),
    );
    Ok(ParsedProfile::Track {
        positions,
        intervals,
        window,
    })
}

fn read<S: CacheStore>(
    coordinator: &CacheCoordinator<S>,
    request: &AcquisitionRequest,
) -> Result<Option<Vec<u8>>, EnrichError> {
    match coordinator.read_complete(request) {
        Ok(bytes) => Ok(bytes),
        Err(StateError::Store(StoreError::Backend)) => Err(EnrichError::CacheUnavailable),
        Err(_) => Err(EnrichError::CacheInvalid),
    }
}

fn present<S: CacheStore>(
    coordinator: &CacheCoordinator<S>,
    request: &AcquisitionRequest,
) -> Result<bool, EnrichError> {
    let key = CacheKeys::manifest(request).map_err(|_| EnrichError::CacheInvalid)?;
    coordinator
        .store()
        .head(&key)
        .map(|head| head.is_some())
        .map_err(|_| EnrichError::CacheUnavailable)
}

fn hrrr_slot(variable: Variable) -> Option<usize> {
    Some(match variable {
        Variable::Temperature2m => 0,
        Variable::WindU10m => 1,
        Variable::WindV10m => 2,
        Variable::Precipitation1h => 3,
        Variable::CategoricalRain => 4,
        Variable::CategoricalSnow => 5,
        Variable::CategoricalIcePellets => 6,
        Variable::CategoricalFreezingRain => 7,
        Variable::SnowDepth => 8,
        Variable::SurfaceHeight => 9,
        _ => return None,
    })
}

/// Values of one HRRR field per valid hour, in the order of the track's unique cells.
type HourlyValues = BTreeMap<i64, Vec<f32>>;

fn combined_sha(parts: &[String]) -> Result<Sha256, EnrichError> {
    Sha256::parse(sha256_hex(parts.concat().as_bytes())).map_err(|_| EnrichError::CacheInvalid)
}

/// What the snapshot provenance says about one source besides its checksums and validity.
struct SourceSpec {
    product: &'static str,
    source_version: &'static str,
    spatial_resolution_m: Option<f64>,
    temporal_resolution_s: u32,
    cache_prefix: &'static str,
    host: &'static str,
    limitation: &'static str,
}

const HRRR_SPEC: SourceSpec = SourceSpec {
    product: "HRRR",
    source_version: "hrrr-v1",
    spatial_resolution_m: Some(3_000.0),
    temporal_resolution_s: 3_600,
    cache_prefix: "weather-cache/noaa/hrrr/hrrr-v1/conus",
    host: HRRR_HOST,
    limitation: "one-hour forecasts (f01) of the hourly runs on a 3 km grid",
};

const SNODAS_SPEC: SourceSpec = SourceSpec {
    product: "SNODAS",
    source_version: "g02158-v1",
    spatial_resolution_m: Some(1_000.0),
    temporal_resolution_s: 86_400,
    cache_prefix: "weather-cache/nohrsc/snodas/g02158-v1/conus",
    host: NOHRSC_HOST,
    limitation: "daily 06:00Z snow analysis on a 1 km grid",
};

const AWDB_SPEC: SourceSpec = SourceSpec {
    product: "AWDB",
    source_version: "awdb-v1",
    spatial_resolution_m: None,
    temporal_resolution_s: 3_600,
    cache_prefix: "weather-cache/nrcs/awdb-v1/pnw-v1",
    host: AWDB_HOST,
    limitation: "SNOTEL stations within 25 km and 1,000 m of the track",
};

fn metadata(
    spec: &SourceSpec,
    checksums: &[String],
    valid: (i64, i64),
) -> Result<SourceMetadata, EnrichError> {
    Ok(SourceMetadata {
        product: spec.product.to_owned(),
        source_version: spec.source_version.to_owned(),
        source_sha256: combined_sha(checksums)?,
        normalized_sha256: None,
        native_valid_from: instant(valid.0).ok_or(EnrichError::CacheInvalid)?,
        native_valid_to: instant(valid.1).ok_or(EnrichError::CacheInvalid)?,
        spatial_resolution_m: spec.spatial_resolution_m,
        temporal_resolution_s: spec.temporal_resolution_s,
        cache_object: Some(spec.cache_prefix.to_owned()),
        source_url: Some(format!("https://{}", spec.host)),
        limitations: vec![spec.limitation.to_owned()],
    })
}

struct AwdbSources {
    catalog: AwdbCatalog,
    chunk: AwdbChunk,
    increments: Vec<climb_weather::source::awdb::PrecipitationIncrement>,
    checksums: Vec<String>,
    valid: (i64, i64),
}

fn awdb_sources<S: CacheStore>(
    coordinator: &CacheCoordinator<S>,
    requests: &[&AcquisitionRequest],
    notes: &mut Vec<String>,
) -> Result<Option<AwdbSources>, EnrichError> {
    let mut documents = Vec::new();
    let mut checksums = Vec::new();
    let mut valid: Option<(i64, i64)> = None;
    for request in requests {
        let Some(bytes) = read(coordinator, request)? else {
            notes.push("awdb_not_cached".to_owned());
            return Ok(None);
        };
        checksums.push(sha256_hex(&bytes));
        if let Some(range) = native_validity(request) {
            valid = Some(valid.map_or(range, |(from, to)| (from.min(range.0), to.max(range.1))));
        }
        documents.push((request.variable == Variable::StationCatalog, bytes));
    }
    // The latest day's catalog lists the stations; it also gives each station's time zone,
    // which the data documents leave out.
    let Some(catalog) = documents
        .iter()
        .rev()
        .find(|(is_catalog, _)| *is_catalog)
        .map(|(_, bytes)| AwdbCatalogParser::parse(bytes))
    else {
        notes.push("awdb_not_cached".to_owned());
        return Ok(None);
    };
    let Ok(catalog) = catalog else {
        notes.push("awdb_decode_failed".to_owned());
        return Ok(None);
    };
    let timezones = catalog
        .stations
        .iter()
        .map(|station| (station.station_id.clone(), station.timezone.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut records = Vec::new();
    let mut seen = BTreeSet::new();
    for (_, bytes) in documents.iter().filter(|(is_catalog, _)| !*is_catalog) {
        let Ok(chunk) =
            AwdbChunkParser::parse_with_timezones(bytes, |station| timezones.get(station).cloned())
        else {
            notes.push("awdb_decode_failed".to_owned());
            return Ok(None);
        };
        for record in chunk.records {
            let key = match &record {
                AwdbRecord::Available { observation } => Some((
                    observation.station_id.clone(),
                    observation.element,
                    observation.utc_epoch_second,
                )),
                AwdbRecord::Unavailable { .. } => None,
            };
            if key.is_none_or(|key| seen.insert(key)) {
                records.push(record);
            }
        }
    }
    let Some(valid) = valid else {
        notes.push("awdb_not_cached".to_owned());
        return Ok(None);
    };
    let chunk = AwdbChunk { records };
    let Ok(increments) = AwdbChunkParser::precipitation_increments(&chunk, &[]) else {
        notes.push("awdb_decode_failed".to_owned());
        return Ok(None);
    };
    Ok(Some(AwdbSources {
        catalog,
        chunk,
        increments,
        checksums,
        valid,
    }))
}

/// Runs the enrichment for one climb.
pub fn enrich<S: CacheStore, D: FieldDecoder>(
    store: S,
    decoder: &D,
    input: &EnrichInput<'_>,
) -> Result<EnrichOutcome, EnrichError> {
    let Some(result_json) = input.result_json else {
        return Ok(EnrichOutcome::NotApplicable);
    };
    let (positions, geometry, (window_start, window_end)) = match parse_profile(result_json)? {
        ParsedProfile::NotApplicable => return Ok(EnrichOutcome::NotApplicable),
        ParsedProfile::Track {
            positions,
            intervals,
            window,
        } => (positions, intervals, window),
    };
    if track_coverage(&positions) == Coverage::Outside {
        return Ok(EnrichOutcome::OutsideCoverage);
    }
    let requests =
        requests_for_window(window_start, window_end).map_err(|_| EnrichError::WindowTooLong)?;
    let coordinator = CacheCoordinator::new(store);
    let mut missing = 0;
    let mut present_requests = Vec::new();
    for request in requests
        .iter()
        .filter(|request| request.product != Product::Awdb)
    {
        if present(&coordinator, request)? {
            present_requests.push(request);
        } else {
            missing += 1;
        }
    }
    if missing > 0 && !input.proceed_with_missing {
        return Ok(EnrichOutcome::WaitingCache { missing });
    }
    let has = |product, variable| {
        present_requests
            .iter()
            .any(|request| request.product == product && request.variable == variable)
    };
    if !has(Product::Hrrr, Variable::Temperature2m) || !has(Product::Snodas, Variable::SnowDepth) {
        return Err(EnrichError::SourcesMissing);
    }
    let mut notes = Vec::new();
    if missing > 0 {
        notes.push(format!("sources_missing:{missing}"));
    }

    // HRRR: one cell per interval; decode each cached message once, keep only those cells.
    let hrrr_cells = geometry
        .iter()
        .map(|interval| nearest_hrrr_cell(interval.lat, interval.lon))
        .collect::<Vec<_>>();
    let cell_ids = hrrr_cells
        .iter()
        .flatten()
        .map(|cell| cell.cell_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let mut hourly: Vec<HourlyValues> = vec![BTreeMap::new(); 10];
    let mut hrrr_checksums = Vec::new();
    let mut hrrr_valid: Option<(i64, i64)> = None;
    for request in present_requests
        .iter()
        .filter(|request| request.product == Product::Hrrr)
    {
        let (Some(slot), Some(kind), Some((run, valid))) = (
            hrrr_slot(request.variable),
            hrrr_field_kind(request.variable),
            native_validity(request),
        ) else {
            return Err(EnrichError::CacheInvalid);
        };
        let Some(bytes) = read(&coordinator, request)? else {
            continue;
        };
        let values = decoder
            .hrrr_cells(
                &bytes,
                HrrrExpected {
                    field: kind,
                    valid_at_epoch_second: valid,
                },
                &cell_ids,
            )
            .map_err(|_| EnrichError::Decode("HRRR_DECODE_FAILED"))?;
        hrrr_checksums.push(sha256_hex(&bytes));
        hrrr_valid =
            Some(hrrr_valid.map_or((run, valid), |(from, to)| (from.min(run), to.max(valid))));
        hourly[slot].insert(valid, values);
    }
    let hrrr_valid = hrrr_valid.ok_or(EnrichError::SourcesMissing)?;

    // SNODAS: the grid comes from the first decoded header; later days must match it.
    let mut grid: Option<SnodasGrid> = None;
    let mut snodas_cells: Vec<Option<SnodasCell>> = Vec::new();
    let mut snodas_fields: BTreeMap<u64, DepthField> = BTreeMap::new();
    let mut snodas_checksums = Vec::new();
    let mut snodas_valid: Option<(i64, i64)> = None;
    for request in present_requests
        .iter()
        .filter(|request| request.product == Product::Snodas)
    {
        let Some(bytes) = read(&coordinator, request)? else {
            continue;
        };
        let raster = decoder
            .snodas(&bytes)
            .map_err(|_| EnrichError::Decode("SNODAS_DECODE_FAILED"))?;
        let day_grid = SnodasGrid::from_header(&raster.header)
            .map_err(|_| EnrichError::Decode("SNODAS_GRID_INVALID"))?;
        match grid {
            None => {
                snodas_cells = geometry
                    .iter()
                    .map(|interval| day_grid.cell(interval.lat, interval.lon))
                    .collect();
                grid = Some(day_grid);
            }
            Some(existing) if existing != day_grid => {
                return Err(EnrichError::Decode("SNODAS_GRID_CHANGED"));
            }
            Some(_) => {}
        }
        let valid_at = crate::time_util::epoch_of(&raster.header.valid_at)
            .ok_or(EnrichError::Decode("SNODAS_DECODE_FAILED"))?;
        let mut done = BTreeSet::new();
        for cell in snodas_cells.iter().flatten() {
            if !done.insert(cell.cell_id) {
                continue;
            }
            let value = raster
                .cell(cell.row, cell.column)
                .map_err(|_| EnrichError::Decode("SNODAS_DECODE_FAILED"))?;
            let field = snodas_fields.entry(cell.cell_id).or_insert(DepthField {
                unit: DepthUnit::Metres,
                samples: Vec::new(),
            });
            if let Some(value) = value {
                field.samples.push(TimedValue {
                    epoch_s: valid_at,
                    value,
                });
            }
        }
        snodas_checksums.push(sha256_hex(&bytes));
        if let Some(range) = native_validity(request) {
            snodas_valid =
                Some(snodas_valid.map_or(range, |(from, to)| (from.min(range.0), to.max(range.1))));
        }
    }
    let snodas_valid = snodas_valid.ok_or(EnrichError::SourcesMissing)?;
    for field in snodas_fields.values_mut() {
        field.samples.sort_by_key(|sample| sample.epoch_s);
    }

    // AWDB: optional. Missing or undecodable station data leaves station selection unattempted.
    let awdb_requests = requests
        .iter()
        .filter(|request| request.product == Product::Awdb)
        .collect::<Vec<_>>();
    let awdb = awdb_sources(&coordinator, &awdb_requests, &mut notes)?;
    let selector = NearestStation {
        maximum_distance_m: STATION_MAX_DISTANCE_M,
        maximum_elevation_mismatch_m: STATION_MAX_ELEVATION_MISMATCH_M,
    };
    let mut station_keys: BTreeMap<String, u64> = BTreeMap::new();

    // Grid cells with their decoded series.
    let mut cells = BTreeMap::new();
    let mut terrain = BTreeMap::new();
    for (position, cell_id) in cell_ids.iter().enumerate() {
        let series = |slot: usize| {
            hourly[slot]
                .iter()
                .filter_map(|(valid, values)| {
                    values.get(position).map(|value| TimedValue {
                        epoch_s: *valid,
                        value: f64::from(*value),
                    })
                })
                .collect::<Vec<_>>()
        };
        let flag = |slot: usize, valid: i64| {
            hourly[slot]
                .get(&valid)
                .and_then(|values| values.get(position))
                .map(|value| *value >= 0.5)
        };
        let precipitation = hourly[3]
            .iter()
            .filter_map(|(valid, values)| {
                let amount = f64::from(*values.get(position)?);
                let flags = match (
                    flag(4, *valid),
                    flag(5, *valid),
                    flag(6, *valid),
                    flag(7, *valid),
                ) {
                    (Some(rain), Some(snow), Some(ice_pellets), Some(freezing_rain)) => {
                        Some(ModelPhaseFlags {
                            rain,
                            snow,
                            ice_pellets,
                            freezing_rain,
                        })
                    }
                    _ => None,
                };
                Some(IntervalValue {
                    start_epoch_s: valid - 3_600,
                    end_epoch_s: *valid,
                    value: ModelPrecipitation {
                        amount_mm: amount,
                        flags,
                    },
                })
            })
            .collect::<Vec<_>>();
        if let Some(height) = hourly[9]
            .values()
            .next()
            .and_then(|values| values.get(position))
        {
            terrain.insert(*cell_id, f64::from(*height));
        }
        cells.insert(
            *cell_id,
            GridCellWeather {
                temperature: TemperatureField {
                    unit: TemperatureUnit::Kelvin,
                    samples: series(0),
                },
                wind_u_mps: series(1),
                wind_v_mps: series(2),
                precipitation,
                hrrr_snow_depth: DepthField {
                    unit: DepthUnit::Metres,
                    samples: series(8),
                },
            },
        );
    }
    if !terrain.is_empty() && terrain.len() < cell_ids.len() {
        notes.push("hrrr_terrain_partial".to_owned());
    } else if terrain.is_empty() {
        notes.push("hrrr_terrain_missing".to_owned());
    }

    // Track intervals with their source cells and station.
    let mut track = Vec::with_capacity(geometry.len());
    for (index, interval) in geometry.iter().enumerate() {
        let hrrr = hrrr_cells[index];
        let snodas = snodas_cells.get(index).copied().flatten();
        let hrrr_mismatch = match (
            interval.elevation_m,
            hrrr.and_then(|cell| terrain.get(&cell.cell_id)),
        ) {
            (Some(route), Some(model)) => route - model,
            _ => 0.0,
        };
        let mut station = (None, None, None, StationSelectionOutcome::NotAttempted);
        if let Some(awdb) = &awdb {
            station.3 = StationSelectionOutcome::NoStationInBounds;
            if let Some(route) = interval.elevation_m {
                let candidates = awdb
                    .catalog
                    .stations
                    .iter()
                    .filter_map(|candidate| {
                        let (lat, lon) = candidate.position?;
                        Some(StationCandidate {
                            station_id: &candidate.station_id,
                            distance_m: haversine_m(interval.lat, interval.lon, lat, lon),
                            elevation_mismatch_m: route - candidate.elevation_m,
                        })
                    })
                    .filter(|candidate| candidate.distance_m <= STATION_MAX_DISTANCE_M)
                    .collect::<Vec<_>>();
                if let Ok(selected) = selector.select(&candidates) {
                    let next = station_keys.len() as u64;
                    let key = *station_keys
                        .entry(selected.station_id.to_owned())
                        .or_insert(next);
                    station = (
                        Some(key),
                        Some(selected.distance_m),
                        Some(selected.elevation_mismatch_m),
                        StationSelectionOutcome::Selected,
                    );
                }
            }
        }
        track.push(TrackInterval {
            start_epoch_s: interval.start_epoch_s,
            end_epoch_s: interval.end_epoch_s,
            start_distance_m: interval.start_distance_m,
            end_distance_m: interval.end_distance_m,
            hrrr_cell_distance_m: hrrr.map_or(0.0, |cell| cell.distance_m),
            hrrr_elevation_mismatch_m: hrrr_mismatch,
            snodas_cell_distance_m: snodas.map_or(0.0, |cell| cell.distance_m),
            station_distance_m: station.1,
            station_elevation_mismatch_m: station.2,
            filled: interval.filled,
            gap_before: interval.gap_before,
            pass: interval.pass,
            hrrr_cell_id: hrrr.map_or(NO_CELL, |cell| cell.cell_id),
            snodas_cell_id: snodas.map_or(NO_CELL, |cell| cell.cell_id),
            station_key: station.0,
            station_selection: station.3,
        });
    }

    let mut stations = BTreeMap::new();
    let coverage = (window_start - 3_600, window_end + 3_600);
    if let Some(awdb) = &awdb {
        for (station_id, key) in &station_keys {
            let fields = StationWeatherFields::from_awdb(
                station_id,
                &awdb.chunk,
                &awdb.increments,
                coverage.0,
                coverage.1,
            )
            .map_err(EnrichError::Engine)?;
            stations.insert(*key, fields);
        }
    }

    let provenance = DecodedProvenance {
        weather_build: input.weather_build.to_owned(),
        hrrr: metadata(&HRRR_SPEC, &hrrr_checksums, hrrr_valid)?,
        snodas: metadata(&SNODAS_SPEC, &snodas_checksums, snodas_valid)?,
        awdb: awdb
            .as_ref()
            .map(|awdb| metadata(&AWDB_SPEC, &awdb.checksums, awdb.valid))
            .transpose()?,
    };
    let fields = DecodedWeatherFields {
        cells,
        snodas_cells: snodas_fields,
        stations,
        provenance,
    };
    let mut snapshot =
        build_from_decoded(input.now.clone(), &track, &fields).map_err(EnrichError::Engine)?;
    snapshot.provenance.internal_errors.extend(notes);
    let (state, summary) = document::summarize(&snapshot.owner);
    Ok(EnrichOutcome::Snapshot {
        snapshot: Box::new(snapshot),
        state,
        summary,
        missing,
    })
}
