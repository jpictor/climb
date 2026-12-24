use climb_contracts::{
    acquisition::AcquisitionRequest,
    weather::{OwnerWeatherSnapshot, WeatherSuggestion},
};
use serde_json::Value;

type RejectsVersion = fn(Value) -> bool;

#[test]
fn every_versioned_reader_rejects_non_v1() {
    let samples: [(&str, RejectsVersion); 3] = [
        (
            include_str!("../../../fixtures/contracts/acquisition-request-v1.json"),
            |value| serde_json::from_value::<AcquisitionRequest>(value).is_err(),
        ),
        (
            include_str!("../../../fixtures/contracts/weather-snapshot-v1.json"),
            |value| serde_json::from_value::<OwnerWeatherSnapshot>(value).is_err(),
        ),
        (
            r#"{"version":1,"kind":"surface_snow","start_epoch_s":0,"end_epoch_s":60,"confidence":"medium","reasons":["modeled_source"]}"#,
            |value| serde_json::from_value::<WeatherSuggestion>(value).is_err(),
        ),
    ];
    for (sample, rejects) in samples {
        let mut value: Value = serde_json::from_str(sample).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .insert("version".into(), Value::from(2));
        assert!(rejects(value));
    }
}
