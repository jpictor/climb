use climb_contracts::{
    compat::{LabelsInput, StoredLabels},
    redaction::{OwnerClimb, PublicClimb},
};

const OWNER_LABELS: &str = include_str!("../../../fixtures/contracts/labels-owner.json");
const PUBLIC_LABELS: &str = include_str!("../../../fixtures/contracts/labels-public.json");

#[test]
fn labels_input_derived_and_weather_are_separate() {
    let stored: StoredLabels = serde_json::from_str(OWNER_LABELS).unwrap();
    assert!(!stored.input.surface.is_empty());
    assert!(!stored.input.travel_mode.is_empty());
    assert!(stored.derived.shares.contains_key("surface_snow"));
    let encoded = serde_json::to_value(&stored).unwrap();
    assert!(encoded.get("weather").is_none());
}

#[test]
fn owner_projection_recursively_removes_private_fields_and_exact_new_ranges() {
    let owner: OwnerClimb =
        serde_json::from_str(include_str!("../../../fixtures/contracts/owner-climb.json")).unwrap();
    let public: PublicClimb = owner.into();
    let value = serde_json::to_value(&public).unwrap();
    let text = serde_json::to_string(&value).unwrap();
    for private in [
        "filename",
        "notes",
        "settings",
        "body_weight_lb",
        "resting_hr_bpm",
        "pack_weight_lb",
        "source_summary",
    ] {
        assert!(!text.contains(private), "public result retained {private}");
    }
    assert!(value["labels"].get("surface").is_none());
    assert!(value["labels"].get("travel_mode").is_none());
    let expected: serde_json::Value = serde_json::from_str(PUBLIC_LABELS).unwrap();
    assert_eq!(value["labels"], expected);
}

#[test]
fn labels_reject_weather_data_in_confirmed_input() {
    let mut value: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(OWNER_LABELS).unwrap()["input"].clone();
    value
        .as_object_mut()
        .unwrap()
        .insert("weather".into(), serde_json::json!({}));
    assert!(serde_json::from_value::<LabelsInput>(value).is_err());
}
