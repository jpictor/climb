use super::{CacheKey, manifest::payload_sha256};
use climb_contracts::cache::Sha256;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredObject {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObjectMetadata {
    pub bytes: u64,
    pub sha256: Sha256,
    pub content_type: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PutResult {
    Created,
    AlreadyExists,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum StoreError {
    #[error("cache store failed")]
    Backend,
    #[error("conditional operation lost")]
    ConditionFailed,
}

/// Minimal operations required by the cache state machine. Implementations may be local or remote.
pub trait CacheStore: Send + Sync {
    fn head(&self, key: &CacheKey) -> Result<Option<ObjectMetadata>, StoreError>;
    fn read(&self, key: &CacheKey) -> Result<Option<StoredObject>, StoreError>;
    fn put_if_absent(&self, key: &CacheKey, object: StoredObject) -> Result<PutResult, StoreError>;
    fn replace_if_checksum(
        &self,
        key: &CacheKey,
        expected: &Sha256,
        object: StoredObject,
    ) -> Result<(), StoreError>;
    fn delete_if_checksum(&self, key: &CacheKey, expected: &Sha256) -> Result<bool, StoreError>;
}

#[derive(Clone, Default)]
pub struct MemoryCacheStore {
    objects: Arc<Mutex<BTreeMap<CacheKey, StoredObject>>>,
}

impl MemoryCacheStore {
    pub fn keys(&self) -> Result<Vec<CacheKey>, StoreError> {
        let objects = self.objects.lock().map_err(|_| StoreError::Backend)?;
        Ok(objects.keys().cloned().collect())
    }
}

impl CacheStore for MemoryCacheStore {
    fn head(&self, key: &CacheKey) -> Result<Option<ObjectMetadata>, StoreError> {
        let objects = self.objects.lock().map_err(|_| StoreError::Backend)?;
        Ok(objects.get(key).map(|object| ObjectMetadata {
            bytes: object.bytes.len() as u64,
            sha256: payload_sha256(&object.bytes),
            content_type: object.content_type.clone(),
        }))
    }

    fn read(&self, key: &CacheKey) -> Result<Option<StoredObject>, StoreError> {
        let objects = self.objects.lock().map_err(|_| StoreError::Backend)?;
        Ok(objects.get(key).cloned())
    }

    fn put_if_absent(&self, key: &CacheKey, object: StoredObject) -> Result<PutResult, StoreError> {
        let mut objects = self.objects.lock().map_err(|_| StoreError::Backend)?;
        if objects.contains_key(key) {
            return Ok(PutResult::AlreadyExists);
        }
        objects.insert(key.clone(), object);
        Ok(PutResult::Created)
    }

    fn replace_if_checksum(
        &self,
        key: &CacheKey,
        expected: &Sha256,
        object: StoredObject,
    ) -> Result<(), StoreError> {
        let mut objects = self.objects.lock().map_err(|_| StoreError::Backend)?;
        let existing = objects.get(key).ok_or(StoreError::ConditionFailed)?;
        if payload_sha256(&existing.bytes) != *expected {
            return Err(StoreError::ConditionFailed);
        }
        objects.insert(key.clone(), object);
        Ok(())
    }

    fn delete_if_checksum(&self, key: &CacheKey, expected: &Sha256) -> Result<bool, StoreError> {
        let mut objects = self.objects.lock().map_err(|_| StoreError::Backend)?;
        let matches = objects
            .get(key)
            .map(|object| payload_sha256(&object.bytes) == *expected)
            .unwrap_or(false);
        if matches {
            objects.remove(key);
        }
        Ok(matches)
    }
}
