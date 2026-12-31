//! Source decoding behind one trait, so the acquisition check and the enrichment core can run
//! against synthetic fields in tests.

use climb_weather::{
    contracts::acquisition::Variable,
    source::{
        hrrr::{GribRsDecoder, HrrrDecoder, HrrrError, HrrrExpected, HrrrFieldKind},
        snodas::{SnodasDecoder, SnodasError, SnodasRaster},
    },
};
use std::io::Cursor;

pub trait FieldDecoder: Send + Sync {
    /// Decodes one full-CONUS HRRR message and returns only the values of `cells` (value
    /// indexes), in the same order. An empty `cells` only validates the message.
    fn hrrr_cells(
        &self,
        bytes: &[u8],
        expected: HrrrExpected,
        cells: &[u64],
    ) -> Result<Vec<f32>, HrrrError>;
    fn snodas(&self, bytes: &[u8]) -> Result<SnodasRaster, SnodasError>;
}

/// The production decoders: grib-rs for HRRR and the G02158 SNODAS archive decoder.
#[derive(Clone, Copy, Debug, Default)]
pub struct SourceDecoders;

impl FieldDecoder for SourceDecoders {
    fn hrrr_cells(
        &self,
        bytes: &[u8],
        expected: HrrrExpected,
        cells: &[u64],
    ) -> Result<Vec<f32>, HrrrError> {
        let field = GribRsDecoder.decode(bytes, expected)?;
        cells
            .iter()
            .map(|cell| {
                usize::try_from(*cell)
                    .ok()
                    .and_then(|index| field.values.get(index).copied())
                    .ok_or(HrrrError::WrongPointCount)
            })
            .collect()
    }

    fn snodas(&self, bytes: &[u8]) -> Result<SnodasRaster, SnodasError> {
        SnodasDecoder::default().decode(Cursor::new(bytes))
    }
}

pub fn hrrr_field_kind(variable: Variable) -> Option<HrrrFieldKind> {
    Some(match variable {
        Variable::Temperature2m => HrrrFieldKind::Temperature2m,
        Variable::WindU10m => HrrrFieldKind::WindU10m,
        Variable::WindV10m => HrrrFieldKind::WindV10m,
        Variable::Precipitation1h => HrrrFieldKind::Precipitation1h,
        Variable::CategoricalRain => HrrrFieldKind::CategoricalRain,
        Variable::CategoricalSnow => HrrrFieldKind::CategoricalSnow,
        Variable::CategoricalIcePellets => HrrrFieldKind::CategoricalIcePellets,
        Variable::CategoricalFreezingRain => HrrrFieldKind::CategoricalFreezingRain,
        Variable::SnowDepth => HrrrFieldKind::SnowDepth,
        Variable::SurfaceHeight => HrrrFieldKind::SurfaceHeight,
        _ => return None,
    })
}
