use chrono::{TimeZone, Utc};
use climb_weather::source::hrrr::{
    GribRsDecoder, HRRR_CONUS_POINTS, HrrrDecoder, HrrrError, HrrrExpected, HrrrFieldKind,
};
use sha2::{Digest, Sha256};

const SNOD_TMP: &[u8] =
    include_bytes!("../../../fixtures/public/hrrr/hrrr-20261212-t15-f01-snod-tmp.grib2");
const WIND: &[u8] =
    include_bytes!("../../../fixtures/public/hrrr/hrrr-20261212-t15-f01-wind.grib2");
const APCP: &[u8] =
    include_bytes!("../../../fixtures/public/hrrr/hrrr-20261212-t15-f01-apcp.grib2");
const CATEGORICAL: &[u8] =
    include_bytes!("../../../fixtures/public/hrrr/hrrr-20261212-t15-f01-categorical.grib2");
const ORACLE: &str = include_str!("../../../fixtures/public/hrrr-reference-oracle-v1.json");

const _: () = assert!(cfg!(panic = "unwind"));

fn forecast_valid_at() -> i64 {
    Utc.with_ymd_and_hms(2026, 12, 12, 16, 0, 0)
        .unwrap()
        .timestamp()
}

fn valid_at(_field: HrrrFieldKind) -> i64 {
    forecast_valid_at()
}

