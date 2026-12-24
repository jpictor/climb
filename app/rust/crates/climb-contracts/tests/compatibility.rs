use climb_contracts::compat::*;

const USER: &str = include_str!("../../../fixtures/contracts/api-gateway-v2-user.json");
const SYSOP: &str = include_str!("../../../fixtures/contracts/api-gateway-v2-sysop.json");
const ERROR: &str = include_str!("../../../fixtures/contracts/api-error.json");
const DYNAMO: &str = include_str!("../../../fixtures/contracts/dynamo-climb.json");
const PROFILE: &str = include_str!("../../../fixtures/contracts/dynamo-profile-settings.json");
const GROUPS: &str = include_str!("../../../fixtures/contracts/api-gateway-v2-groups.json");

#[test]
fn payload_v2_claims_bodies_and_groups_match_current_shapes() {
    let user: ApiGatewayV2Request = serde_json::from_str(USER).unwrap();
    assert_eq!(claim_subject(&user), Some("SYNTHETIC_SUB"));
    assert!(claim_groups(&user).is_empty());
    assert!(!user.is_base64_encoded);

    let sysop: ApiGatewayV2Request = serde_json::from_str(SYSOP).unwrap();
    assert_eq!(claim_groups(&sysop), vec!["sysop"]);
    assert_eq!(sysop.request_context.http.as_ref().unwrap().method, "POST");
    assert!(sysop.is_base64_encoded);

    let mut variants = sysop.clone();
    let groups: serde_json::Value = serde_json::from_str(GROUPS).unwrap();
    for (fixture, expected) in [
        ("missing", Vec::<String>::new()),
        (
            "malformed",
            vec!["{'unexpected':".to_owned(), "True}".to_owned()],
        ),
        ("number", vec!["42".to_owned()]),
        ("string", vec!["sysop".to_owned()]),
        ("list", vec!["sysop".to_owned()]),
        (
            "mixed_list",
            vec![
                "sysop".to_owned(),
                "42".to_owned(),
                "True".to_owned(),
                "None".to_owned(),
            ],
        ),
    ] {
        variants
            .request_context
            .authorizer
            .as_mut()
            .unwrap()
            .jwt
            .as_mut()
            .unwrap()
            .claims
            .insert("cognito:groups".into(), groups[fixture].clone());
        assert_eq!(claim_groups(&variants), expected);
    }
    variants
        .request_context
        .authorizer
        .as_mut()
        .unwrap()
        .jwt
        .as_mut()
        .unwrap()
        .claims
        .remove("cognito:groups");
    assert!(claim_groups(&variants).is_empty());
}

#[test]
fn error_shape_and_no_store_header_are_exact() {
    let expected: ApiGatewayV2Response = serde_json::from_str(ERROR).unwrap();
    let actual = ApiGatewayV2Response::error(404, "SYNTHETIC_ERROR");
    assert_eq!(actual, expected);
    assert_eq!(
        serde_json::from_str::<ApiErrorBody>(actual.body.as_ref().unwrap())
            .unwrap()
            .error,
        "SYNTHETIC_ERROR"
    );
}

#[test]
fn dynamo_json_fields_remain_strings() {
    let climb: DynamoClimbItem = serde_json::from_str(DYNAMO).unwrap();
    for value in [
        climb.summary_json.as_ref().unwrap(),
        climb.labels_json.as_ref().unwrap(),
        climb.reanalysis_json.as_ref().unwrap(),
    ] {
        assert!(serde_json::from_str::<serde_json::Value>(value).is_ok());
    }
    let profile: DynamoProfileSettingsItem = serde_json::from_str(PROFILE).unwrap();
    assert!(
        serde_json::from_str::<serde_json::Value>(profile.profile_json.as_ref().unwrap()).is_ok()
    );
    assert!(profile.settings_json.is_none());
    let settings: DynamoProfileSettingsItem = serde_json::from_str(include_str!(
        "../../../fixtures/contracts/dynamo-settings.json"
    ))
    .unwrap();
    assert!(settings.profile_json.is_none());
    assert!(
        serde_json::from_str::<serde_json::Value>(settings.settings_json.as_ref().unwrap()).is_ok()
    );
}

#[test]
fn s3_and_processor_shapes_are_safe_and_exact() {
    assert_eq!(
        raw_key("SYNTHETIC_SUB", "0000000000000000").unwrap(),
        "raw/SYNTHETIC_SUB/0000000000000000.gpx"
    );
    assert_eq!(
        result_key("SYNTHETIC_SUB", "0000000000000000").unwrap(),
        "results/SYNTHETIC_SUB/0000000000000000.json"
    );
    assert!(raw_key("../escape", "0000000000000000").is_err());
    assert!(result_key("SYNTHETIC_SUB", "not-an-id").is_err());

    let conventions: serde_json::Value = serde_json::from_str(include_str!(
        "../../../fixtures/contracts/s3-conventions.json"
    ))
    .unwrap();
    assert_eq!(conventions["raw"], "raw/SYNTHETIC_SUB/0000000000000000.gpx");
    let event: ReprocessEvent =
        serde_json::from_value(conventions["reprocess_event"].clone()).unwrap();
    assert_eq!(event.reprocess.len(), 1);
    let eventbridge: EventBridgeEvent =
        serde_json::from_value(conventions["eventbridge_event"].clone()).unwrap();
    assert_eq!(eventbridge.detail.object.key, conventions["raw"]);
}
