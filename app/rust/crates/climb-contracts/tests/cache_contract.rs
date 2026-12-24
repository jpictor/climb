use climb_contracts::cache::{CacheLease, CacheManifest, Sha256};

#[test]
fn lowercase_sha256_is_mandatory() {
    assert!(Sha256::parse("a".repeat(64)).is_ok());
    assert!(Sha256::parse("A".repeat(64)).is_err());
    assert!(Sha256::parse("g".repeat(64)).is_err());
    assert!(Sha256::parse("a".repeat(63)).is_err());
}

#[test]
fn cache_manifest_and_lease_round_trip() {
    let manifest_json = r#"{
        "version":1,
        "identity":{"version":1,"request":{"version":1,"provider":"nohrsc","product":"snodas","source_version":"g02158-v1","date":"2026-01-02","hour":null,"variable":"snow_depth","fixed_region":"conus","chunk":null}},
        "state":"complete","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":10,"content_type":"application/octet-stream",
        "retrieved_at":"2026-01-02T03:04:05Z","valid_from":"2026-01-02T06:00:00Z","valid_to":"2026-01-03T06:00:00Z",
        "retention":"raw_source","decoder":"snodas-g02158-v1","citation":"PUBLIC_SOURCE","metadata":{"scope":"full_conus"}
    }"#;
    let parsed: CacheManifest = serde_json::from_str(manifest_json).unwrap();
    let encoded = serde_json::to_string(&parsed).unwrap();
    let reparsed: CacheManifest = serde_json::from_str(&encoded).unwrap();
    assert_eq!(parsed, reparsed);

    let lease_json = r#"{"version":1,"writer":"SYNTHETIC_WRITER","acquired_at":"2026-01-02T03:04:05Z","started_at":"2026-01-02T03:04:05Z","expires_at":"2026-01-02T03:14:05Z"}"#;
    let lease: CacheLease = serde_json::from_str(lease_json).unwrap();
    assert_eq!(
        lease,
        serde_json::from_str(&serde_json::to_string(&lease).unwrap()).unwrap()
    );
}
