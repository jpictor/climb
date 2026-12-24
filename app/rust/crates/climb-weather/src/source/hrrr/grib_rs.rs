use super::{HRRR_CONUS_POINTS, HrrrDecoder, HrrrError, HrrrExpected, HrrrField};
use chrono::{TimeZone, Utc};
use grib::{DecodeLimits, Grib2SubmessageDecoder};
use std::{io::Cursor, panic::AssertUnwindSafe};

const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
const GRID_TEMPLATE_LAMBERT: u16 = 30;
const REPRESENTATION_TEMPLATES: [u16; 5] = [0, 2, 3, 40, 41];

#[derive(Clone, Copy, Debug, Default)]
pub struct GribRsDecoder;

impl HrrrDecoder for GribRsDecoder {
    fn decode(&self, bytes: &[u8], expected: HrrrExpected) -> Result<HrrrField, HrrrError> {
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(HrrrError::MessageTooLarge);
        }
        if bytes.len() < 20 || !bytes.starts_with(b"GRIB") || !bytes.ends_with(b"7777") {
            return Err(HrrrError::CorruptMessage);
        }
        std::panic::catch_unwind(AssertUnwindSafe(|| decode_inner(bytes, expected)))
            .map_err(|_| HrrrError::CorruptMessage)?
    }
}

fn decode_inner(bytes: &[u8], expected: HrrrExpected) -> Result<HrrrField, HrrrError> {
    let context = grib::from_reader(Cursor::new(bytes)).map_err(|_| HrrrError::CorruptMessage)?;
    let expected_parameter = expected.field.parameter();
    let mut decoded = None;
    for (_, submessage) in context.iter() {
        let product = submessage.prod_def();
        let parameter = (
            submessage.indicator().discipline,
            product.parameter_category(),
            product.parameter_number(),
        );
        if parameter
            != (
                expected_parameter.0,
                Some(expected_parameter.1),
                Some(expected_parameter.2),
            )
        {
            continue;
        }
        if decoded.is_some() {
            return Err(HrrrError::DuplicateField);
        }
        let product_template = product.prod_tmpl_num();
        if product_template != expected.field.product_template() {
            return Err(HrrrError::UnsupportedProductTemplate(product_template));
        }
        let grid_template = submessage.grid_def().grid_tmpl_num();
        if grid_template != GRID_TEMPLATE_LAMBERT {
            return Err(HrrrError::UnsupportedGridTemplate(grid_template));
        }
        validate_approved_grid_sections(bytes)?;
        let representation_template = submessage.repr_def().repr_tmpl_num();
        if !REPRESENTATION_TEMPLATES.contains(&representation_template) {
            return Err(HrrrError::UnsupportedRepresentationTemplate(
                representation_template,
            ));
        }
        let bitmap = submessage
            .section6()
            .map_err(|_| HrrrError::CorruptMessage)?
            .payload
            .bitmap_indicator
            .0;
        if bitmap != 255 {
            return Err(HrrrError::UnsupportedBitmap(bitmap));
        }
        let shape = submessage
            .grid_shape()
            .map_err(|_| HrrrError::WrongPointCount)?;
        if shape.0.checked_mul(shape.1) != Some(HRRR_CONUS_POINTS)
            || submessage.grid_def().num_points() as usize != HRRR_CONUS_POINTS
        {
            return Err(HrrrError::WrongPointCount);
        }
        let (first_surface, _) = product.fixed_surfaces().ok_or(HrrrError::WrongLevel)?;
        let expected_level = expected.field.level();
        if first_surface.surface_type != expected_level.0
            || !first_surface.value().is_finite()
            || (first_surface.value() - expected_level.1).abs() > f64::EPSILON
        {
            return Err(HrrrError::WrongLevel);
        }
        let product_payload = product.iter().copied().collect::<Vec<_>>();
        let valid_at = if product_template == 8 {
            interval_end_epoch(&product_payload).ok_or(HrrrError::WrongValidity {
                expected: expected.valid_at_epoch_second,
                actual: i64::MIN,
            })?
        } else {
            submessage
                .temporal_info()
                .forecast_time_target
                .ok_or(HrrrError::WrongValidity {
                    expected: expected.valid_at_epoch_second,
                    actual: i64::MIN,
                })?
                .timestamp()
        };
        if valid_at != expected.valid_at_epoch_second {
            return Err(HrrrError::WrongValidity {
                expected: expected.valid_at_epoch_second,
                actual: valid_at,
            });
        }
        if matches!(expected.field, super::HrrrFieldKind::Precipitation1h)
            && !is_one_hour_accumulation(&product_payload)
        {
            return Err(HrrrError::WrongAccumulationInterval);
        }
        let mut limits = DecodeLimits::default();
        limits.max_grid_points_decoded = Some(HRRR_CONUS_POINTS as u32);
        limits.max_tiles_decoded = Some(4_096);
        let decoder = Grib2SubmessageDecoder::from(submessage)
            .map_err(|_| HrrrError::CorruptMessage)?
            .with_limits(limits);
        let values = decoder
            .dispatch()
            .map_err(|_| HrrrError::DecodeUnsupported)?
            .collect::<Vec<_>>();
        if values.len() != HRRR_CONUS_POINTS {
            return Err(HrrrError::WrongPointCount);
        }
        if values.iter().any(|value| !value.is_finite()) {
            return Err(HrrrError::NonFiniteValue);
        }
        if values.iter().any(|value| !expected.field.plausible(*value)) {
            return Err(HrrrError::ImplausibleValue);
        }
        decoded = Some(HrrrField {
            kind: expected.field,
            valid_at_epoch_second: valid_at,
            shape,
            values,
        });
    }
    decoded.ok_or(HrrrError::WrongParameter)
}

