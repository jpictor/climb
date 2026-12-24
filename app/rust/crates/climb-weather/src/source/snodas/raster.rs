use super::{SnodasError, SnodasHeader};
use climb_contracts::cache::Sha256;

#[derive(Clone, Debug, PartialEq)]
pub struct SnodasRaster {
    pub header: SnodasHeader,
    pub source_sha256: Sha256,
    values: Vec<i16>,
}

impl SnodasRaster {
    pub(crate) fn new(header: SnodasHeader, source_sha256: Sha256, values: Vec<i16>) -> Self {
        Self {
            header,
            source_sha256,
            values,
        }
    }

    pub fn cell(&self, row: usize, column: usize) -> Result<Option<f64>, SnodasError> {
        if row >= self.header.rows || column >= self.header.columns {
            return Err(SnodasError::OutsideGrid);
        }
        let index = row
            .checked_mul(self.header.columns)
            .and_then(|base| base.checked_add(column))
            .ok_or(SnodasError::InvalidDimensions)?;
        Ok(self.scaled(self.values[index]))
    }

    pub fn values(&self) -> impl ExactSizeIterator<Item = Option<f64>> + '_ {
        self.values.iter().copied().map(|raw| self.scaled(raw))
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn scaled(&self, raw: i16) -> Option<f64> {
        (raw != self.header.no_data).then(|| f64::from(raw) * self.header.scale)
    }
}
