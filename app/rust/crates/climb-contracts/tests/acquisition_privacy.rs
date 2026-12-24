use climb_contracts::acquisition::AcquisitionRequest;
use serde_json::{Value, json};

fn request() -> Value {
    json!({
        "version": 1,
        "provider": "noaa",
        "product": "hrrr",
        "source_version": "hrrr-v1",
        "date": "2026-01-02",
        "hour": 3,
        "variable": "temperature2m",
        "fixed_region": "conus",
        "chunk": null
    })
}

#[test]
fn accepts_only_route_independent_fields() {
    let parsed: AcquisitionRequest = serde_json::from_value(request()).unwrap();
    assert_eq!(parsed.hour.unwrap().get(), 3);
}

#[test]
fn rejects_every_route_or_account_selector() {
    for field in [
        "lat",
        "lon",
        "coordinates",
        "bbox",
        "user",
        "climb",
        "route",
        "url",
        "station",
        "station_id",
    ] {
        let mut candidate = request();
        candidate
            .as_object_mut()
            .unwrap()
            .insert(field.to_owned(), json!("SYNTHETIC"));
        assert!(
            serde_json::from_value::<AcquisitionRequest>(candidate).is_err(),
            "accepted forbidden field {field}"
        );
    }
}

#[test]
fn rejects_free_form_provider_product_variable_and_region() {
    for (field, value) in [
        ("provider", "other"),
        ("product", "point-query"),
        ("source_version", "arbitrary"),
        ("variable", "free-form"),
        ("fixed_region", "route-box"),
    ] {
        let mut candidate = request();
        candidate
            .as_object_mut()
            .unwrap()
            .insert(field.to_owned(), json!(value));
        assert!(serde_json::from_value::<AcquisitionRequest>(candidate).is_err());
    }
}
