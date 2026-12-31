use crate::output;
use climb_weather::{
    alignment::{IntervalValue, TimedValue},
    cache::CacheKeys,
    contracts::{
        acquisition::AcquisitionRequest,
        cache::Sha256 as ContractSha256,
        time::UtcInstant,
        weather::{ReasonCode, SourceOutcome},
    },
    engine::{
        DecodedProvenance, DecodedWeatherFields, DepthField, DepthUnit, EngineError,
        GridCellWeather, ModelPrecipitation, SourceMetadata, StationPrecipitation,
        StationSelectionOutcome, StationUnavailable, StationWeatherFields, TemperatureField,
        TemperatureUnit, TrackInterval, build_from_decoded,
    },
    precipitation::ModelPhaseFlags,
    source::{
        awdb::{AwdbCatalogParser, AwdbChunkParser, AwdbElement},
        hrrr::{GribRsDecoder, HrrrDecoder, HrrrExpected, HrrrFieldKind},
        plan_acquisition,
        snodas::SnodasDecoder,
    },
};
use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const SYNTHETIC_SNODAS_ROWS: usize = 3_351;
const SYNTHETIC_SNODAS_COLUMNS: usize = 6_935;
const SYNTHETIC_SNODAS_CELLS: usize = SYNTHETIC_SNODAS_ROWS * SYNTHETIC_SNODAS_COLUMNS;
const SYNTHETIC_SNODAS_BYTES: usize = SYNTHETIC_SNODAS_CELLS * 2;
const BENCHMARK_LOOKUPS: usize = 4_096;

#[derive(Debug)]
pub struct CliError(pub &'static str);

type Result<T> = std::result::Result<T, CliError>;

fn argument(args: &[String], name: &str) -> Result<String> {
    let position = args
        .iter()
        .position(|value| value == name)
        .ok_or(CliError("missing_argument"))?;
    args.get(position + 1)
        .cloned()
        .ok_or(CliError("missing_argument"))
}

fn read_open_file_bounded(file: fs::File, metadata: fs::Metadata, maximum: u64) -> Result<Vec<u8>> {
    if !metadata.is_file() || metadata.len() > maximum {
        return Err(CliError("input_bound"));
    }
    let limit = maximum
        .checked_add(1)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(CliError("input_bound"))?;
    let mut bytes = Vec::with_capacity(limit);
    file.take(limit as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| CliError("input_read"))?;
    if bytes.len() > maximum as usize {
        return Err(CliError("input_bound"));
    }
    Ok(bytes)
}

fn read_bounded(path: &Path, maximum: u64) -> Result<Vec<u8>> {
    // Local input symlinks are intentional. Opening once binds the type, size,
    // and capped read to one descriptor even if the path is replaced or grows.
    let file = fs::File::open(path).map_err(|_| CliError("input_read"))?;
    let metadata = file.metadata().map_err(|_| CliError("input_read"))?;
    read_open_file_bounded(file, metadata, maximum)
}

#[derive(Serialize)]
struct PlanOutput<'a> {
    schema: u8,
    provider: &'a str,
    object_count: usize,
    identities: Vec<PlanIdentity<'a>>,
}

#[derive(Serialize)]
struct PlanIdentity<'a> {
    method: &'a str,
    host: &'a str,
    path_and_query: &'a str,
    range_start: Option<u64>,
    range_end_inclusive: Option<u64>,
}

