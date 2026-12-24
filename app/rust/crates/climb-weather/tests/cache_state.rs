use climb_contracts::{
    Version1,
    acquisition::{AcquisitionRequest, FixedRegion, Product, Provider, SourceVersion, Variable},
    cache::{CacheIdentity, CacheLease, CacheState, RetentionClass},
    time::{CalendarDate, Hour, UtcInstant},
};
use climb_weather::cache::{
    CacheCoordinator, CacheOutcome, LifecycleMetadata, MemoryCacheStore, SourceManifest,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn instant(value: &str) -> UtcInstant {
    UtcInstant::parse(value).unwrap()
}

fn request() -> AcquisitionRequest {
    AcquisitionRequest {
        version: Version1,
        provider: Provider::Nohrsc,
        product: Product::Snodas,
        source_version: SourceVersion::G02158V1,
        date: CalendarDate::parse("2026-01-02").unwrap(),
        hour: None,
        variable: Variable::SnowDepth,
        fixed_region: FixedRegion::Conus,
        chunk: None,
    }
}

fn lease(writer: &str, starts: &str, expires: &str) -> CacheLease {
    CacheLease {
        version: Version1,
        writer: writer.to_owned(),
        acquired_at: instant(starts),
        started_at: instant(starts),
        expires_at: instant(expires),
    }
}

fn checksum(bytes: &[u8]) -> climb_contracts::cache::Sha256 {
    climb_contracts::cache::Sha256::parse(format!("{:x}", Sha256::digest(bytes))).unwrap()
}

fn manifest(request: &AcquisitionRequest, payload: &[u8]) -> SourceManifest {
    SourceManifest {
        version: Version1,
        identity: CacheIdentity {
            version: Version1,
            request: request.clone(),
        },
        state: CacheState::Staged,
        source_object: "PUBLIC_SOURCE".to_owned(),
        source_range: None,
        source_sha256: checksum(payload),
        normalized_sha256: None,
        bytes: payload.len() as u64,
        content_type: "application/x-tar".to_owned(),
        native_valid_from: instant("2026-01-02T06:00:00Z"),
        native_valid_to: instant("2026-01-03T06:00:00Z"),
        retrieved_at: instant("2026-01-02T07:00:00Z"),
        decoder: "snodas-g02158-v1".to_owned(),
        citation: "PUBLIC_SOURCE".to_owned(),
        lifecycle: LifecycleMetadata {
            retention: RetentionClass::RawSource,
            immutable: true,
            complete_manifest_required: true,
        },
        metadata: BTreeMap::from([("scope".to_owned(), "full_conus".to_owned())]),
    }
}

fn normalized_manifest(
    request: &AcquisitionRequest,
    source_payload: &[u8],
    normalized_payload: &[u8],
) -> SourceManifest {
    let mut result = manifest(request, source_payload);
    result.normalized_sha256 = Some(checksum(normalized_payload));
    result.content_type = "application/zstd".to_owned();
    result.lifecycle.retention = RetentionClass::Normalized;
    result
}

#[test]
fn lease_ownership_losers_and_expiry_are_deterministic() {
    let coordinator = CacheCoordinator::new(MemoryCacheStore::default());
    let request = request();
    let now = instant("2026-01-02T07:00:00Z");
    let first = lease(
        "SYNTHETIC_WRITER_A",
        "2026-01-02T06:59:00Z",
        "2026-01-02T07:10:00Z",
    );
    assert_eq!(
        coordinator.acquire(&request, &first, &now).unwrap(),
        CacheOutcome::LeaseAcquired
    );
    assert_eq!(
        coordinator.acquire(&request, &first, &now).unwrap(),
        CacheOutcome::LeaseAlreadyOwned
    );
    let loser = lease(
        "SYNTHETIC_WRITER_B",
        "2026-01-02T07:00:00Z",
        "2026-01-02T07:11:00Z",
    );
    assert_eq!(
        coordinator.acquire(&request, &loser, &now).unwrap(),
        CacheOutcome::Busy
    );
    let after_expiry = instant("2026-01-02T07:10:00Z");
    let winner = lease(
        "SYNTHETIC_WRITER_B",
        "2026-01-02T07:10:00Z",
        "2026-01-02T07:20:00Z",
    );
    assert_eq!(
        coordinator
            .acquire(&request, &winner, &after_expiry)
            .unwrap(),
        CacheOutcome::LeaseRenewedAfterExpiry
    );
}

#[test]
fn only_complete_manifest_makes_validated_payload_readable() {
    let coordinator = CacheCoordinator::new(MemoryCacheStore::default());
    let request = request();
    assert!(coordinator.read_complete(&request).unwrap().is_none());
    let now = instant("2026-01-02T07:00:00Z");
    let lease = lease(
        "SYNTHETIC_WRITER_A",
        "2026-01-02T06:59:00Z",
        "2026-01-02T07:10:00Z",
    );
    coordinator.acquire(&request, &lease, &now).unwrap();
    let payload = b"SYNTHETIC_SOURCE".to_vec();
    assert_eq!(
        coordinator
            .complete(
                &request,
                &lease,
                &now,
                manifest(&request, &payload),
                payload.clone()
            )
            .unwrap(),
        CacheOutcome::Completed
    );
    assert_eq!(coordinator.read_complete(&request).unwrap(), Some(payload));
    assert_eq!(
        coordinator.acquire(&request, &lease, &now).unwrap(),
        CacheOutcome::AlreadyComplete
    );
}

#[test]
fn same_date_variables_have_independent_manifest_and_lease_state() {
    let coordinator = CacheCoordinator::new(MemoryCacheStore::default());
    let depth = request();
    let mut swe = depth.clone();
    swe.variable = Variable::SnowWaterEquivalent;
    let now = instant("2026-01-02T07:00:00Z");
    let depth_lease = lease(
        "SYNTHETIC_WRITER_A",
        "2026-01-02T06:59:00Z",
        "2026-01-02T07:10:00Z",
    );
    let swe_lease = lease(
        "SYNTHETIC_WRITER_B",
        "2026-01-02T06:59:00Z",
        "2026-01-02T07:10:00Z",
    );
    assert_eq!(
        coordinator.acquire(&depth, &depth_lease, &now).unwrap(),
        CacheOutcome::LeaseAcquired
    );
    assert_eq!(
        coordinator.acquire(&swe, &swe_lease, &now).unwrap(),
        CacheOutcome::LeaseAcquired
    );
    let payload = b"SYNTHETIC_SHARED_ARCHIVE".to_vec();
    assert_eq!(
        coordinator
            .complete(
                &depth,
                &depth_lease,
                &now,
                manifest(&depth, &payload),
                payload.clone()
            )
            .unwrap(),
        CacheOutcome::Completed
    );
    assert_eq!(
        coordinator
            .complete(
                &swe,
                &swe_lease,
                &now,
                manifest(&swe, &payload),
                payload.clone()
            )
            .unwrap(),
        CacheOutcome::Completed
    );
    assert_eq!(
        coordinator.read_complete(&depth).unwrap(),
        Some(payload.clone())
    );
    assert_eq!(coordinator.read_complete(&swe).unwrap(), Some(payload));
}

#[test]
fn normalized_hrrr_uses_output_checksum_for_completion_reads_and_conflicts() {
    let coordinator = CacheCoordinator::new(MemoryCacheStore::default());
    let request = AcquisitionRequest {
        version: Version1,
        provider: Provider::Noaa,
        product: Product::Hrrr,
        source_version: SourceVersion::HrrrV1,
        date: CalendarDate::parse("2026-01-02").unwrap(),
        hour: Some(Hour::new(7).unwrap()),
        variable: Variable::Temperature2m,
        fixed_region: FixedRegion::PnwV1,
        chunk: None,
    };
    let now = instant("2026-01-02T07:00:00Z");
    let first_lease = lease(
        "SYNTHETIC_WRITER_A",
        "2026-01-02T06:59:00Z",
        "2026-01-02T07:10:00Z",
    );
    let source = b"SYNTHETIC_FULL_CONUS_SOURCE";
    let normalized = b"SYNTHETIC_TEMPERATURE_CUBE".to_vec();
    let first_manifest = normalized_manifest(&request, source, &normalized);
    assert_ne!(first_manifest.source_sha256, checksum(&normalized));
    coordinator.acquire(&request, &first_lease, &now).unwrap();
    assert_eq!(
        coordinator
            .complete(
                &request,
                &first_lease,
                &now,
                first_manifest.clone(),
                normalized.clone(),
            )
            .unwrap(),
        CacheOutcome::Completed
    );
    assert_eq!(
        coordinator.read_complete(&request).unwrap(),
        Some(normalized.clone())
    );

    let same_lease = lease(
        "SYNTHETIC_WRITER_B",
        "2026-01-02T07:01:00Z",
        "2026-01-02T07:11:00Z",
    );
    let later = instant("2026-01-02T07:01:00Z");
    coordinator
        .acquire_revision(&request, &same_lease, &later)
        .unwrap();
    assert_eq!(
        coordinator
            .complete(
                &request,
                &same_lease,
                &later,
                first_manifest,
                normalized.clone(),
            )
            .unwrap(),
        CacheOutcome::AlreadyComplete
    );

    let conflict_lease = lease(
        "SYNTHETIC_WRITER_C",
        "2026-01-02T07:02:00Z",
        "2026-01-02T07:12:00Z",
    );
    let conflict_time = instant("2026-01-02T07:02:00Z");
    coordinator
        .acquire_revision(&request, &conflict_lease, &conflict_time)
        .unwrap();
    let changed = b"SYNTHETIC_CHANGED_CUBE".to_vec();
    assert_eq!(
        coordinator
            .complete(
                &request,
                &conflict_lease,
                &conflict_time,
                normalized_manifest(&request, source, &changed),
                changed,
            )
            .unwrap(),
        CacheOutcome::ConflictQuarantined
    );
    assert_eq!(
        coordinator.read_complete(&request).unwrap(),
        Some(normalized)
    );
    assert!(
        coordinator
            .store()
            .keys()
            .unwrap()
            .iter()
            .any(|key| key.as_str().contains("/revisions/sha256-"))
    );
}

#[test]
fn changed_provider_checksum_is_quarantined_without_overwrite() {
    let coordinator = CacheCoordinator::new(MemoryCacheStore::default());
    let request = request();
    let now = instant("2026-01-02T07:00:00Z");
    let first_lease = lease(
        "SYNTHETIC_WRITER_A",
        "2026-01-02T06:59:00Z",
        "2026-01-02T07:10:00Z",
    );
    let base = b"SYNTHETIC_BASE".to_vec();
    coordinator.acquire(&request, &first_lease, &now).unwrap();
    coordinator
        .complete(
            &request,
            &first_lease,
            &now,
            manifest(&request, &base),
            base.clone(),
        )
        .unwrap();

    let revision_lease = lease(
        "SYNTHETIC_WRITER_B",
        "2026-01-02T07:01:00Z",
        "2026-01-02T07:11:00Z",
    );
    let later = instant("2026-01-02T07:01:00Z");
    assert_eq!(
        coordinator
            .acquire_revision(&request, &revision_lease, &later)
            .unwrap(),
        CacheOutcome::LeaseAcquired
    );
    let changed = b"SYNTHETIC_CHANGED".to_vec();
    assert_eq!(
        coordinator
            .complete(
                &request,
                &revision_lease,
                &later,
                manifest(&request, &changed),
                changed,
            )
            .unwrap(),
        CacheOutcome::ConflictQuarantined
    );
    assert_eq!(coordinator.read_complete(&request).unwrap(), Some(base));
    assert!(
        coordinator
            .store()
            .keys()
            .unwrap()
            .iter()
            .any(|key| key.as_str().contains("/revisions/sha256-"))
    );
}
