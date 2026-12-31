use thiserror::Error;

#[derive(Debug, Error, Eq, PartialEq)]
pub enum ContractError {
    #[error("value must be finite")]
    NonFinite,
    #[error("UTC instant must be a whole-second RFC 3339 value ending in Z")]
    InvalidUtc,
    #[error("SHA-256 must contain exactly 64 lowercase hexadecimal characters")]
    InvalidSha256,
    #[error("date must be a valid YYYY-MM-DD value")]
    InvalidDate,
    #[error("hour must be between 0 and 23")]
    InvalidHour,
    #[error("invalid storage key")]
    InvalidStorageKey,
    #[error("segment end must be after segment start")]
    InvalidSegment,
    #[error("time window must lie in the contract range, end after start, at most 48 hours")]
    InvalidWindow,
    #[error("acquisition message kind and fields do not match")]
    InvalidAcquisitionMessage,
}