fn command_plan(args: &[String]) -> Result<()> {
    let request_path = PathBuf::from(argument(args, "--request")?);
    let json_path = PathBuf::from(argument(args, "--json")?);
    let bytes = read_bounded(&request_path, 64 * 1024)?;
    let request: AcquisitionRequest =
        serde_json::from_slice(&bytes).map_err(|_| CliError("invalid_request"))?;
    let plan = plan_acquisition(&request).map_err(|_| CliError("plan_rejected"))?;
    let identities: Vec<_> = plan
        .objects
        .iter()
        .map(|object| PlanIdentity {
            method: "GET",
            host: object.host,
            path_and_query: &object.path_and_query,
            range_start: object.range.map(|range| range.start),
            range_end_inclusive: object.range.map(|range| range.end_inclusive),
        })
        .collect();
    let provider = match request.provider {
        climb_weather::contracts::acquisition::Provider::Nohrsc => "nohrsc",
        climb_weather::contracts::acquisition::Provider::Nrcs => "nrcs",
        climb_weather::contracts::acquisition::Provider::Noaa => "noaa",
        climb_weather::contracts::acquisition::Provider::Ncei => "ncei",
    };
    output::write_json(
        &json_path,
        &PlanOutput {
            schema: 1,
            provider,
            object_count: identities.len(),
            identities,
        },
    )
    .map_err(CliError)?;
    println!("plan complete");
    Ok(())
}

#[derive(Serialize)]
struct KeyOutput<'a> {
    schema: u8,
    cache_identity: &'a str,
}

fn command_key(args: &[String]) -> Result<()> {
    let request_path = PathBuf::from(argument(args, "--request")?);
    let json_path = PathBuf::from(argument(args, "--json")?);
    let bytes = read_bounded(&request_path, 64 * 1024)?;
    let request: AcquisitionRequest =
        serde_json::from_slice(&bytes).map_err(|_| CliError("invalid_request"))?;
    let key = CacheKeys::source_object(&request).map_err(|_| CliError("key_rejected"))?;
    output::write_json(
        &json_path,
        &KeyOutput {
            schema: 1,
            cache_identity: key.as_str(),
        },
    )
    .map_err(CliError)?;
    println!("key complete");
    Ok(())
}

#[derive(Serialize)]
struct ValidationOutput {
    schema: u8,
    valid: bool,
    records: usize,
}

fn command_validate(args: &[String]) -> Result<()> {
    let kind = argument(args, "--kind")?;
    let input = PathBuf::from(argument(args, "--input")?);
    let json = PathBuf::from(argument(args, "--json")?);
    let bytes = read_bounded(&input, 64 * 1024 * 1024)?;
    let records = match kind.as_str() {
        "snodas" => SnodasDecoder::default()
            .decode(bytes.as_slice())
            .map_err(|_| CliError("decode_failed"))?
            .values()
            .len(),
        "awdb-catalog" => AwdbCatalogParser::parse(&bytes)
            .map_err(|_| CliError("decode_failed"))?
            .stations
            .len(),
        "awdb-observations" => AwdbChunkParser::parse(&bytes)
            .map_err(|_| CliError("decode_failed"))?
            .len(),
        _ => return Err(CliError("invalid_kind")),
    };
    output::write_json(
        &json,
        &ValidationOutput {
            schema: 1,
            valid: true,
            records,
        },
    )
    .map_err(CliError)?;
    println!("validation complete");
    Ok(())
}

#[derive(Serialize)]
struct SnodasSummary<'a> {
    schema: u8,
    source_sha256: &'a str,
    rows: usize,
    columns: usize,
    cells: usize,
}

fn command_normalize_snodas(args: &[String]) -> Result<()> {
    let input = PathBuf::from(argument(args, "--input")?);
    let root = PathBuf::from(argument(args, "--output-root")?);
    let bytes = read_bounded(&input, 64 * 1024 * 1024)?;
    let raster = SnodasDecoder::default()
        .decode(bytes.as_slice())
        .map_err(|_| CliError("decode_failed"))?;
    output::safe_output_with(&root, "snodas-v1.bin", |writer| {
        for value in raster.values() {
            writer
                .write_all(&(value.unwrap_or(f64::NAN) as f32).to_le_bytes())
                .map_err(|_| "output_write")?;
        }
        Ok(())
    })
    .map_err(CliError)?;
    let summary = serde_json::to_vec_pretty(&SnodasSummary {
        schema: 1,
        source_sha256: raster.source_sha256.as_str(),
        rows: raster.header.rows,
        columns: raster.header.columns,
        cells: raster.values().len(),
    })
    .map_err(|_| CliError("output_encode"))?;
    output::safe_output(&root, "manifest.json", &summary).map_err(CliError)?;
    println!("normalization complete");
    Ok(())
}

