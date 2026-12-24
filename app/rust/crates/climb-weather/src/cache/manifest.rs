use climb_contracts::{
    Version1,
    cache::{CacheIdentity, CacheState, RetentionClass, Sha256},
    time::UtcInstant,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256 as Sha256Hasher};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectRange {
    pub start: u64,
    pub end_inclusive: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleMetadata {
    pub retention: RetentionClass,
    pub immutable: bool,
    pub complete_manifest_required: bool,
}

/// Storage-neutral source record. A reader must reject every state except `complete`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceManifest {
    pub version: Version1,
    pub identity: CacheIdentity,
    pub state: CacheState,
    pub source_object: String,
    pub source_range: Option<ObjectRange>,
    pub source_sha256: Sha256,
    pub normalized_sha256: Option<Sha256>,
    pub bytes: u64,
    pub content_type: String,
    pub native_valid_from: UtcInstant,
    pub native_valid_to: UtcInstant,
    pub retrieved_at: UtcInstant,
    pub decoder: String,
    pub citation: String,
    pub lifecycle: LifecycleMetadata,
    pub metadata: BTreeMap<String, String>,
}

impl SourceManifest {
    pub fn readable(&self) -> Result<(), ManifestError> {
        if self.state != CacheState::Complete || !self.lifecycle.complete_manifest_required {
            return Err(ManifestError::NotComplete);
        }
        if !self.lifecycle.immutable {
            return Err(ManifestError::MutableCompleteObject);
        }
        if self.native_valid_to <= self.native_valid_from {
            return Err(ManifestError::InvalidValidity);
        }
        if self.bytes == 0 || self.content_type.trim().is_empty() {
            return Err(ManifestError::InvalidMetadata);
        }
        self.payload_checksum()?;
        Ok(())
    }

    pub fn payload_checksum(&self) -> Result<&Sha256, ManifestError> {
        match self.lifecycle.retention {
            RetentionClass::RawSource => Ok(&self.source_sha256),
            RetentionClass::Normalized => self
                .normalized_sha256
                .as_ref()
                .ok_or(ManifestError::MissingNormalizedChecksum),
            RetentionClass::Snapshot => Ok(self
                .normalized_sha256
                .as_ref()
                .unwrap_or(&self.source_sha256)),
        }
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum ManifestError {
    #[error("manifest is not complete and readable")]
    NotComplete,
    #[error("complete cache object is not immutable")]
    MutableCompleteObject,
    #[error("native validity range is invalid")]
    InvalidValidity,
    #[error("manifest metadata is invalid")]
    InvalidMetadata,
    #[error("normalized cache object is missing its payload checksum")]
    MissingNormalizedChecksum,
    #[error("payload byte count does not match manifest")]
    ByteCountMismatch,
    #[error("payload checksum does not match manifest")]
    ChecksumMismatch,
}

pub fn payload_sha256(bytes: &[u8]) -> Sha256 {
    let digest = Sha256Hasher::digest(bytes);
    let encoded = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Sha256::parse(encoded).expect("SHA-256 encoding is always lowercase hexadecimal")
}

pub fn validate_payload(manifest: &SourceManifest, bytes: &[u8]) -> Result<(), ManifestError> {
    manifest.readable()?;
    if manifest.bytes != bytes.len() as u64 {
        return Err(ManifestError::ByteCountMismatch);
    }
    if payload_sha256(bytes) != *manifest.payload_checksum()? {
        return Err(ManifestError::ChecksumMismatch);
    }
    Ok(())
}
