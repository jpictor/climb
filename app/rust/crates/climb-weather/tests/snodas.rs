use climb_weather::source::snodas::{DecoderLimits, SnodasDecoder, SnodasError, SnodasVariable};
use flate2::{Compression, write::GzEncoder};
use std::io::{Cursor, Write};

fn synthetic_decoder(rows: usize, columns: usize) -> SnodasDecoder {
    SnodasDecoder::for_synthetic_tests(DecoderLimits::default(), rows, columns)
}

fn archive(header_text: &str, raw_values: &[i16]) -> Vec<u8> {
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    for value in raw_values {
        gzip.write_all(&value.to_be_bytes()).unwrap();
    }
    archive_with_raster_member(header_text, &gzip.finish().unwrap())
}

fn archive_with_raster_member(header_text: &str, raster_member: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut output);
        append(&mut builder, "synthetic.Hdr", header_text.as_bytes());
        append(&mut builder, "synthetic.dat.gz", raster_member);
        builder.finish().unwrap();
    }
    output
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

fn header(scale: &str, mask: &str) -> String {
    format!(
        "rows: 2\ncolumns: 3\nscale: {scale}\nno_data: {mask}\nvalid_date: 2026-01-02\nproduct: G02158\nversion: v1\n"
    )
}

#[test]
fn generated_archive_decodes_big_endian_scale_mask_and_metadata() {
    let bytes = archive(&header("0.001", "-9999"), &[0, 1000, -9999, 2500, 1, 999]);
    let raster = synthetic_decoder(2, 3).decode(Cursor::new(bytes)).unwrap();
    assert_eq!(raster.header.rows, 2);
    assert_eq!(raster.header.columns, 3);
    assert_eq!(raster.header.valid_at.as_str(), "2026-01-02T06:00:00Z");
    assert_eq!(raster.cell(0, 0).unwrap(), Some(0.0));
    assert_eq!(raster.cell(0, 1).unwrap(), Some(1.0));
    assert_eq!(raster.cell(0, 2).unwrap(), None);
    assert_eq!(raster.cell(1, 0).unwrap(), Some(2.5));
    assert_eq!(raster.cell(1, 3).unwrap_err(), SnodasError::OutsideGrid);
}

#[test]
fn production_decoder_requires_exact_g02158_v1_geometry() {
    let decoder = SnodasDecoder::default();
    for (rows, columns) in [(6_935, 3_351), (3_350, 6_935), (3_351, 6_934), (1, 2)] {
        let header = format!(
            "rows: {rows}\ncolumns: {columns}\nscale: 1\nno_data: -9999\nvalid_date: 2026-01-02\nproduct: G02158\nversion: v1\n"
        );
        assert_eq!(
            decoder
                .decode(Cursor::new(archive(&header, &[1, 2])))
                .unwrap_err(),
            SnodasError::InvalidDimensions
        );
    }
}

#[test]
fn provider_style_header_and_multi_product_archive_select_exact_variable() {
    let provider_header = b"Number of rows: 1\nNumber of columns: 2\nData units: Meters / 1000.000\nNo data value: -9999\nData start date: 2026010206\n";
    let gzip = |bytes: &[u8]| {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    };
    let depth = [1000_i16, 2000_i16]
        .into_iter()
        .flat_map(i16::to_be_bytes)
        .collect::<Vec<_>>();
    let swe = [300_i16, -9999_i16]
        .into_iter()
        .flat_map(i16::to_be_bytes)
        .collect::<Vec<_>>();
    let mut output = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut output);
        append(
            &mut builder,
            "us_ssmv11036_SYNTHETIC.Hdr.gz",
            &gzip(provider_header),
        );
        append(&mut builder, "us_ssmv11036_SYNTHETIC.dat.gz", &gzip(&depth));
        append(
            &mut builder,
            "us_ssmv11034_SYNTHETIC.Hdr.gz",
            &gzip(provider_header),
        );
        append(&mut builder, "us_ssmv11034_SYNTHETIC.dat.gz", &gzip(&swe));
        builder.finish().unwrap();
    }
    let decoder = synthetic_decoder(1, 2);
    let depth = decoder
        .decode_variable(Cursor::new(&output), SnodasVariable::SnowDepth)
        .unwrap();
    assert_eq!(
        depth.values().collect::<Vec<_>>(),
        vec![Some(1.0), Some(2.0)]
    );
    let swe = decoder
        .decode_variable(Cursor::new(&output), SnodasVariable::SnowWaterEquivalent)
        .unwrap();
    assert_eq!(swe.values().collect::<Vec<_>>(), vec![Some(0.3), None]);
}