struct ReferenceBits<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl<'a> ReferenceBits<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit: 0 }
    }

    fn take(&mut self, count: usize) -> u64 {
        let mut value = 0_u64;
        for _ in 0..count {
            value = (value << 1) | u64::from((self.bytes[self.bit / 8] >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        value
    }

    fn align_octet(&mut self) {
        self.bit = self.bit.div_ceil(8) * 8;
    }
}

fn signed_magnitude(bytes: &[u8]) -> i64 {
    let mut value = 0_u64;
    for byte in bytes {
        value = (value << 8) | u64::from(*byte);
    }
    let sign = 1_u64 << (bytes.len() * 8 - 1);
    if value & sign == 0 {
        value as i64
    } else {
        -((value & (sign - 1)) as i64)
    }
}

fn parameter(field: HrrrFieldKind) -> (u8, u8, u8) {
    match field {
        HrrrFieldKind::Temperature2m => (0, 0, 0),
        HrrrFieldKind::WindU10m => (0, 2, 2),
        HrrrFieldKind::WindV10m => (0, 2, 3),
        HrrrFieldKind::Precipitation1h => (0, 1, 8),
        HrrrFieldKind::CategoricalRain => (0, 1, 33),
        HrrrFieldKind::CategoricalFreezingRain => (0, 1, 34),
        HrrrFieldKind::CategoricalIcePellets => (0, 1, 35),
        HrrrFieldKind::CategoricalSnow => (0, 1, 36),
        HrrrFieldKind::SnowDepth => (0, 1, 11),
        HrrrFieldKind::SurfaceHeight => (0, 3, 5),
    }
}

fn reference_decode(bytes: &[u8], field: HrrrFieldKind) -> Vec<f32> {
    let expected = parameter(field);
    let mut message_start = 0_usize;
    while message_start < bytes.len() {
        let message_length = u64::from_be_bytes(
            bytes[message_start + 8..message_start + 16]
                .try_into()
                .unwrap(),
        ) as usize;
        let message_end = message_start + message_length;
        let mut section_start = message_start + 16;
        let mut section4 = None;
        let mut section5 = None;
        let mut section7 = None;
        while section_start < message_end - 4 {
            let length =
                u32::from_be_bytes(bytes[section_start..section_start + 4].try_into().unwrap())
                    as usize;
            match bytes[section_start + 4] {
                4 => section4 = Some(&bytes[section_start..section_start + length]),
                5 => section5 = Some(&bytes[section_start..section_start + length]),
                7 => section7 = Some(&bytes[section_start..section_start + length]),
                _ => {}
            }
            section_start += length;
        }
        let product = section4.unwrap();
        let actual = (bytes[message_start + 6], product[9], product[10]);
        if actual == expected {
            return unpack_reference(section5.unwrap(), section7.unwrap());
        }
        message_start = message_end;
    }
    panic!("reference field absent")
}

fn unpack_reference(section5: &[u8], section7: &[u8]) -> Vec<f32> {
    let point_count = u32::from_be_bytes(section5[5..9].try_into().unwrap()) as usize;
    let template = u16::from_be_bytes(section5[9..11].try_into().unwrap());
    let reference = f32::from_be_bytes(section5[11..15].try_into().unwrap()) as f64;
    let binary_scale = signed_magnitude(&section5[15..17]) as i32;
    let decimal_scale = signed_magnitude(&section5[17..19]) as i32;
    let reference_bits = usize::from(section5[19]);
    let data = &section7[5..];
    let packed = match template {
        0 => {
            let mut bits = ReferenceBits::new(data);
            (0..point_count)
                .map(|_| bits.take(reference_bits) as i64)
                .collect::<Vec<_>>()
        }
        3 => unpack_complex_reference(section5, data, point_count, reference_bits),
        other => panic!("unsupported reference template {other}"),
    };
    packed
        .into_iter()
        .map(|value| {
            ((reference + (value as f64) * 2_f64.powi(binary_scale)) / 10_f64.powi(decimal_scale))
                as f32
        })
        .collect()
}

fn unpack_complex_reference(
    section5: &[u8],
    data: &[u8],
    point_count: usize,
    reference_bits: usize,
) -> Vec<i64> {
    let group_count = u32::from_be_bytes(section5[31..35].try_into().unwrap()) as usize;
    let reference_width = u64::from(section5[35]);
    let width_bits = usize::from(section5[36]);
    let reference_length = u32::from_be_bytes(section5[37..41].try_into().unwrap()) as u64;
    let length_increment = u64::from(section5[41]);
    let last_length = u32::from_be_bytes(section5[42..46].try_into().unwrap()) as usize;
    let length_bits = usize::from(section5[46]);
    let order = usize::from(section5[47]);
    let descriptor_octets = usize::from(section5[48]);
    let mut offset = 0_usize;
    let mut first = Vec::with_capacity(order);
    for _ in 0..order {
        first.push(signed_magnitude(&data[offset..offset + descriptor_octets]));
        offset += descriptor_octets;
    }
    let minimum_difference = signed_magnitude(&data[offset..offset + descriptor_octets]);
    offset += descriptor_octets;

    let mut bits = ReferenceBits::new(&data[offset..]);
    let group_references = (0..group_count)
        .map(|_| bits.take(reference_bits))
        .collect::<Vec<_>>();
    bits.align_octet();
    let group_widths = (0..group_count)
        .map(|_| reference_width + bits.take(width_bits))
        .collect::<Vec<_>>();
    bits.align_octet();
    let mut group_lengths = (0..group_count)
        .map(|_| reference_length + length_increment * bits.take(length_bits))
        .map(|value| usize::try_from(value).unwrap())
        .collect::<Vec<_>>();
    bits.align_octet();
    *group_lengths.last_mut().unwrap() = last_length;

    let mut differences = Vec::with_capacity(point_count);
    for ((group_reference, group_width), group_length) in group_references
        .into_iter()
        .zip(group_widths)
        .zip(group_lengths)
    {
        for _ in 0..group_length {
            differences.push(
                i64::try_from(group_reference).unwrap()
                    + i64::try_from(bits.take(group_width as usize)).unwrap(),
            );
        }
    }
    differences.drain(..order);
    let mut values = first;
    match order {
        1 => {
            for difference in differences {
                values.push(values[values.len() - 1] + difference + minimum_difference);
            }
        }
        2 => {
            for difference in differences {
                let length = values.len();
                values.push(
                    2 * values[length - 1] - values[length - 2] + difference + minimum_difference,
                );
            }
        }
        _ => panic!("unsupported spatial differencing order"),
    }
    assert_eq!(values.len(), point_count);
    values
}

fn tolerance(field: HrrrFieldKind) -> f32 {
    match field {
        HrrrFieldKind::CategoricalRain
        | HrrrFieldKind::CategoricalSnow
        | HrrrFieldKind::CategoricalIcePellets
        | HrrrFieldKind::CategoricalFreezingRain => 0.0,
        HrrrFieldKind::Precipitation1h | HrrrFieldKind::SnowDepth => 0.001,
        _ => 0.0001,
    }
}

fn field_name(field: HrrrFieldKind) -> &'static str {
    match field {
        HrrrFieldKind::Temperature2m => "temperature_2m",
        HrrrFieldKind::WindU10m => "wind_u_10m",
        HrrrFieldKind::WindV10m => "wind_v_10m",
        HrrrFieldKind::Precipitation1h => "precipitation_1h",
        HrrrFieldKind::CategoricalRain => "categorical_rain",
        HrrrFieldKind::CategoricalSnow => "categorical_snow",
        HrrrFieldKind::CategoricalIcePellets => "categorical_ice_pellets",
        HrrrFieldKind::CategoricalFreezingRain => "categorical_freezing_rain",
        HrrrFieldKind::SnowDepth => "snow_depth",
        HrrrFieldKind::SurfaceHeight => "surface_height",
    }
}

fn assert_recorded_source_checksum(bytes: &[u8]) {
    let document: serde_json::Value = serde_json::from_str(ORACLE).unwrap();
    let actual = format!("{:x}", Sha256::digest(bytes));
    assert!(
        document["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|source| source["sha256"] == actual)
    );
}

fn assert_recorded_oracle(values: &[f32], field: HrrrFieldKind, tolerance: f32) {
    let document: serde_json::Value = serde_json::from_str(ORACLE).unwrap();
    let entry = document["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["field"] == field_name(field))
        .unwrap();
    for sample in entry["samples"].as_array().unwrap() {
        let pair = sample.as_array().unwrap();
        let index = pair[0].as_u64().unwrap() as usize;
        let expected = pair[1].as_f64().unwrap() as f32;
        assert!((values[index] - expected).abs() <= tolerance);
    }
    for bound in ["minimum", "maximum"] {
        let index = entry[bound]["index"].as_u64().unwrap() as usize;
        let expected = entry[bound]["value"].as_f64().unwrap() as f32;
        assert!((values[index] - expected).abs() <= tolerance);
    }
}

fn decode(bytes: &[u8], field: HrrrFieldKind) {
    assert_recorded_source_checksum(bytes);
    let decoded = GribRsDecoder
        .decode(
            bytes,
            HrrrExpected {
                field,
                valid_at_epoch_second: valid_at(field),
            },
        )
        .unwrap_or_else(|error| panic!("{field:?}: {error:?}"));
    assert_eq!(decoded.kind, field);
    assert_eq!(decoded.values.len(), HRRR_CONUS_POINTS);
    assert_eq!(decoded.shape, (1_799, 1_059));
    let reference = reference_decode(bytes, field);
    assert_eq!(reference.len(), decoded.values.len());
    let tolerance = tolerance(field);
    for (index, (actual, expected)) in decoded.values.iter().zip(reference).enumerate() {
        assert!(
            (*actual - expected).abs() <= tolerance,
            "{field:?} differs from independent WMO unpacker at {index}: {actual} versus {expected}"
        );
    }
    assert_recorded_oracle(&decoded.values, field, tolerance);
}

#[test]
fn exact_complete_full_conus_messages_decode_every_retained_required_field() {
    let context = grib::from_reader(std::io::Cursor::new(CATEGORICAL)).unwrap();
    let parameters = context
        .iter()
        .map(|(_, message)| {
            (
                message.indicator().discipline,
                message.prod_def().parameter_category(),
                message.prod_def().parameter_number(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        parameters,
        vec![
            (0, Some(1), Some(36)),
            (0, Some(1), Some(35)),
            (0, Some(1), Some(34)),
            (0, Some(1), Some(33)),
        ]
    );
    decode(SNOD_TMP, HrrrFieldKind::Temperature2m);
    decode(SNOD_TMP, HrrrFieldKind::SnowDepth);
    decode(WIND, HrrrFieldKind::WindU10m);
    decode(WIND, HrrrFieldKind::WindV10m);
    decode(APCP, HrrrFieldKind::Precipitation1h);
    decode(CATEGORICAL, HrrrFieldKind::CategoricalRain);
    decode(CATEGORICAL, HrrrFieldKind::CategoricalSnow);
    decode(CATEGORICAL, HrrrFieldKind::CategoricalIcePellets);
    decode(CATEGORICAL, HrrrFieldKind::CategoricalFreezingRain);
}

#[test]
fn corrupt_truncated_and_oversized_messages_are_structured_and_never_panic() {
    let expected = HrrrExpected {
        field: HrrrFieldKind::Temperature2m,
        valid_at_epoch_second: forecast_valid_at(),
    };
    for bytes in [b"bad".as_slice(), &SNOD_TMP[..SNOD_TMP.len() / 2]] {
        let result = std::panic::catch_unwind(|| GribRsDecoder.decode(bytes, expected));
        assert!(result.is_ok());
        assert_eq!(result.unwrap().unwrap_err(), HrrrError::CorruptMessage);
    }
    assert_eq!(
        GribRsDecoder
            .decode(&vec![0; 8 * 1024 * 1024 + 1], expected)
            .unwrap_err(),
        HrrrError::MessageTooLarge
    );
}

#[test]
fn wrong_validity_level_and_templates_are_exact_typed_errors() {
    assert_eq!(
        GribRsDecoder
            .decode(
                SNOD_TMP,
                HrrrExpected {
                    field: HrrrFieldKind::Temperature2m,
                    valid_at_epoch_second: forecast_valid_at() + 1,
                },
            )
            .unwrap_err(),
        HrrrError::WrongValidity {
            expected: forecast_valid_at() + 1,
            actual: forecast_valid_at(),
        }
    );

    let wrong_level = mutate_tmp_section(SNOD_TMP, 4, |section| section[22] = 1);
    assert_eq!(
        GribRsDecoder
            .decode(
                &wrong_level,
                HrrrExpected {
                    field: HrrrFieldKind::Temperature2m,
                    valid_at_epoch_second: forecast_valid_at(),
                },
            )
            .unwrap_err(),
        HrrrError::WrongLevel
    );

    let wrong_grid = mutate_tmp_section(SNOD_TMP, 3, |section| {
        section[12..14].copy_from_slice(&0_u16.to_be_bytes());
    });
    assert_eq!(
        GribRsDecoder
            .decode(
                &wrong_grid,
                HrrrExpected {
                    field: HrrrFieldKind::Temperature2m,
                    valid_at_epoch_second: forecast_valid_at(),
                },
            )
            .unwrap_err(),
        HrrrError::UnsupportedGridTemplate(0)
    );

    let wrong_representation = mutate_tmp_section(SNOD_TMP, 5, |section| {
        section[9..11].copy_from_slice(&200_u16.to_be_bytes());
    });
    assert_eq!(
        GribRsDecoder
            .decode(
                &wrong_representation,
                HrrrExpected {
                    field: HrrrFieldKind::Temperature2m,
                    valid_at_epoch_second: forecast_valid_at(),
                },
            )
            .unwrap_err(),
        HrrrError::UnsupportedRepresentationTemplate(200)
    );
}

#[test]
fn altered_full_conus_geometry_is_rejected_before_value_decode() {
    let expected = HrrrExpected {
        field: HrrrFieldKind::Temperature2m,
        valid_at_epoch_second: forecast_valid_at(),
    };
    type GridMutation = Box<dyn Fn(&mut [u8])>;
    let mutations: Vec<GridMutation> = vec![
        Box::new(|section| {
            section[30..34].copy_from_slice(&1_u32.to_be_bytes());
            section[34..38].copy_from_slice(&(HRRR_CONUS_POINTS as u32).to_be_bytes());
        }),
        Box::new(|section| section[46] ^= 1),
        Box::new(|section| section[59] ^= 1),
        Box::new(|section| section[63] ^= 1),
        Box::new(|section| section[73] ^= 1),
        Box::new(|section| section[72] ^= 1),
    ];
    for mutate in mutations {
        let altered = mutate_tmp_section(SNOD_TMP, 3, mutate);
        assert_eq!(
            GribRsDecoder.decode(&altered, expected).unwrap_err(),
            HrrrError::GridMismatch
        );
    }
}

#[test]
fn absent_required_field_is_never_silently_omitted() {
    assert_eq!(
        GribRsDecoder
            .decode(
                CATEGORICAL,
                HrrrExpected {
                    field: HrrrFieldKind::SurfaceHeight,
                    valid_at_epoch_second: forecast_valid_at(),
                },
            )
            .unwrap_err(),
        HrrrError::WrongParameter
    );
}

fn mutate_tmp_section(
    source: &[u8],
    target_section: u8,
    mutate: impl FnOnce(&mut [u8]),
) -> Vec<u8> {
    let mut bytes = source.to_vec();
    let mut message_start = 0usize;
    let mut mutate = Some(mutate);
    while message_start < bytes.len() {
        assert_eq!(&bytes[message_start..message_start + 4], b"GRIB");
        let message_length = u64::from_be_bytes(
            bytes[message_start + 8..message_start + 16]
                .try_into()
                .unwrap(),
        ) as usize;
        let message_end = message_start + message_length;
        let mut section_start = message_start + 16;
        let mut sections = Vec::new();
        let mut is_tmp = false;
        while section_start + 5 <= message_end - 4 {
            let length =
                u32::from_be_bytes(bytes[section_start..section_start + 4].try_into().unwrap())
                    as usize;
            let number = bytes[section_start + 4];
            if number == 4
                && bytes.get(section_start + 9) == Some(&0)
                && bytes.get(section_start + 10) == Some(&0)
            {
                is_tmp = true;
            }
            sections.push((number, section_start, length));
            section_start += length;
        }
        if is_tmp {
            let (_, start, length) = sections
                .into_iter()
                .find(|(number, _, _)| *number == target_section)
                .unwrap();
            mutate.take().unwrap()(&mut bytes[start..start + length]);
            return bytes;
        }
        message_start = message_end;
    }
    panic!("TMP message not found in approved fixture")
}
