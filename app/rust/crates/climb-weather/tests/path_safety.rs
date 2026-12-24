use climb_contracts::{
    Version1,
    acquisition::{AcquisitionRequest, FixedRegion, Product, Provider, SourceVersion, Variable},
    cache::Sha256,
    time::CalendarDate,
};
use climb_weather::cache::{CacheKey, CacheKeys, NceiStationId};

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

#[test]
fn traversal_and_unsafe_tokens_are_rejected() {
    for value in ["../x", "x/../y", "/x", "x\\y", "x//y", "x/./y"] {
        assert!(CacheKey::parse(value).is_err(), "accepted {value}");
    }
    let request = request();
    assert!(CacheKeys::staging(&request, "../writer", "source").is_err());
    assert!(CacheKeys::staging(&request, "SYNTHETIC_WRITER", "../source").is_err());
    let checksum = Sha256::parse("a".repeat(64)).unwrap();
    assert!(CacheKeys::quarantined_revision(&request, &checksum, "../manifest.json").is_err());
}

#[test]
fn ncei_contract_accepts_only_typed_station_and_archive_tokens() {
    let station = NceiStationId::parse("SYNTHETIC-001").unwrap();
    assert_eq!(
        CacheKeys::ncei_contract("archive-v1", 2026, &station)
            .unwrap()
            .as_str(),
        "weather-cache/ncei/global-hourly/archive-v1/pnw-stations/2026/SYNTHETIC-001.csv.zst"
    );
    assert!(NceiStationId::parse("../station").is_err());
    assert!(CacheKeys::ncei_contract("../v1", 2026, &station).is_err());
}

#[test]
fn incoherent_or_route_shaped_requests_have_no_key() {
    let mut request = request();
    request.fixed_region = FixedRegion::PnwV1;
    assert!(CacheKeys::source_object(&request).is_err());
    request.fixed_region = FixedRegion::Conus;
    request.chunk = Some(7);
    assert!(CacheKeys::source_object(&request).is_err());
}