#[test]
fn corrupt_truncated_oversized_scale_mask_and_dimensions_are_structured() {
    let decoder = synthetic_decoder(2, 3);
    for bytes in [Vec::new(), b"not a tar".to_vec()] {
        let result = std::panic::catch_unwind(|| decoder.decode(Cursor::new(bytes)));
        assert!(result.is_ok());
        assert!(result.unwrap().is_err());
    }
    let mut truncated = archive(&header("1", "-9999"), &[1, 2, 3, 4, 5, 6]);
    truncated.truncate(truncated.len() / 2);
    assert!(decoder.decode(Cursor::new(truncated)).is_err());

    let tiny = SnodasDecoder::new(DecoderLimits {
        archive_bytes: 8,
        ..DecoderLimits::default()
    });
    assert_eq!(
        tiny.decode(Cursor::new(vec![0; 9])).unwrap_err(),
        SnodasError::ArchiveTooLarge
    );
    assert_eq!(
        decoder
            .decode(Cursor::new(archive(
                &header("NaN", "-9999"),
                &[1, 2, 3, 4, 5, 6],
            )))
            .unwrap_err(),
        SnodasError::InvalidScale
    );
    assert_eq!(
        decoder
            .decode(Cursor::new(archive(
                &header("1", "not-a-mask"),
                &[1, 2, 3, 4, 5, 6],
            )))
            .unwrap_err(),
        SnodasError::InvalidMask
    );
    let bad_dimensions = "rows: 999999\ncolumns: 3\nscale: 1\nno_data: -9999\nvalid_date: 2026-01-02\nproduct: G02158\nversion: v1\n";
    assert_eq!(
        decoder
            .decode(Cursor::new(archive(bad_dimensions, &[1, 2])))
            .unwrap_err(),
        SnodasError::InvalidDimensions
    );
}

#[test]
fn compressed_raster_member_declared_size_is_bounded() {
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    for value in [1_i16, 2, 3, 4, 5, 6] {
        gzip.write_all(&value.to_be_bytes()).unwrap();
    }
    let mut member = gzip.finish().unwrap();
    let compressed_member_bytes = member.len();
    member.extend_from_slice(&[0; 8]);
    let decoder = SnodasDecoder::for_synthetic_tests(
        DecoderLimits {
            compressed_member_bytes,
            ..DecoderLimits::default()
        },
        2,
        3,
    );
    assert_eq!(
        decoder
            .decode(Cursor::new(archive_with_raster_member(
                &header("1", "-9999"),
                &member,
            )))
            .unwrap_err(),
        SnodasError::RasterMember
    );
}

#[test]
fn exact_raster_byte_count_and_physical_bounds_are_required() {
    let decoder = synthetic_decoder(2, 3);
    assert_eq!(
        decoder
            .decode(Cursor::new(archive(&header("1", "-9999"), &[1, 2, 3],)))
            .unwrap_err(),
        SnodasError::RasterByteCount
    );
    assert_eq!(
        decoder
            .decode(Cursor::new(archive(
                &header("1", "-9999"),
                &[1, 2, 3, 4, 5, -1],
            )))
            .unwrap_err(),
        SnodasError::ImplausibleValue
    );
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn provider_text_headers_with_float_mask_and_start_fields_decode() {
    let header = "Format version: NOHRSC GIS/RS raster file v1.1\nDescription: Modeled snow layer thickness, total of snow layers\nData units: Meters / 1000.000000\nNo data value: -9999.00000000000\nNumber of columns: 3      \nNumber of rows: 2      \nX-axis resolution: 0.00833333333333300\nY-axis resolution: 0.00833333333333300\nMinimum x-axis coordinate: -124.733333333328\nMaximum y-axis coordinate: 52.8749999999979\nStart year: 2026\nStart month: 1 \nStart day: 15\nStart hour: 6 \nStart minute: 0 \n";
    let mut raster = GzEncoder::new(Vec::new(), Compression::default());
    for value in [0_i16, 1000, -9999, 2500, 1, 999] {
        raster.write_all(&value.to_be_bytes()).unwrap();
    }
    let raster = raster.finish().unwrap();
    let mut output = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut output);
        append(
            &mut builder,
            "us_ssmv11034tS__T0001TTNATS2026011505HP001.txt.gz",
            &gzip(b"Number of rows: 9\n"),
        );
        append(
            &mut builder,
            "us_ssmv11036tS__T0001TTNATS2026011505HP001.txt.gz",
            &gzip(header.as_bytes()),
        );
        append(
            &mut builder,
            "us_ssmv11036tS__T0001TTNATS2026011505HP001.dat.gz",
            &raster,
        );
        builder.finish().unwrap();
    }
    let decoded = synthetic_decoder(2, 3).decode(Cursor::new(output)).unwrap();
    assert_eq!(decoded.header.valid_at.as_str(), "2026-01-15T06:00:00Z");
    assert_eq!(decoded.header.no_data, -9999);
    assert_eq!(decoded.cell(0, 1).unwrap(), Some(1.0));
    assert_eq!(decoded.cell(0, 2).unwrap(), None);
    assert_eq!(
        decoded.header.metadata["minimum_x_axis_coordinate"],
        "-124.733333333328"
    );
    for (field, value) in [("Start hour", "12"), ("No data value", "-9999.5")] {
        let broken = header
            .lines()
            .map(|line| {
                if line.starts_with(field) {
                    format!("{field}: {value}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let bytes = archive(&broken, &[0, 0, 0, 0, 0, 0]);
        assert!(synthetic_decoder(2, 3).decode(Cursor::new(bytes)).is_err());
    }
}
