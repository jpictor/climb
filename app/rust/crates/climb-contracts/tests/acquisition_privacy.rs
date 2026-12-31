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

fn messages() -> Vec<Value> {
    vec![
        json!({"version": 1, "kind": "window", "start_epoch_s": 1_767_258_000, "end_epoch_s": 1_767_270_960}),
        json!({"version": 1, "kind": "daily"}),
        json!({"version": 1, "kind": "request", "request": request()}),
    ]
}

#[test]
fn acquisition_messages_round_trip_for_every_kind() {
    use climb_contracts::acquisition::AcquisitionMessage;
    for message in messages() {
        let parsed: AcquisitionMessage = serde_json::from_value(message.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), message);
    }
    assert_eq!(
        serde_json::from_value::<AcquisitionMessage>(messages()[1].clone()).unwrap(),
        AcquisitionMessage::Daily
    );
}

#[test]
fn acquisition_messages_reject_positions_accounts_and_climbs_for_every_kind() {
    use climb_contracts::acquisition::AcquisitionMessage;
    for message in messages() {
        for field in [
            "lat",
            "lon",
            "latitude",
            "longitude",
            "bbox",
            "point",
            "user",
            "climb_id",
            "route",
            "station_id",
        ] {
            let mut candidate = message.clone();
            candidate
                .as_object_mut()
                .unwrap()
                .insert(field.to_owned(), json!(1));
            assert!(
                serde_json::from_value::<AcquisitionMessage>(candidate).is_err(),
                "accepted {field} in {message}"
            );
        }
    }
    let mut nested = messages()[2].clone();
    nested["request"]
        .as_object_mut()
        .unwrap()
        .insert("bbox".to_owned(), json!([0, 0, 1, 1]));
    assert!(serde_json::from_value::<AcquisitionMessage>(nested).is_err());
}

#[test]
fn acquisition_messages_reject_mismatched_or_invalid_windows() {
    use climb_contracts::acquisition::AcquisitionMessage;
    for candidate in [
        json!({"version": 1, "kind": "window", "start_epoch_s": 100}),
        json!({"version": 1, "kind": "window", "start_epoch_s": 100, "end_epoch_s": 100}),
        json!({"version": 1, "kind": "window", "start_epoch_s": 0, "end_epoch_s": 172_801}),
        json!({"version": 1, "kind": "window", "start_epoch_s": i64::MIN, "end_epoch_s": 0}),
        json!({"version": 1, "kind": "daily", "start_epoch_s": 0, "end_epoch_s": 60}),
        json!({"version": 1, "kind": "request"}),
        json!({"version": 1, "kind": "window", "start_epoch_s": 0, "end_epoch_s": 60, "request": request()}),
        json!({"version": 2, "kind": "daily"}),
        json!({"kind": "daily"}),
        json!({"version": 1, "kind": "points"}),
    ] {
        assert!(
            serde_json::from_value::<AcquisitionMessage>(candidate.clone()).is_err(),
            "accepted {candidate}"
        );
    }
    assert!(
        serde_json::from_value::<AcquisitionMessage>(
            json!({"version": 1, "kind": "window", "start_epoch_s": 0, "end_epoch_s": 172_800})
        )
        .is_ok()
    );
}

#[test]
fn enrichment_jobs_accept_only_safe_identifiers_and_known_fields() {
    use climb_contracts::compat::{WeatherEnrichJob, weather_context_keys};
    let job: WeatherEnrichJob = serde_json::from_value(
        json!({"version": 1, "user": "SYNTHETIC_SUB", "climb_id": "0000000000000000"}),
    )
    .unwrap();
    assert!(job.previous.is_none());
    let with_previous = json!({
        "version": 1,
        "user": "SYNTHETIC_SUB",
        "climb_id": "0000000000000000",
        "previous": {
            "weather_build": "weather-v1+0123456789",
            "generated_at": "2026-01-02T03:04:05Z",
            "summary": {"temperature": "available", "precipitation": "partial", "wind": "available", "snow_ground": "unknown", "overall_confidence": "medium"}
        }
    });
    let job: WeatherEnrichJob = serde_json::from_value(with_previous.clone()).unwrap();
    assert_eq!(serde_json::to_value(&job).unwrap(), with_previous);
    for (field, value) in [
        ("user", json!("..")),
        ("user", json!(".")),
        ("user", json!("a/b")),
        ("climb_id", json!("not-an-id")),
        ("lat", json!(47.0)),
        ("bbox", json!([0, 0, 1, 1])),
    ] {
        let mut candidate =
            json!({"version": 1, "user": "SYNTHETIC_SUB", "climb_id": "0000000000000000"});
        candidate
            .as_object_mut()
            .unwrap()
            .insert(field.to_owned(), value);
        assert!(serde_json::from_value::<WeatherEnrichJob>(candidate).is_err());
    }
    let mut bad_build = with_previous;
    bad_build["previous"]["weather_build"] = json!("../escape");
    assert!(serde_json::from_value::<WeatherEnrichJob>(bad_build).is_err());
    assert_eq!(
        weather_context_keys("SYNTHETIC_SUB", "0000000000000000", "weather-v1+0123456789").unwrap(),
        (
            "weather-context/SYNTHETIC_SUB/0000000000000000/weather-v1+0123456789.owner.json"
                .to_owned(),
            "weather-context/SYNTHETIC_SUB/0000000000000000/weather-v1+0123456789.private.json"
                .to_owned()
        )
    );
    assert!(weather_context_keys("..", "0000000000000000", "weather-v1+0123456789").is_err());
    assert!(weather_context_keys("SYNTHETIC_SUB", "0000000000000000", "..").is_err());
}
