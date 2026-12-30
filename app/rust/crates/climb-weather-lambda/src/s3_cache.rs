//! The weather cache in S3. Implements the storage-neutral `CacheStore` trait with S3
//! conditional writes: create-only puts (`If-None-Match: *`) and checksum-guarded replace and
//! delete (`If-Match` on the ETag of the object whose SHA-256 metadata matched). Every object
//! records its SHA-256 in `x-amz-meta-sha256`. Staging objects (`.../_tmp/<writer>/<file>`) are
//! tagged `climb-staging=1`, which the bucket's lifecycle rule expires after a day.
//!
//! The trait is synchronous: call these methods only from blocking threads (`spawn_blocking`).

use aws_sdk_s3::{Client, error::SdkError, primitives::ByteStream};
use climb_weather::{
    cache::{CacheKey, CacheStore, ObjectMetadata, PutResult, StoreError, StoredObject},
    contracts::cache::Sha256,
};
use sha2::Digest;

pub const SHA256_METADATA: &str = "sha256";
pub const STAGING_TAG: &str = "climb-staging=1";

#[derive(Clone)]
pub struct S3CacheStore {
    client: Client,
    bucket: String,
    handle: tokio::runtime::Handle,
}

/// Lowercase hexadecimal SHA-256 of a payload.
pub fn sha256_hex(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether a cache key is a staging object written before a manifest completes.
pub fn is_staging_key(key: &CacheKey) -> bool {
    key.as_str().contains("/_tmp/")
}

fn status<E>(error: &SdkError<E>) -> Option<u16> {
    error
        .raw_response()
        .map(|response| response.status().as_u16())
}

struct Head {
    metadata: ObjectMetadata,
    etag: String,
}

impl S3CacheStore {
    pub fn new(client: Client, bucket: impl Into<String>, handle: tokio::runtime::Handle) -> Self {
        Self {
            client,
            bucket: bucket.into(),
            handle,
        }
    }

    fn head_with_etag(&self, key: &CacheKey) -> Result<Option<Head>, StoreError> {
        let result = self.handle.block_on(
            self.client
                .head_object()
                .bucket(&self.bucket)
                .key(key.as_str())
                .send(),
        );
        let output = match result {
            Ok(output) => output,
            Err(error) if status(&error) == Some(404) => return Ok(None),
            Err(_) => return Err(StoreError::Backend),
        };
        let sha256 = output
            .metadata()
            .and_then(|metadata| metadata.get(SHA256_METADATA))
            .and_then(|value| Sha256::parse(value.clone()).ok())
            .ok_or(StoreError::Backend)?;
        let bytes = output
            .content_length()
            .and_then(|length| u64::try_from(length).ok())
            .ok_or(StoreError::Backend)?;
        let etag = output.e_tag().ok_or(StoreError::Backend)?.to_owned();
        Ok(Some(Head {
            metadata: ObjectMetadata {
                bytes,
                sha256,
                content_type: output
                    .content_type()
                    .unwrap_or("application/octet-stream")
                    .to_owned(),
            },
            etag,
        }))
    }

    fn put(
        &self,
        key: &CacheKey,
        object: StoredObject,
        condition: PutCondition<'_>,
    ) -> Result<(), PutFailure> {
        let checksum = sha256_hex(&object.bytes);
        let mut request = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(key.as_str())
            .content_type(object.content_type)
            .metadata(SHA256_METADATA, checksum)
            .body(ByteStream::from(object.bytes));
        if is_staging_key(key) {
            request = request.tagging(STAGING_TAG);
        }
        request = match condition {
            PutCondition::Absent => request.if_none_match("*"),
            PutCondition::Etag(etag) => request.if_match(etag),
        };
        match self.handle.block_on(request.send()) {
            Ok(_) => Ok(()),
            Err(error) if status(&error) == Some(412) => Err(PutFailure::Condition),
            Err(_) => Err(PutFailure::Backend),
        }
    }
}

enum PutCondition<'a> {
    Absent,
    Etag(&'a str),
}

enum PutFailure {
    Condition,
    Backend,
}

impl CacheStore for S3CacheStore {
    fn head(&self, key: &CacheKey) -> Result<Option<ObjectMetadata>, StoreError> {
        Ok(self.head_with_etag(key)?.map(|head| head.metadata))
    }

    fn read(&self, key: &CacheKey) -> Result<Option<StoredObject>, StoreError> {
        self.handle.block_on(async {
            let output = self
                .client
                .get_object()
                .bucket(&self.bucket)
                .key(key.as_str())
                .send()
                .await;
            let output = match output {
                Ok(output) => output,
                Err(error) if status(&error) == Some(404) => return Ok(None),
                Err(_) => return Err(StoreError::Backend),
            };
            let content_type = output
                .content_type()
                .unwrap_or("application/octet-stream")
                .to_owned();
            let bytes = output
                .body
                .collect()
                .await
                .map_err(|_| StoreError::Backend)?
                .into_bytes()
                .to_vec();
            Ok(Some(StoredObject {
                bytes,
                content_type,
            }))
        })
    }

    fn put_if_absent(&self, key: &CacheKey, object: StoredObject) -> Result<PutResult, StoreError> {
        match self.put(key, object, PutCondition::Absent) {
            Ok(()) => Ok(PutResult::Created),
            Err(PutFailure::Condition) => Ok(PutResult::AlreadyExists),
            Err(PutFailure::Backend) => Err(StoreError::Backend),
        }
    }

    fn replace_if_checksum(
        &self,
        key: &CacheKey,
        expected: &Sha256,
        object: StoredObject,
    ) -> Result<(), StoreError> {
        let head = self
            .head_with_etag(key)?
            .ok_or(StoreError::ConditionFailed)?;
        if head.metadata.sha256 != *expected {
            return Err(StoreError::ConditionFailed);
        }
        match self.put(key, object, PutCondition::Etag(&head.etag)) {
            Ok(()) => Ok(()),
            Err(PutFailure::Condition) => Err(StoreError::ConditionFailed),
            Err(PutFailure::Backend) => Err(StoreError::Backend),
        }
    }

    fn delete_if_checksum(&self, key: &CacheKey, expected: &Sha256) -> Result<bool, StoreError> {
        let Some(head) = self.head_with_etag(key)? else {
            return Ok(false);
        };
        if head.metadata.sha256 != *expected {
            return Ok(false);
        }
        let result = self.handle.block_on(
            self.client
                .delete_object()
                .bucket(&self.bucket)
                .key(key.as_str())
                .if_match(head.etag)
                .send(),
        );
        match result {
            Ok(_) => Ok(true),
            Err(error) if matches!(status(&error), Some(404 | 412)) => Ok(false),
            Err(_) => Err(StoreError::Backend),
        }
    }
}