const APPROVED_GRID_SECTION_HEX: &str = concat!(
    "000000510300001d11f50000001e060000000000000000000000000000000000",
    "07070000042301428acb0e249cd808024b76a00fa56ea0002dc6c0002dc6c00",
    "040024b76a0024b76a00000000000000000"
);

fn validate_approved_grid_sections(bytes: &[u8]) -> Result<(), HrrrError> {
    let mut message_start = 0_usize;
    let mut found = false;
    while message_start < bytes.len() {
        let length_bytes = bytes
            .get(message_start + 8..message_start + 16)
            .and_then(|value| <[u8; 8]>::try_from(value).ok())
            .ok_or(HrrrError::CorruptMessage)?;
        let message_length = usize::try_from(u64::from_be_bytes(length_bytes))
            .map_err(|_| HrrrError::CorruptMessage)?;
        let message_end = message_start
            .checked_add(message_length)
            .filter(|end| *end <= bytes.len() && message_length >= 20)
            .ok_or(HrrrError::CorruptMessage)?;
        let mut section_start = message_start + 16;
        while section_start < message_end - 4 {
            let length = bytes
                .get(section_start..section_start + 4)
                .and_then(|value| <[u8; 4]>::try_from(value).ok())
                .map(u32::from_be_bytes)
                .and_then(|value| usize::try_from(value).ok())
                .filter(|value| *value >= 5)
                .ok_or(HrrrError::CorruptMessage)?;
            let section_end = section_start
                .checked_add(length)
                .filter(|end| *end <= message_end - 4)
                .ok_or(HrrrError::CorruptMessage)?;
            if bytes[section_start + 4] == 3 {
                found = true;
                if !matches_approved_grid(&bytes[section_start..section_end]) {
                    return Err(HrrrError::GridMismatch);
                }
            }
            section_start = section_end;
        }
        if section_start != message_end - 4 || &bytes[message_end - 4..message_end] != b"7777" {
            return Err(HrrrError::CorruptMessage);
        }
        message_start = message_end;
    }
    if found {
        Ok(())
    } else {
        Err(HrrrError::CorruptMessage)
    }
}

fn matches_approved_grid(section: &[u8]) -> bool {
    section.len() * 2 == APPROVED_GRID_SECTION_HEX.len()
        && section.iter().enumerate().all(|(index, actual)| {
            let start = index * 2;
            let expected = u8::from_str_radix(&APPROVED_GRID_SECTION_HEX[start..start + 2], 16)
                .expect("approved grid hex is valid");
            *actual == expected
        })
}

/// Product definition template 4.8 end-of-interval timestamp.
fn interval_end_epoch(payload: &[u8]) -> Option<i64> {
    const TEMPLATE_START: usize = 4;
    const END_OFFSET: usize = 25;
    let start = TEMPLATE_START + END_OFFSET;
    let year = u16::from_be_bytes(payload.get(start..start + 2)?.try_into().ok()?) as i32;
    let month = u32::from(*payload.get(start + 2)?);
    let day = u32::from(*payload.get(start + 3)?);
    let hour = u32::from(*payload.get(start + 4)?);
    let minute = u32::from(*payload.get(start + 5)?);
    let second = u32::from(*payload.get(start + 6)?);
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .map(|instant| instant.timestamp())
}

/// Product definition template 4.8 offsets from WMO GRIB2. The payload starts
/// with coordinate count and template number, then the template starts at 4.
fn is_one_hour_accumulation(payload: &[u8]) -> bool {
    const TEMPLATE_START: usize = 4;
    const PROCESS_OFFSET: usize = 37;
    const RANGE_UNIT_OFFSET: usize = 39;
    const RANGE_LENGTH_OFFSET: usize = 40;
    let process = payload.get(TEMPLATE_START + PROCESS_OFFSET).copied();
    let unit = payload.get(TEMPLATE_START + RANGE_UNIT_OFFSET).copied();
    let length_start = TEMPLATE_START + RANGE_LENGTH_OFFSET;
    let length = payload
        .get(length_start..length_start + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_be_bytes);
    process == Some(1) && unit == Some(1) && length == Some(1)
}
