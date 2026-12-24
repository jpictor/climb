use crate::cache::{CacheKey, CacheKeyError, CacheKeys, NceiStationId};

/// Contract-only NCEI identity. R1 intentionally has no parser or acquisition client.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NceiArchiveContract {
    pub archive_version: String,
    pub year: u16,
    pub station: NceiStationId,
}

impl NceiArchiveContract {
    pub fn cache_key(&self) -> Result<CacheKey, CacheKeyError> {
        CacheKeys::ncei_contract(&self.archive_version, self.year, &self.station)
    }
}
