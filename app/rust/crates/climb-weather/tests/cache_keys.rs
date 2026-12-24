use climb_contracts::{
    Version1,
    acquisition::{AcquisitionRequest, FixedRegion, Product, Provider, SourceVersion, Variable},
    time::{CalendarDate, Hour},
};
use climb_weather::cache::{BucketScope, CacheKeys};

fn request(product: Product, variable: Variable) -> AcquisitionRequest {
    let (provider, source_version, region, hour, chunk) = match product {
        Product::Snodas => (
            Provider::Nohrsc,
            SourceVersion::G02158V1,
            FixedRegion::Conus,
            None,
            None,
        ),
        Product::Awdb => (
            Provider::Nrcs,
            SourceVersion::AwdbV1,
            FixedRegion::PnwV1,
            None,
            (variable == Variable::StationObservations).then_some(1),
        ),
        Product::Hrrr => (
            Provider::Noaa,
            SourceVersion::HrrrV1,
            FixedRegion::Conus,
            Some(Hour::new(7).unwrap()),
            None,
        ),
        Product::GlobalHourly => unreachable!(),
    };
    AcquisitionRequest {
        version: Version1,
        provider,
        product,
        source_version,
        date: CalendarDate::parse("2026-01-02").unwrap(),
        hour,
        variable,
        fixed_region: region,
        chunk,
    }
}

#[test]
fn exact_route_independent_keys_are_stable() {
    let snodas = request(Product::Snodas, Variable::SnowDepth);
    assert_eq!(
        CacheKeys::source_object(&snodas).unwrap().as_str(),
        "weather-cache/nohrsc/snodas/g02158-v1/conus/2026/01/02/source.tar"
    );
    assert_eq!(
        CacheKeys::manifest(&snodas).unwrap().as_str(),
        "weather-cache/nohrsc/snodas/g02158-v1/conus/2026/01/02/_state/snow-depth/manifest.json"
    );

    let awdb = request(Product::Awdb, Variable::StationObservations);
    assert_eq!(
        CacheKeys::source_object(&awdb).unwrap().as_str(),
        "weather-cache/nrcs/awdb-v1/pnw-v1/2026/01/02/chunk-1.json"
    );
    let awdb_catalog = request(Product::Awdb, Variable::StationCatalog);
    assert_eq!(
        CacheKeys::source_object(&awdb_catalog).unwrap().as_str(),
        "weather-cache/nrcs/awdb-v1/pnw-v1/2026/01/02/chunk-0.json"
    );

    let hrrr = request(Product::Hrrr, Variable::Temperature2m);
    assert_eq!(
        CacheKeys::source_object(&hrrr).unwrap().as_str(),
        "weather-cache/noaa/hrrr/hrrr-v1/conus/2026/01/02/07/tmp-2m.grib2"
    );
    let mut normalized = hrrr.clone();
    normalized.fixed_region = FixedRegion::PnwV1;
    assert_eq!(
        CacheKeys::source_object(&normalized).unwrap().as_str(),
        "weather-cache/noaa/hrrr/hrrr-v1/pnw-v1/2026/01/02/07/cube-v1-tmp-2m.bin.zst"
    );
    assert_eq!(
        CacheKeys::manifest(&normalized).unwrap().as_str(),
        "weather-cache/noaa/hrrr/hrrr-v1/pnw-v1/2026/01/02/07/_state/cube-v1-tmp-2m/manifest.json"
    );

    let mut second_hrrr = normalized.clone();
    second_hrrr.variable = Variable::WindU10m;
    assert_ne!(
        CacheKeys::source_object(&normalized).unwrap(),
        CacheKeys::source_object(&second_hrrr).unwrap()
    );
    assert_ne!(
        CacheKeys::manifest(&normalized).unwrap(),
        CacheKeys::manifest(&second_hrrr).unwrap()
    );
    let mut second_awdb = awdb.clone();
    second_awdb.chunk = Some(2);
    assert_ne!(
        CacheKeys::lock(&awdb).unwrap(),
        CacheKeys::lock(&second_awdb).unwrap()
    );
    let mut second_snodas = snodas.clone();
    second_snodas.variable = Variable::SnowWaterEquivalent;
    assert_ne!(
        CacheKeys::manifest(&snodas).unwrap(),
        CacheKeys::manifest(&second_snodas).unwrap()
    );
}

#[test]
fn dev_and_prod_are_explicit_separate_scopes_not_key_components() {
    assert_ne!(BucketScope::Dev, BucketScope::Prod);
    assert_eq!(BucketScope::Dev.name(), "dev");
    assert_eq!(BucketScope::Prod.name(), "prod");
    let request = request(Product::Snodas, Variable::SnowDepth);
    let key = CacheKeys::source_object(&request).unwrap();
    assert!(!key.as_str().contains("dev"));
    assert!(!key.as_str().contains("prod"));
}
