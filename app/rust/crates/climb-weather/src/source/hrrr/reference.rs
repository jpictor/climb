use super::{HrrrError, HrrrExpected, HrrrField};

/// Contract for a future independently reviewed decoder comparison. R1 does not
/// execute a process, load native code, or provide an implementation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReferenceRequest {
    pub expected: HrrrExpected,
}

pub trait ReferenceAdapter {
    fn decode_reference(
        &self,
        _bytes: &[u8],
        _request: ReferenceRequest,
    ) -> Result<HrrrField, HrrrError> {
        Err(HrrrError::ReferenceAdapterUnavailable)
    }
}
