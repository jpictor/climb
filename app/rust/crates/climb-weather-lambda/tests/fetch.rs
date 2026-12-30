use climb_weather::{
    contracts::acquisition::FixedRegion,
    source::{
        ALLOWED_HOSTS, PlannedObject, SourceMethod, SourceRange, plan_acquisition,
        requests_for_window,
    },
};
use climb_weather_lambda::fetch::{
    AWDB_MAX_BYTES, FetchError, HRRR_INDEX_MAX_BYTES, HRRR_MESSAGE_MAX_BYTES, SNODAS_MAX_BYTES,
    max_bytes, source_url,
};

fn object(host: &'static str, path: &str) -> PlannedObject {
    PlannedObject {
        method: SourceMethod::Get,
        host,
        path_and_query: path.to_owned(),
        range: None,
        complete_fixed_region: FixedRegion::Conus,
    }
}

#[test]
fn every_planned_object_is_an_allowlisted_https_url() {
    for request in requests_for_window(1_768_492_800, 1_768_500_000).unwrap() {
        for planned in plan_acquisition(&request).unwrap().objects {
            let url = source_url(&planned).unwrap();
            assert!(url.starts_with("https://"));
            assert!(
                ALLOWED_HOSTS
                    .iter()
                    .any(|host| url.starts_with(&format!("https://{host}/")))
            );
            let cap = max_bytes(request.product, &planned);
            assert!([SNODAS_MAX_BYTES, AWDB_MAX_BYTES, HRRR_INDEX_MAX_BYTES].contains(&cap));
        }
    }
    let mut message = object(
        ALLOWED_HOSTS[2],
        "/hrrr.20260115/conus/hrrr.t15z.wrfsfcf01.grib2",
    );
    message.range = Some(SourceRange {
        start: 10,
        end_inclusive: 20,
    });
    assert!(source_url(&message).is_ok());
    assert_eq!(
        max_bytes(
            climb_weather::contracts::acquisition::Product::Hrrr,
            &message
        ),
        HRRR_MESSAGE_MAX_BYTES
    );
}

#[test]
fn other_hosts_and_position_parameters_are_refused() {
    for (host, path) in [
        ("example.com", "/data"),
        ("api.weather.gov", "/points/47,-121"),
        ("noaa-hrrr-bdp-pds.s3.amazonaws.com.example.com", "/x"),
    ] {
        assert_eq!(source_url(&object(host, path)), Err(FetchError::NotAllowed));
    }
    for path in [
        "/awdbRestApi/services/v1/data?lat=47.1&lon=-121.2",
        "/awdbRestApi/services/v1/data?stationTriplets=x&latitude=47",
        "/awdbRestApi/services/v1/stations?bbox=-122,46,-121,47",
        "/awdbRestApi/services/v1/stations?LONGITUDE=1",
        "/awdbRestApi/services/v1/stations?point=47,-121",
        "relative/path",
        "//evil.example/path",
        "/a/../b",
        "/path with space",
        "/user@host",
    ] {
        assert_eq!(
            source_url(&object(ALLOWED_HOSTS[1], path)),
            Err(FetchError::NotAllowed),
            "{path}"
        );
    }
}
