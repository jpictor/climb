use crate::{ContractError, Version1, time::DecimalOne};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApiGatewayV2Request {
    pub version: String,
    #[serde(rename = "rawPath")]
    pub raw_path: String,
    #[serde(rename = "requestContext")]
    pub request_context: RequestContext,
    pub body: Option<String>,
    #[serde(rename = "isBase64Encoded", default)]
    pub is_base64_encoded: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RequestContext {
    pub authorizer: Option<Authorizer>,
    pub http: Option<HttpContext>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HttpContext {
    pub method: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Authorizer {
    pub jwt: Option<JwtContext>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JwtContext {
    #[serde(default)]
    pub claims: BTreeMap<String, Value>,
}

pub fn claim_subject(request: &ApiGatewayV2Request) -> Option<&str> {
    request
        .request_context
        .authorizer
        .as_ref()?
        .jwt
        .as_ref()?
        .claims
        .get("sub")?
        .as_str()
}

pub fn claim_groups(request: &ApiGatewayV2Request) -> Vec<String> {
    let Some(value) = request
        .request_context
        .authorizer
        .as_ref()
        .and_then(|authorizer| authorizer.jwt.as_ref())
        .and_then(|jwt| jwt.claims.get("cognito:groups"))
    else {
        return Vec::new();
    };
    match value {
        Value::Null => Vec::new(),
        Value::String(groups) => {
            let text = groups.trim();
            if text.starts_with('[') && text.ends_with(']') {
                if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) {
                    return items.iter().map(python_group_text).collect();
                }
                return split_groups(&text[1..text.len() - 1]);
            }
            split_groups(text)
        }
        Value::Array(items) => items.iter().map(python_group_text).collect(),
        other => split_groups(&python_group_text(other)),
    }
}

fn split_groups(value: &str) -> Vec<String> {
    value
        .split(|character: char| character == ',' || character.is_whitespace())
        .filter(|group| !group.is_empty())
        .map(str::to_owned)
        .collect()
}

fn python_group_text(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(value) => if *value { "True" } else { "False" }.to_owned(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(|value| format!("'{}'", python_group_text(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(values) => format!(
            "{{{}}}",
            values
                .iter()
                .map(|(key, value)| format!("'{key}': {}", python_group_repr(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn python_group_repr(value: &Value) -> String {
    match value {
        Value::String(value) => format!("'{value}'"),
        other => python_group_text(other),
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub error: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApiGatewayV2Response {
    #[serde(rename = "statusCode")]
    pub status_code: u16,
    pub headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

impl ApiGatewayV2Response {
    pub fn error(status_code: u16, message: impl Into<String>) -> Self {
        let mut headers = BTreeMap::new();
        headers.insert("Cache-Control".to_owned(), "no-store".to_owned());
        headers.insert("Content-Type".to_owned(), "application/json".to_owned());
        let body = serde_json::to_string(&ApiErrorBody {
            error: message.into(),
        })
        .expect("serializing an error body cannot fail");
        Self {
            status_code,
            headers,
            body: Some(body),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamoClimbItem {
    pub pk: String,
    pub sk: String,
    pub climb_id: Option<String>,
    pub status: Option<String>,
    pub filename: Option<String>,
    pub label: Option<String>,
    pub pack_weight: Option<f64>,
    pub uploaded_at: Option<String>,
    pub processed_at: Option<String>,
    pub error: Option<String>,
    pub date: Option<String>,
    pub analyzer_version: Option<String>,
    pub analyzer_build: Option<String>,
    pub summary_json: Option<String>,
    pub labels_json: Option<String>,
    pub reanalysis_json: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamoProfileSettingsItem {
    pub pk: String,
    pub sk: String,
    pub profile_json: Option<String>,
    pub settings_json: Option<String>,
    pub user: Option<String>,
}

fn valid_subject(subject: &str) -> bool {
    !subject.is_empty()
        && subject != "."
        && subject != ".."
        && subject.len() <= 128
        && !subject.contains('/')
        && subject.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'@' | b'-')
        })
}

fn valid_climb_id(climb_id: &str) -> bool {
    climb_id.len() == 16
        && climb_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn raw_key(subject: &str, climb_id: &str) -> Result<String, ContractError> {
    if valid_subject(subject) && valid_climb_id(climb_id) {
        Ok(format!("raw/{subject}/{climb_id}.gpx"))
    } else {
        Err(ContractError::InvalidStorageKey)
    }
}

pub fn result_key(subject: &str, climb_id: &str) -> Result<String, ContractError> {
    if valid_subject(subject) && valid_climb_id(climb_id) {
        Ok(format!("results/{subject}/{climb_id}.json"))
    } else {
        Err(ContractError::InvalidStorageKey)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReprocessEvent {
    pub reprocess: Vec<ReprocessJob>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReprocessEvent {
    reprocess: Vec<ReprocessJob>,
}

impl<'de> Deserialize<'de> for ReprocessEvent {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = RawReprocessEvent::deserialize(deserializer)?;
        if raw.reprocess.len() > 5
            || raw
                .reprocess
                .iter()
                .any(|job| !valid_subject(&job.user) || !valid_climb_id(&job.climb_id))
        {
            return Err(serde::de::Error::custom("invalid reprocess batch"));
        }
        Ok(Self {
            reprocess: raw.reprocess,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReprocessJob {
    pub user: String,
    pub climb_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EventBridgeEvent {
    pub detail: EventBridgeDetail,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EventBridgeDetail {
    pub bucket: EventBridgeBucket,
    pub object: EventBridgeObject,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EventBridgeBucket {
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EventBridgeObject {
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelRange {
    pub start_s: DecimalOne,
    pub end_s: DecimalOne,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelsInput {
    pub version: Version1,
    pub terrain: Vec<LabelRange>,
    pub surface: Vec<LabelRange>,
    pub travel_mode: Vec<LabelRange>,
    pub perceived_effort: Option<String>,
    pub footwear: Option<String>,
    pub notes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedLabels {
    pub version: Version1,
    pub ascent_moving_minutes: DecimalOne,
    pub shares: BTreeMap<String, DecimalOne>,
    pub fill_overlap: DecimalOne,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredLabels {
    pub input: LabelsInput,
    pub derived: DerivedLabels,
}

/// Owner and private weather snapshot keys in the data bucket for one climb and weather build:
/// `weather-context/<sub>/<id>/<build>.owner.json` and `.private.json`.
pub fn weather_context_keys(
    subject: &str,
    climb_id: &str,
    weather_build: &str,
) -> Result<(String, String), ContractError> {
    if valid_subject(subject) && valid_climb_id(climb_id) && valid_weather_build(weather_build) {
        let base = format!("weather-context/{subject}/{climb_id}/{weather_build}");
        Ok((format!("{base}.owner.json"), format!("{base}.private.json")))
    } else {
        Err(ContractError::InvalidStorageKey)
    }
}

/// A weather build names objects, so it is a short token: ASCII letters, digits and `+ - . _`.
pub fn valid_weather_build(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.' | b'_'))
}

/// The snapshot a climb already has when enrichment is queued again. The enrichment function
/// cannot read the table, so the queue message carries what it needs to keep that snapshot
/// readable on failure (state STALE) and to delete it once a newer build replaces it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousWeather {
    pub weather_build: String,
    pub generated_at: crate::time::UtcInstant,
    pub summary: crate::weather_item::WeatherSummary,
}

/// One message on the enrichment queue: `{"version":1,"user":<sub>,"climb_id":<16 hex>}` plus an
/// optional `"previous"`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WeatherEnrichJob {
    pub version: Version1,
    pub user: String,
    pub climb_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<PreviousWeather>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWeatherEnrichJob {
    version: Version1,
    user: String,
    climb_id: String,
    #[serde(default)]
    previous: Option<PreviousWeather>,
}

impl<'de> Deserialize<'de> for WeatherEnrichJob {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = RawWeatherEnrichJob::deserialize(deserializer)?;
        if !valid_subject(&raw.user)
            || !valid_climb_id(&raw.climb_id)
            || raw
                .previous
                .as_ref()
                .is_some_and(|previous| !valid_weather_build(&previous.weather_build))
        {
            return Err(serde::de::Error::custom("invalid weather enrichment job"));
        }
        Ok(Self {
            version: raw.version,
            user: raw.user,
            climb_id: raw.climb_id,
            previous: raw.previous,
        })
    }
}
