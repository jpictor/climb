#![allow(dead_code)]
//! Synthetic sources for the offline Lambda tests: no network, no AWS, no real track.

use climb_weather::{
    cache::{CacheCoordinator, CacheOutcome, MemoryCacheStore},
    contracts::{
        Version1,
        acquisition::{AcquisitionRequest, Product, Variable},
        cache::CacheLease,
    },
    source::{
        hrrr::{HrrrError, HrrrExpected, HrrrFieldKind},
        plan_acquisition,
        snodas::{DecoderLimits, SnodasDecoder, SnodasError, SnodasRaster},
    },
};
use climb_weather_lambda::{acquire::manifest_for, decode::FieldDecoder, time_util::instant};
use flate2::{Compression, write::GzEncoder};
use serde_json::json;
use std::io::{Cursor, Write};

/// 2026-01-15T16:00:00Z.
pub const START: i64 = 1_768_492_800;
pub const GRIB: &[u8] = b"SYNTHETIC_GRIB";
pub const CACHED_AT: i64 = 1_800_000_000;

pub struct SyntheticDecoder;

impl FieldDecoder for SyntheticDecoder {
    fn hrrr_cells(
        &self,
        bytes: &[u8],
        expected: HrrrExpected,
        cells: &[u64],
    ) -> Result<Vec<f32>, HrrrError> {
        if bytes != GRIB {
            return Err(HrrrError::CorruptMessage);
        }
        let value = match expected.field {
            HrrrFieldKind::Temperature2m => 268.15,
            HrrrFieldKind::WindU10m => 4.0,
            HrrrFieldKind::WindV10m => 3.0,
            HrrrFieldKind::Precipitation1h => 0.4,
            HrrrFieldKind::CategoricalSnow => 1.0,
            HrrrFieldKind::CategoricalRain
            | HrrrFieldKind::CategoricalIcePellets
            | HrrrFieldKind::CategoricalFreezingRain => 0.0,
            HrrrFieldKind::SnowDepth => 0.5,
            HrrrFieldKind::SurfaceHeight => 1_200.0,
        };
        Ok(vec![value; cells.len()])
    }

    fn snodas(&self, bytes: &[u8]) -> Result<SnodasRaster, SnodasError> {
        SnodasDecoder::for_synthetic_tests(DecoderLimits::default(), 4, 4)
            .decode(Cursor::new(bytes))
    }
}

fn append<W: Write>(builder: &mut tar::Builder<W>, name: &str, bytes: &[u8]) {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, name, Cursor::new(bytes))
        .unwrap();
}

/// A 4 x 4 synthetic SNODAS archive: 1 degree cells from 49N, 123W; 0.5 m of snow everywhere.
pub fn snodas_archive(date_digits: &str) -> Vec<u8> {
    let header = format!(
        "Number of rows: 4\nNumber of columns: 4\nData units: Meters / 1000.000\nNo data value: -9999\nData start date: {date_digits}06\nMinimum x-axis coordinate: -123.0\nMaximum y-axis coordinate: 49.0\nX-axis resolution: 1.0\nY-axis resolution: 1.0\n"
    );
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    for _ in 0..16 {
        gzip.write_all(&500_i16.to_be_bytes()).unwrap();
    }
    let raster = gzip.finish().unwrap();
    let mut output = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut output);
        append(&mut builder, "synthetic_ssmv11036.Hdr", header.as_bytes());
        append(&mut builder, "synthetic_ssmv11036.dat.gz", &raster);
        builder.finish().unwrap();
    }
    output
}

pub fn awdb_catalog() -> Vec<u8> {
    json!([{
        "stationTriplet": "SYNTHETIC:WA:SNTL",
        "elevation": 4_200.0,
        "latitude": 47.012,
        "longitude": -121.012,
        "dataTimeZone": -8,
        "stationElements": ["TOBS", "SNWD", "PREC"]
    }])
    .to_string()
    .into_bytes()
}

/// SNOTEL hourly values for 2026-01-15, 06:00 to 12:00 Pacific standard time.
pub fn awdb_chunk(with_station: bool) -> Vec<u8> {
    let mut observations = Vec::new();
    if with_station {
        for hour in 6..=12 {
            let time = format!("2026-01-15T{hour:02}:00:00");
            for (element, value, unit) in [
                ("TOBS", 28.0, "degF"),
                ("SNWD", 30.0, "in"),
                ("PREC", 10.0 + f64::from(hour) * 0.01, "in"),
            ] {
                observations.push(json!({
                    "station_id": "SYNTHETIC:WA:SNTL",
                    "timezone": "-08:00",
                    "element": element,
                    "local_time": time,
                    "fold": null,
                    "value": value,
                    "unit": unit,
                    "qc": "A"
                }));
            }
        }
    }
    json!({ "observations": observations })
        .to_string()
        .into_bytes()
}

pub fn payload(request: &AcquisitionRequest) -> Vec<u8> {
    match request.product {
        Product::Hrrr => GRIB.to_vec(),
        Product::Snodas => snodas_archive(&request.date.as_str().replace('-', "")),
        Product::Awdb if request.variable == Variable::StationCatalog => awdb_catalog(),
        Product::Awdb => awdb_chunk(request.chunk == Some(1)),
        Product::GlobalHourly => unreachable!(),
    }
}

/// Completes one request in the cache the way the acquisition function does.
pub fn complete(store: &MemoryCacheStore, request: &AcquisitionRequest, payload: Vec<u8>) {
    let coordinator = CacheCoordinator::new(store.clone());
    let now = instant(CACHED_AT).unwrap();
    let lease = CacheLease {
        version: Version1,
        writer: "SYNTHETIC-WRITER".to_owned(),
        acquired_at: now.clone(),
        started_at: now.clone(),
        expires_at: instant(CACHED_AT + 900).unwrap(),
    };
    coordinator.acquire(request, &lease, &now).unwrap();
    let object = plan_acquisition(request).unwrap().objects[0].clone();
    let manifest = manifest_for(request, &object, &payload, CACHED_AT).unwrap();
    assert_eq!(
        coordinator
            .complete(request, &lease, &now, manifest, payload)
            .unwrap(),
        CacheOutcome::Completed
    );
}

/// A stored analysis result with a two-hour synthetic profile; a pause at sample 10 and the
/// descent from sample 12.
pub fn result_json(lat: f64, lon: f64) -> Vec<u8> {
    let profile = (0..25)
        .map(|index| {
            let k = f64::from(index);
            json!({
                "t": 5.0 * k,
                "d": 0.1 * k,
                "e": if index == 3 { serde_json::Value::Null } else { json!(4_000.0 + 50.0 * k) },
                "hr": 120,
                "sun": 10.0,
                "lat": lat + 0.001 * k,
                "lon": lon - 0.001 * k,
                "state": if index == 10 { "pause" } else { "move" },
                "phase": if index < 12 { "ascent" } else { "descent" },
            })
        })
        .collect::<Vec<_>>();
    json!({"start_epoch": START as f64, "end_epoch": START as f64 + 7_200.0, "kind": "ascent", "profile": profile})
        .to_string()
        .into_bytes()
}