fn command_normalize_awdb(args: &[String]) -> Result<()> {
    let input = PathBuf::from(argument(args, "--input")?);
    let root = PathBuf::from(argument(args, "--output-root")?);
    let bytes = read_bounded(&input, 8 * 1024 * 1024)?;
    let observations = AwdbChunkParser::parse(&bytes).map_err(|_| CliError("decode_failed"))?;
    let normalized =
        serde_json::to_vec_pretty(&observations).map_err(|_| CliError("output_encode"))?;
    output::safe_output(&root, "awdb-v1.json", &normalized).map_err(CliError)?;
    println!("normalization complete");
    Ok(())
}

fn hrrr_kind(value: &str) -> Result<HrrrFieldKind> {
    Ok(match value {
        "temperature-2m" => HrrrFieldKind::Temperature2m,
        "wind-u-10m" => HrrrFieldKind::WindU10m,
        "wind-v-10m" => HrrrFieldKind::WindV10m,
        "precipitation-1h" => HrrrFieldKind::Precipitation1h,
        "categorical-rain" => HrrrFieldKind::CategoricalRain,
        "categorical-snow" => HrrrFieldKind::CategoricalSnow,
        "categorical-ice-pellets" => HrrrFieldKind::CategoricalIcePellets,
        "categorical-freezing-rain" => HrrrFieldKind::CategoricalFreezingRain,
        "snow-depth" => HrrrFieldKind::SnowDepth,
        "surface-height" => HrrrFieldKind::SurfaceHeight,
        _ => return Err(CliError("invalid_field")),
    })
}

#[derive(Serialize)]
struct HrrrSummary {
    schema: u8,
    field: String,
    points: usize,
    minimum: f32,
    maximum: f32,
}

