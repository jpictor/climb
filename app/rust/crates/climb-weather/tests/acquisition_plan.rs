use climb_contracts::{
    Version1,
    acquisition::{AcquisitionRequest, FixedRegion, Product, Provider, SourceVersion, Variable},
    time::{CalendarDate, Hour},
};
use climb_weather::source::{PlanError, plan::hrrr_message_from_index, plan_acquisition};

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
            Some(Hour::new(15).unwrap()),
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
fn plans_are_fixed_whole_region_templates() {
    let snodas = plan_acquisition(&request(Product::Snodas, Variable::SnowDepth)).unwrap();
    assert_eq!(snodas.objects.len(), 1);
    assert_eq!(snodas.objects[0].complete_fixed_region, FixedRegion::Conus);
    assert!(snodas.objects[0].range.is_none());
    assert!(
        snodas.objects[0]
            .path_and_query
            .ends_with("SNODAS_20260102.tar")
    );

    let awdb = plan_acquisition(&request(Product::Awdb, Variable::StationCatalog)).unwrap();
    assert!(awdb.objects[0].path_and_query.contains("%2A%3AWA%3ASNTL"));
    assert!(awdb.objects[0].path_and_query.contains("%2A%3AOR%3ASNTL"));
    assert!(awdb.objects[0].path_and_query.contains("%2A%3AID%3ASNTL"));
}

#[test]
fn hrrr_index_yields_one_complete_full_conus_message_range() {
    let request = request(Product::Hrrr, Variable::Temperature2m);
    let index = b"1:0:d=2026010215:SNOD:surface:1 hour fcst:\n2:100:d=2026010215:TMP:2 m above ground:1 hour fcst:\n3:250:d=2026010215:UGRD:10 m above ground:1 hour fcst:\n";
    let object = hrrr_message_from_index(&request, index, 500).unwrap();
    assert_eq!(object.range.unwrap().start, 100);
    assert_eq!(object.range.unwrap().end_inclusive, 249);
    assert_eq!(object.complete_fixed_region, FixedRegion::Conus);
    assert!(object.path_and_query.ends_with(".grib2"));
}

#[test]
fn malformed_indexes_and_non_allowlisted_requests_are_typed_errors() {
    let request = request(Product::Hrrr, Variable::Temperature2m);
    assert_eq!(
        hrrr_message_from_index(&request, b"bad", 10).unwrap_err(),
        PlanError::InvalidHrrrIndex
    );
    let mut invalid = request;
    invalid.fixed_region = FixedRegion::PnwStations;
    assert_eq!(
        plan_acquisition(&invalid).unwrap_err(),
        PlanError::NotAllowlisted
    );
}
