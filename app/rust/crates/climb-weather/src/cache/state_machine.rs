use super::{
    CacheKeyError, CacheKeys, CacheStore, ManifestError, PutResult, SourceManifest, StoreError,
    StoredObject,
    manifest::{payload_sha256, validate_payload},
};
use climb_contracts::{
    acquisition::AcquisitionRequest,
    cache::{CacheLease, CacheState},
    time::UtcInstant,
};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CacheOutcome {
    LeaseAcquired,
    LeaseRenewedAfterExpiry,
    LeaseAlreadyOwned,
    Busy,
    Completed,
    AlreadyComplete,
    ConflictQuarantined,
}

#[derive(Debug, Error)]
pub enum StateError {
    #[error(transparent)]
    Key(#[from] CacheKeyError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error("cache JSON is malformed")]
    MalformedJson,
    #[error("lease timestamps or ownership are invalid")]
    InvalidLease,
    #[error("writer does not own the active lease")]
    NotLeaseOwner,
    #[error("manifest identity does not match request")]
    IdentityMismatch,
    #[error("immutable cache object conflicts without a complete manifest")]
    OrphanConflict,
}

pub struct CacheCoordinator<S> {
    store: S,
}

impl<S: CacheStore> CacheCoordinator<S> {
    pub const fn new(store: S) -> Self {
        Self { store }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn acquire(
        &self,
        request: &AcquisitionRequest,
        lease: &CacheLease,
        now: &UtcInstant,
    ) -> Result<CacheOutcome, StateError> {
        self.acquire_inner(request, lease, now, true)
    }

    /// Acquires a lease to compare a newly observed provider checksum with an
    /// immutable completed identity. A conflict can only be quarantined.
    pub fn acquire_revision(
        &self,
        request: &AcquisitionRequest,
        lease: &CacheLease,
        now: &UtcInstant,
    ) -> Result<CacheOutcome, StateError> {
        self.acquire_inner(request, lease, now, false)
    }

    fn acquire_inner(
        &self,
        request: &AcquisitionRequest,
        lease: &CacheLease,
        now: &UtcInstant,
        stop_on_complete: bool,
    ) -> Result<CacheOutcome, StateError> {
        Self::validate_lease(lease, now, false)?;
        let manifest_key = CacheKeys::manifest(request)?;
        if stop_on_complete && let Some(object) = self.store.read(&manifest_key)? {
            let manifest: SourceManifest =
                serde_json::from_slice(&object.bytes).map_err(|_| StateError::MalformedJson)?;
            if manifest.state == CacheState::Complete {
                if manifest.identity.request != *request {
                    return Err(StateError::IdentityMismatch);
                }
                return Ok(CacheOutcome::AlreadyComplete);
            }
        }

        let lock_key = CacheKeys::lock(request)?;
        let encoded = serde_json::to_vec(lease).map_err(|_| StateError::MalformedJson)?;
        let lock = StoredObject {
            bytes: encoded,
            content_type: "application/json".to_owned(),
        };
        if self.store.put_if_absent(&lock_key, lock.clone())? == PutResult::Created {
            return Ok(CacheOutcome::LeaseAcquired);
        }

        let existing = self
            .store
            .read(&lock_key)?
            .ok_or(StoreError::ConditionFailed)?;
        let existing_lease: CacheLease =
            serde_json::from_slice(&existing.bytes).map_err(|_| StateError::MalformedJson)?;
        if existing_lease.writer == lease.writer && existing_lease.expires_at > *now {
            return Ok(CacheOutcome::LeaseAlreadyOwned);
        }
        if existing_lease.expires_at > *now {
            return Ok(CacheOutcome::Busy);
        }
        let checksum = payload_sha256(&existing.bytes);
        match self.store.replace_if_checksum(&lock_key, &checksum, lock) {
            Ok(()) => Ok(CacheOutcome::LeaseRenewedAfterExpiry),
            Err(StoreError::ConditionFailed) => Ok(CacheOutcome::Busy),
            Err(error) => Err(error.into()),
        }
    }

    pub fn complete(
        &self,
        request: &AcquisitionRequest,
        lease: &CacheLease,
        now: &UtcInstant,
        mut manifest: SourceManifest,
        payload: Vec<u8>,
    ) -> Result<CacheOutcome, StateError> {
        Self::validate_lease(lease, now, true)?;
        if manifest.identity.request != *request {
            return Err(StateError::IdentityMismatch);
        }
        manifest.state = CacheState::Complete;
        manifest.bytes = payload.len() as u64;
        manifest.readable()?;
        if payload_sha256(&payload) != *manifest.payload_checksum()? {
            return Err(ManifestError::ChecksumMismatch.into());
        }
        self.require_owner(request, lease, now)?;

        let source_key = CacheKeys::source_object(request)?;
        let manifest_key = CacheKeys::manifest(request)?;
        let staged_key = CacheKeys::staging(request, &lease.writer, "source")?;
        let payload_object = StoredObject {
            bytes: payload,
            content_type: manifest.content_type.clone(),
        };
        let _ = self
            .store
            .put_if_absent(&staged_key, payload_object.clone())?;

        if let Some(existing_object) = self.store.read(&manifest_key)? {
            let existing: SourceManifest = serde_json::from_slice(&existing_object.bytes)
                .map_err(|_| StateError::MalformedJson)?;
            if existing.state == CacheState::Complete && same_artifact(&existing, &manifest)? {
                self.cleanup(request, lease, &staged_key)?;
                return Ok(CacheOutcome::AlreadyComplete);
            }
            return self.quarantine(request, lease, manifest, payload_object, &staged_key);
        }

        match self
            .store
            .put_if_absent(&source_key, payload_object.clone())?
        {
            PutResult::Created => {}
            PutResult::AlreadyExists => {
                let metadata = self
                    .store
                    .head(&source_key)?
                    .ok_or(StoreError::ConditionFailed)?;
                if metadata.sha256 != *manifest.payload_checksum()? {
                    return self.quarantine(request, lease, manifest, payload_object, &staged_key);
                }
            }
        }
        let encoded = serde_json::to_vec(&manifest).map_err(|_| StateError::MalformedJson)?;
        let result = self.store.put_if_absent(
            &manifest_key,
            StoredObject {
                bytes: encoded,
                content_type: "application/json".to_owned(),
            },
        )?;
        if result == PutResult::AlreadyExists {
            let existing = self
                .store
                .read(&manifest_key)?
                .ok_or(StoreError::ConditionFailed)?;
            let existing: SourceManifest =
                serde_json::from_slice(&existing.bytes).map_err(|_| StateError::MalformedJson)?;
            if existing.state == CacheState::Complete && same_artifact(&existing, &manifest)? {
                self.cleanup(request, lease, &staged_key)?;
                return Ok(CacheOutcome::AlreadyComplete);
            }
            return self.quarantine(request, lease, manifest, payload_object, &staged_key);
        }
        self.cleanup(request, lease, &staged_key)?;
        Ok(CacheOutcome::Completed)
    }

    pub fn read_complete(
        &self,
        request: &AcquisitionRequest,
    ) -> Result<Option<Vec<u8>>, StateError> {
        let manifest_key = CacheKeys::manifest(request)?;
        let Some(object) = self.store.read(&manifest_key)? else {
            return Ok(None);
        };
        let manifest: SourceManifest =
            serde_json::from_slice(&object.bytes).map_err(|_| StateError::MalformedJson)?;
        manifest.readable()?;
        if manifest.identity.request != *request {
            return Err(StateError::IdentityMismatch);
        }
        let source_key = CacheKeys::source_object(request)?;
        let source = self
            .store
            .read(&source_key)?
            .ok_or(ManifestError::ByteCountMismatch)?;
        validate_payload(&manifest, &source.bytes)?;
        Ok(Some(source.bytes))
    }

    fn quarantine(
        &self,
        request: &AcquisitionRequest,
        lease: &CacheLease,
        mut manifest: SourceManifest,
        payload: StoredObject,
        staged_key: &super::CacheKey,
    ) -> Result<CacheOutcome, StateError> {
        manifest.state = CacheState::QuarantinedRevision;
        let payload_checksum = manifest.payload_checksum()?.clone();
        let revision_source =
            CacheKeys::quarantined_revision(request, &payload_checksum, "source")?;
        let revision_manifest =
            CacheKeys::quarantined_revision(request, &payload_checksum, "manifest.json")?;
        let _ = self.store.put_if_absent(&revision_source, payload)?;
        let encoded = serde_json::to_vec(&manifest).map_err(|_| StateError::MalformedJson)?;
        let _ = self.store.put_if_absent(
            &revision_manifest,
            StoredObject {
                bytes: encoded,
                content_type: "application/json".to_owned(),
            },
        )?;
        self.cleanup(request, lease, staged_key)?;
        Ok(CacheOutcome::ConflictQuarantined)
    }

    fn require_owner(
        &self,
        request: &AcquisitionRequest,
        lease: &CacheLease,
        now: &UtcInstant,
    ) -> Result<(), StateError> {
        let lock = self
            .store
            .read(&CacheKeys::lock(request)?)?
            .ok_or(StateError::NotLeaseOwner)?;
        let active: CacheLease =
            serde_json::from_slice(&lock.bytes).map_err(|_| StateError::MalformedJson)?;
        if active.writer != lease.writer || active.expires_at <= *now {
            return Err(StateError::NotLeaseOwner);
        }
        Ok(())
    }

    fn cleanup(
        &self,
        request: &AcquisitionRequest,
        lease: &CacheLease,
        staged_key: &super::CacheKey,
    ) -> Result<(), StateError> {
        if let Some(staged) = self.store.head(staged_key)? {
            let _ = self.store.delete_if_checksum(staged_key, &staged.sha256)?;
        }
        let lock_key = CacheKeys::lock(request)?;
        if let Some(lock) = self.store.read(&lock_key)? {
            let active: CacheLease =
                serde_json::from_slice(&lock.bytes).map_err(|_| StateError::MalformedJson)?;
            if active.writer == lease.writer {
                let checksum = payload_sha256(&lock.bytes);
                let _ = self.store.delete_if_checksum(&lock_key, &checksum)?;
            }
        }
        Ok(())
    }

    fn validate_lease(
        lease: &CacheLease,
        now: &UtcInstant,
        require_active: bool,
    ) -> Result<(), StateError> {
        if lease.writer.is_empty()
            || lease.acquired_at > lease.started_at
            || lease.started_at >= lease.expires_at
            || (require_active && lease.expires_at <= *now)
        {
            return Err(StateError::InvalidLease);
        }
        CacheKeys::staging(&lease_identity_probe(), &lease.writer, "probe")?;
        Ok(())
    }
}

fn same_artifact(left: &SourceManifest, right: &SourceManifest) -> Result<bool, ManifestError> {
    Ok(left.source_sha256 == right.source_sha256
        && left.payload_checksum()? == right.payload_checksum()?)
}

fn lease_identity_probe() -> AcquisitionRequest {
    use climb_contracts::{
        Version1,
        acquisition::{FixedRegion, Product, Provider, SourceVersion, Variable},
        time::CalendarDate,
    };
    AcquisitionRequest {
        version: Version1,
        provider: Provider::Nohrsc,
        product: Product::Snodas,
        source_version: SourceVersion::G02158V1,
        date: CalendarDate::parse("2000-01-01").expect("static date is valid"),
        hour: None,
        variable: Variable::SnowDepth,
        fixed_region: FixedRegion::Conus,
        chunk: None,
    }
}