fn command_inspect_hrrr(args: &[String]) -> Result<()> {
    let input = PathBuf::from(argument(args, "--input")?);
    let root = PathBuf::from(argument(args, "--output-root")?);
    let field_name = argument(args, "--field")?;
    let valid_at = argument(args, "--valid-at")?
        .parse::<i64>()
        .map_err(|_| CliError("invalid_time"))?;
    let bytes = read_bounded(&input, 32 * 1024 * 1024)?;
    let field = GribRsDecoder
        .decode(
            &bytes,
            HrrrExpected {
                field: hrrr_kind(&field_name)?,
                valid_at_epoch_second: valid_at,
            },
        )
        .map_err(|_| CliError("decode_failed"))?;
    let minimum = field
        .values
        .iter()
        .copied()
        .min_by(f32::total_cmp)
        .ok_or(CliError("decode_failed"))?;
    let maximum = field
        .values
        .iter()
        .copied()
        .max_by(f32::total_cmp)
        .ok_or(CliError("decode_failed"))?;
    let summary = serde_json::to_vec_pretty(&HrrrSummary {
        schema: 1,
        field: field_name,
        points: field.values.len(),
        minimum,
        maximum,
    })
    .map_err(|_| CliError("output_encode"))?;
    output::safe_output(&root, "hrrr-inspection-v1.json", &summary).map_err(CliError)?;
    println!("inspection complete");
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SegmentDocument {
    version: u8,
    generated_at: UtcInstant,
    track: Vec<TrackDocument>,
    sources: SourceDocument,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackDocument {
    start_epoch_s: i64,
    end_epoch_s: i64,
    start_distance_m: f64,
    end_distance_m: f64,
    hrrr_cell_distance_m: f64,
    hrrr_elevation_mismatch_m: f64,
    snodas_cell_distance_m: f64,
    station_distance_m: Option<f64>,
    station_elevation_mismatch_m: Option<f64>,
    filled: bool,
    gap_before: bool,
    pass: u16,
    hrrr_cell_id: u64,
    snodas_cell_id: u64,
    station_key: Option<u64>,
    station_selection: StationSelectionOutcome,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceDocument {
    cells: BTreeMap<u64, CellDocument>,
    snodas_cells: BTreeMap<u64, TimedFieldDocument>,
    stations: BTreeMap<u64, StationDocument>,
    provenance: ProvenanceDocument,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CellDocument {
    temperature: TimedFieldDocument,
    wind_u_mps: Vec<TimedValueDocument>,
    wind_v_mps: Vec<TimedValueDocument>,
    precipitation: Vec<PrecipitationDocument>,
    hrrr_snow_depth: TimedFieldDocument,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StationDocument {
    station_id: String,
    temperature_c: Vec<TimedValueDocument>,
    precipitation: Vec<StationPrecipitationDocument>,
    snow_depth_mm: Vec<TimedValueDocument>,
    unavailable: Vec<UnavailableDocument>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StationPrecipitationDocument {
    start_epoch_s: i64,
    end_epoch_s: i64,
    amount_mm: f64,
    reset: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnavailableDocument {
    element: AwdbElement,
    start_epoch_s: i64,
    end_epoch_s: i64,
    reason: ReasonCode,
    outcome: SourceOutcome,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProvenanceDocument {
    weather_build: String,
    hrrr: SourceMetadataDocument,
    snodas: SourceMetadataDocument,
    awdb: Option<SourceMetadataDocument>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceMetadataDocument {
    product: String,
    source_version: String,
    source_sha256: ContractSha256,
    normalized_sha256: Option<ContractSha256>,
    native_valid_from: UtcInstant,
    native_valid_to: UtcInstant,
    spatial_resolution_m: Option<f64>,
    temporal_resolution_s: u32,
    cache_object: Option<String>,
    source_url: Option<String>,
    limitations: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimedFieldDocument {
    unit: String,
    samples: Vec<TimedValueDocument>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct TimedValueDocument {
    epoch_s: i64,
    value: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrecipitationDocument {
    start_epoch_s: i64,
    end_epoch_s: i64,
    amount_mm: f64,
    flags: Option<PhaseFlagsDocument>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct PhaseFlagsDocument {
    rain: bool,
    snow: bool,
    ice_pellets: bool,
    freezing_rain: bool,
}

fn timed(samples: Vec<TimedValueDocument>) -> Vec<TimedValue> {
    samples
        .into_iter()
        .map(|sample| TimedValue {
            epoch_s: sample.epoch_s,
            value: sample.value,
        })
        .collect()
}

fn temperature_unit(value: &str) -> Result<TemperatureUnit> {
    match value {
        "kelvin" => Ok(TemperatureUnit::Kelvin),
        "celsius" => Ok(TemperatureUnit::Celsius),
        _ => Err(CliError("invalid_segment_input")),
    }
}

fn depth_unit(value: &str) -> Result<DepthUnit> {
    match value {
        "metres" => Ok(DepthUnit::Metres),
        "millimetres" => Ok(DepthUnit::Millimetres),
        _ => Err(CliError("invalid_segment_input")),
    }
}

fn source_metadata(document: SourceMetadataDocument) -> SourceMetadata {
    SourceMetadata {
        product: document.product,
        source_version: document.source_version,
        source_sha256: document.source_sha256,
        normalized_sha256: document.normalized_sha256,
        native_valid_from: document.native_valid_from,
        native_valid_to: document.native_valid_to,
        spatial_resolution_m: document.spatial_resolution_m,
        temporal_resolution_s: document.temporal_resolution_s,
        cache_object: document.cache_object,
        source_url: document.source_url,
        limitations: document.limitations,
    }
}

fn command_segment(args: &[String]) -> Result<()> {
    let input = PathBuf::from(argument(args, "--input")?);
    let root = PathBuf::from(argument(args, "--output-root")?);
    let bytes = read_bounded(&input, 64 * 1024 * 1024)?;
    let document: SegmentDocument =
        serde_json::from_slice(&bytes).map_err(|_| CliError("invalid_segment_input"))?;
    if document.version != 1 {
        return Err(CliError("invalid_segment_input"));
    }
    let track = document
        .track
        .into_iter()
        .map(|sample| TrackInterval {
            start_epoch_s: sample.start_epoch_s,
            end_epoch_s: sample.end_epoch_s,
            start_distance_m: sample.start_distance_m,
            end_distance_m: sample.end_distance_m,
            hrrr_cell_distance_m: sample.hrrr_cell_distance_m,
            hrrr_elevation_mismatch_m: sample.hrrr_elevation_mismatch_m,
            snodas_cell_distance_m: sample.snodas_cell_distance_m,
            station_distance_m: sample.station_distance_m,
            station_elevation_mismatch_m: sample.station_elevation_mismatch_m,
            filled: sample.filled,
            gap_before: sample.gap_before,
            pass: sample.pass,
            hrrr_cell_id: sample.hrrr_cell_id,
            snodas_cell_id: sample.snodas_cell_id,
            station_key: sample.station_key,
            station_selection: sample.station_selection,
        })
        .collect::<Vec<_>>();
    let sources = document.sources;
    let cells = sources
        .cells
        .into_iter()
        .map(|(key, cell)| {
            Ok((
                key,
                GridCellWeather {
                    temperature: TemperatureField {
                        unit: temperature_unit(&cell.temperature.unit)?,
                        samples: timed(cell.temperature.samples),
                    },
                    wind_u_mps: timed(cell.wind_u_mps),
                    wind_v_mps: timed(cell.wind_v_mps),
                    precipitation: cell
                        .precipitation
                        .into_iter()
                        .map(|interval| IntervalValue {
                            start_epoch_s: interval.start_epoch_s,
                            end_epoch_s: interval.end_epoch_s,
                            value: ModelPrecipitation {
                                amount_mm: interval.amount_mm,
                                flags: interval.flags.map(|flags| ModelPhaseFlags {
                                    rain: flags.rain,
                                    snow: flags.snow,
                                    ice_pellets: flags.ice_pellets,
                                    freezing_rain: flags.freezing_rain,
                                }),
                            },
                        })
                        .collect(),
                    hrrr_snow_depth: DepthField {
                        unit: depth_unit(&cell.hrrr_snow_depth.unit)?,
                        samples: timed(cell.hrrr_snow_depth.samples),
                    },
                },
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let snodas_cells = sources
        .snodas_cells
        .into_iter()
        .map(|(key, field)| {
            Ok((
                key,
                DepthField {
                    unit: depth_unit(&field.unit)?,
                    samples: timed(field.samples),
                },
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let stations = sources
        .stations
        .into_iter()
        .map(|(key, station)| {
            (
                key,
                StationWeatherFields {
                    station_id: station.station_id,
                    temperature_c: timed(station.temperature_c),
                    precipitation: station
                        .precipitation
                        .into_iter()
                        .map(|interval| IntervalValue {
                            start_epoch_s: interval.start_epoch_s,
                            end_epoch_s: interval.end_epoch_s,
                            value: StationPrecipitation {
                                amount_mm: interval.amount_mm,
                                reset: interval.reset,
                            },
                        })
                        .collect(),
                    snow_depth_mm: timed(station.snow_depth_mm),
                    unavailable: station
                        .unavailable
                        .into_iter()
                        .map(|interval| StationUnavailable {
                            element: interval.element,
                            start_epoch_s: interval.start_epoch_s,
                            end_epoch_s: interval.end_epoch_s,
                            reason: interval.reason,
                            outcome: interval.outcome,
                        })
                        .collect(),
                },
            )
        })
        .collect();
    let provenance = sources.provenance;
    let fields = DecodedWeatherFields {
        cells,
        snodas_cells,
        stations,
        provenance: DecodedProvenance {
            weather_build: provenance.weather_build,
            hrrr: source_metadata(provenance.hrrr),
            snodas: source_metadata(provenance.snodas),
            awdb: provenance.awdb.map(source_metadata),
        },
    };
    let snapshot =
        build_from_decoded(document.generated_at, &track, &fields).map_err(
            |error| match error {
                EngineError::InvalidInterval => CliError("invalid_segment_input"),
                _ => CliError("segment_failed"),
            },
        )?;
    let encoded = serde_json::to_vec_pretty(&snapshot).map_err(|_| CliError("output_encode"))?;
    output::safe_output(&root, "weather-snapshot-v1.json", &encoded).map_err(CliError)?;
    println!("segmentation complete");
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BenchmarkResult {
    schema: u8,
    scope: &'static str,
    claims: Vec<&'static str>,
    command: String,
    toolchain: String,
    host: String,
    input_bytes: usize,
    input_sha256: String,
    decoded_sha256: String,
    decoded_count: usize,
    lookup_count: usize,
    iterations: usize,
    elapsed_milliseconds: Vec<f64>,
    elapsed_summary_milliseconds: BTreeMap<&'static str, f64>,
    peak_memory_kib: Option<u64>,
    memory_method: &'static str,
}

fn synthetic_snodas_archive() -> Result<(Vec<u8>, String)> {
    let mut raw = Vec::with_capacity(SYNTHETIC_SNODAS_BYTES);
    for index in 0..SYNTHETIC_SNODAS_CELLS {
        let value = ((index.wrapping_mul(17) % 30_000) as i16).to_be_bytes();
        raw.extend_from_slice(&value);
    }
    let input_sha256 = format!("{:x}", Sha256::digest(&raw));
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(&raw)
        .map_err(|_| CliError("benchmark_generate"))?;
    let compressed = gzip.finish().map_err(|_| CliError("benchmark_generate"))?;
    let header_text = format!(
        "rows: {SYNTHETIC_SNODAS_ROWS}\ncolumns: {SYNTHETIC_SNODAS_COLUMNS}\nscale: 1\nno_data: -9999\nvalid_date: 2000-01-01\nproduct: G02158\nversion: v1\n"
    );
    let mut archive = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut archive);
        append_tar(&mut builder, "synthetic.hdr", header_text.as_bytes())?;
        append_tar(&mut builder, "synthetic.dat.gz", &compressed)?;
        builder
            .finish()
            .map_err(|_| CliError("benchmark_generate"))?;
    }
    Ok((archive, input_sha256))
}

fn append_tar<W: Write>(builder: &mut tar::Builder<W>, name: &str, bytes: &[u8]) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_cksum();
    builder
        .append_data(&mut header, name, bytes)
        .map_err(|_| CliError("benchmark_generate"))
}

fn rss_kib() -> Option<u64> {
    let output = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn start_rss_sampler() -> (Arc<AtomicBool>, Arc<AtomicU64>, thread::JoinHandle<()>) {
    let running = Arc::new(AtomicBool::new(true));
    let peak = Arc::new(AtomicU64::new(rss_kib().unwrap_or(0)));
    let thread_running = Arc::clone(&running);
    let thread_peak = Arc::clone(&peak);
    let handle = thread::spawn(move || {
        while thread_running.load(Ordering::Relaxed) {
            if let Some(current) = rss_kib() {
                thread_peak.fetch_max(current, Ordering::Relaxed);
            }
            thread::sleep(Duration::from_millis(5));
        }
    });
    (running, peak, handle)
}

fn toolchain() -> String {
    Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|| "rustc 1.100.1".to_owned())
}

fn command_benchmark(args: &[String]) -> Result<()> {
    let iterations = argument(args, "--iterations")?
        .parse::<usize>()
        .map_err(|_| CliError("invalid_iterations"))?;
    if !(1..=100).contains(&iterations) {
        return Err(CliError("invalid_iterations"));
    }
    let json = PathBuf::from(argument(args, "--json")?);
    let (archive, input_sha256) = synthetic_snodas_archive()?;
    let mut elapsed = Vec::with_capacity(iterations);
    let mut peak_memory_kib = rss_kib();
    let mut expected_checksum = None;
    for _ in 0..iterations {
        let (sampling, sampled_peak, sampler) = start_rss_sampler();
        let started = Instant::now();
        let raster = SnodasDecoder::default()
            .decode(archive.as_slice())
            .map_err(|_| CliError("benchmark_decode"))?;
        let mut checksum = Sha256::new();
        let mut lookup_checksum = 0.0_f64;
        for lookup in 0..BENCHMARK_LOOKUPS {
            let index = lookup * (SYNTHETIC_SNODAS_CELLS - 1) / (BENCHMARK_LOOKUPS - 1);
            let row = index / SYNTHETIC_SNODAS_COLUMNS;
            let column = index % SYNTHETIC_SNODAS_COLUMNS;
            lookup_checksum += raster
                .cell(row, column)
                .map_err(|_| CliError("benchmark_decode"))?
                .ok_or(CliError("benchmark_decode"))?;
        }
        for value in raster.values() {
            checksum.update(value.unwrap_or(f64::NAN).to_le_bytes());
        }
        checksum.update(lookup_checksum.to_le_bytes());
        let checksum = format!("{:x}", checksum.finalize());
        sampling.store(false, Ordering::Relaxed);
        sampler.join().map_err(|_| CliError("benchmark_decode"))?;
        let iteration_peak = sampled_peak.load(Ordering::Relaxed);
        peak_memory_kib = Some(peak_memory_kib.unwrap_or(0).max(iteration_peak));
        if expected_checksum
            .as_ref()
            .is_some_and(|expected| expected != &checksum)
        {
            return Err(CliError("benchmark_unstable"));
        }
        expected_checksum = Some(checksum);
        elapsed.push(started.elapsed().as_secs_f64() * 1_000.0);
    }
    let mut sorted = elapsed.clone();
    sorted.sort_by(f64::total_cmp);
    let mut summary = BTreeMap::new();
    summary.insert("minimum", sorted[0]);
    summary.insert("median", sorted[sorted.len() / 2]);
    summary.insert("maximum", sorted[sorted.len() - 1]);
    let result = BenchmarkResult {
        schema: 1,
        scope: "local macOS synthetic evidence only",
        claims: vec![
            "no Lambda performance claim",
            "no Amazon Linux 2023 performance claim",
        ],
        command: format!(
            "cargo run --release -p climb-weather-cli -- benchmark-snodas --iterations {iterations} --json .tmp/benchmark-results.json"
        ),
        toolchain: toolchain(),
        host: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        input_bytes: SYNTHETIC_SNODAS_BYTES,
        input_sha256,
        decoded_sha256: expected_checksum.ok_or(CliError("benchmark_decode"))?,
        decoded_count: SYNTHETIC_SNODAS_CELLS,
        lookup_count: BENCHMARK_LOOKUPS,
        iterations,
        elapsed_milliseconds: elapsed,
        elapsed_summary_milliseconds: summary,
        peak_memory_kib,
        memory_method: "peak process RSS sampled from /bin/ps every 5 ms during each decode iteration",
    };
    output::write_json(&json, &result).map_err(CliError)?;
    println!("benchmark complete");
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    let Some(command) = args.first().map(String::as_str) else {
        return Err(CliError("missing_command"));
    };
    match command {
        "plan" => command_plan(&args[1..]),
        "key" => command_key(&args[1..]),
        "validate" => command_validate(&args[1..]),
        "normalize-snodas" => command_normalize_snodas(&args[1..]),
        "normalize-awdb" => command_normalize_awdb(&args[1..]),
        "inspect-hrrr" => command_inspect_hrrr(&args[1..]),
        "segment" => command_segment(&args[1..]),
        "benchmark-snodas" => command_benchmark(&args[1..]),
        _ => Err(CliError("unknown_command")),
    }
}

#[cfg(test)]
mod tests {
    use super::read_open_file_bounded;
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        path::PathBuf,
    };

    #[test]
    fn bounded_descriptor_rejects_growth_after_metadata_check() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(".tmp")
            .join(format!("bounded-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("input.bin");
        fs::write(&path, b"1234").unwrap();

        let file = fs::File::open(&path).unwrap();
        let metadata = file.metadata().unwrap();
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"5")
            .unwrap();

        let error = read_open_file_bounded(file, metadata, 4).unwrap_err();
        assert_eq!(error.0, "input_bound");
        fs::remove_dir_all(root).unwrap();
    }
}
