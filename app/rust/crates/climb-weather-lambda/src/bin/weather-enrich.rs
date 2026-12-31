#![forbid(unsafe_code)]
//! Enrichment Lambda: for one climb, reads its stored analysis profile and the weather cache,
//! writes the owner and private snapshots under `weather-context/`, and sets the climb item's
//! `weather_json` (the only attribute it may write). It has no internet access.
//! Environment: DATA_BUCKET, TABLE_NAME, CACHE_BUCKET, WEATHER_BUILD.

use aws_lambda_events::event::sqs::{SqsBatchResponse, SqsEvent, SqsMessage};
use aws_sdk_dynamodb::types::{AttributeValue, ReturnValue};
use aws_sdk_s3::primitives::ByteStream;
use climb_weather::contracts::{
    compat::{PreviousWeather, WeatherEnrichJob, result_key, weather_context_keys},
    time::UtcInstant,
    weather_item::{WeatherItem, WeatherItemError, WeatherItemState},
};
use climb_weather_lambda::{
    decode::SourceDecoders,
    document::{failure_state, snapshot_item, status_item},
    enrich::{EnrichInput, EnrichOutcome, PROCEED_WITH_MISSING_FROM_RECEIVE, enrich},
    logging,
    s3_cache::S3CacheStore,
    sqs::{Disposition, receive_count, response},
    time_util::{instant, now_epoch_s},
};
use lambda_runtime::{Error, LambdaEvent, service_fn};
use serde_json::json;
use std::sync::Arc;

struct App {
    s3: aws_sdk_s3::Client,
    dynamo: aws_sdk_dynamodb::Client,
    data_bucket: String,
    table: String,
    cache: S3CacheStore,
    weather_build: String,
}

enum Update {
    Written,
    ItemMissing,
    Failed,
}

impl App {
    async fn read_result(&self, key: &str) -> Result<Option<Vec<u8>>, ()> {
        let output = self
            .s3
            .get_object()
            .bucket(&self.data_bucket)
            .key(key)
            .send()
            .await;
        let output = match output {
            Ok(output) => output,
            Err(error)
                if error
                    .raw_response()
                    .is_some_and(|response| response.status().as_u16() == 404) =>
            {
                return Ok(None);
            }
            Err(_) => return Err(()),
        };
        let bytes = output.body.collect().await.map_err(|_| ())?;
        Ok(Some(bytes.into_bytes().to_vec()))
    }

    async fn put_json(&self, key: &str, bytes: Vec<u8>) -> bool {
        self.s3
            .put_object()
            .bucket(&self.data_bucket)
            .key(key)
            .content_type("application/json")
            .body(ByteStream::from(bytes))
            .send()
            .await
            .is_ok()
    }

    async fn delete(&self, key: &str) {
        let _ = self
            .s3
            .delete_object()
            .bucket(&self.data_bucket)
            .key(key)
            .send()
            .await;
    }

    async fn update(&self, job: &WeatherEnrichJob, item: &WeatherItem) -> Update {
        let Ok(document) = serde_json::to_string(item) else {
            return Update::Failed;
        };
        let result = self
            .dynamo
            .update_item()
            .table_name(&self.table)
            .key("pk", AttributeValue::S(format!("USER#{}", job.user)))
            .key("sk", AttributeValue::S(format!("CLIMB#{}", job.climb_id)))
            .update_expression("SET weather_json = :weather")
            .condition_expression("attribute_exists(pk)")
            .expression_attribute_values(":weather", AttributeValue::S(document))
            .return_values(ReturnValue::None)
            .send()
            .await;
        match result {
            Ok(_) => Update::Written,
            Err(error)
                if error
                    .as_service_error()
                    .is_some_and(|error| error.is_conditional_check_failed_exception()) =>
            {
                Update::ItemMissing
            }
            Err(_) => Update::Failed,
        }
    }
}

fn log_state(state: WeatherItemState, extra: serde_json::Value) {
    logging::line(json!({"enrich": {"state": state, "detail": extra}}));
}

fn previous_of(job: &WeatherEnrichJob) -> Option<(&str, &str, &PreviousWeather)> {
    job.previous
        .as_ref()
        .map(|previous| (job.user.as_str(), job.climb_id.as_str(), previous))
}

async fn write_status(
    app: &App,
    job: &WeatherEnrichJob,
    state: WeatherItemState,
    now: UtcInstant,
    error: Option<WeatherItemError>,
) -> Disposition {
    let item = status_item(state, now, error, previous_of(job));
    match app.update(job, &item).await {
        Update::Written | Update::ItemMissing => Disposition::Done,
        Update::Failed => Disposition::Retry,
    }
}

async fn process(app: &App, record: SqsMessage) -> Disposition {
    let receives = receive_count(&record);
    let Some(job) = record
        .body
        .as_deref()
        .and_then(|body| serde_json::from_str::<WeatherEnrichJob>(body).ok())
    else {
        logging::line(json!({"enrich_rejected": "invalid_message"}));
        return Disposition::Done;
    };
    let Ok(key) = result_key(&job.user, &job.climb_id) else {
        return Disposition::Done;
    };
    let Ok(result) = app.read_result(&key).await else {
        logging::line(
            json!({"level": "warn", "message": "weather retry", "code": "RESULT_UNAVAILABLE"}),
        );
        return Disposition::Retry;
    };
    let now_s = now_epoch_s();
    let Some(now) = instant(now_s) else {
        return Disposition::Retry;
    };
    let store = app.cache.clone();
    let build = app.weather_build.clone();
    let input_now = now.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        enrich(
            store,
            &SourceDecoders,
            &EnrichInput {
                result_json: result.as_deref(),
                weather_build: &build,
                now: input_now,
                proceed_with_missing: receives >= PROCEED_WITH_MISSING_FROM_RECEIVE,
            },
        )
    })
    .await;
    let Ok(outcome) = outcome else {
        return Disposition::Retry;
    };
    match outcome {
        Err(error) if error.retryable() => {
            logging::line(
                json!({"level": "warn", "message": "weather retry", "code": error.code()}),
            );
            Disposition::Retry
        }
        Err(error) => {
            let state = failure_state(job.previous.as_ref());
            logging::line(json!({
                "level": "error",
                "message": "weather failed",
                "code": error.code(),
                "state": state,
            }));
            let failure = WeatherItemError {
                code: error.code().to_owned(),
                at: now.clone(),
                retryable: false,
            };
            write_status(app, &job, state, now, Some(failure)).await
        }
        Ok(EnrichOutcome::NotApplicable) => {
            log_state(WeatherItemState::NotApplicable, json!({}));
            write_status(app, &job, WeatherItemState::NotApplicable, now, None).await
        }
        Ok(EnrichOutcome::OutsideCoverage) => {
            log_state(WeatherItemState::OutsideCoverage, json!({}));
            write_status(app, &job, WeatherItemState::OutsideCoverage, now, None).await
        }
        Ok(EnrichOutcome::WaitingCache { missing }) => {
            log_state(
                WeatherItemState::WaitingCache,
                json!({"missing": missing, "receive": receives}),
            );
            match write_status(app, &job, WeatherItemState::WaitingCache, now, None).await {
                Disposition::Done => Disposition::Retry,
                Disposition::Retry => Disposition::Retry,
            }
        }
        Ok(EnrichOutcome::Snapshot {
            snapshot,
            state,
            summary,
            missing,
        }) => {
            let Ok(keys) = weather_context_keys(&job.user, &job.climb_id, &app.weather_build)
            else {
                return Disposition::Done;
            };
            let (Ok(owner), Ok(private)) = (
                serde_json::to_vec(&snapshot.owner_projection()),
                serde_json::to_vec(&*snapshot),
            ) else {
                return Disposition::Retry;
            };
            if !app.put_json(&keys.0, owner).await || !app.put_json(&keys.1, private).await {
                return Disposition::Retry;
            }
            let item = snapshot_item(
                state,
                &app.weather_build,
                snapshot.owner.generated_at.clone(),
                keys.clone(),
                summary,
                now,
            );
            match app.update(&job, &item).await {
                Update::Written => {}
                Update::ItemMissing => {
                    app.delete(&keys.0).await;
                    app.delete(&keys.1).await;
                    return Disposition::Done;
                }
                Update::Failed => return Disposition::Retry,
            }
            if let Some(previous) = &job.previous
                && previous.weather_build != app.weather_build
                && let Ok(old) =
                    weather_context_keys(&job.user, &job.climb_id, &previous.weather_build)
            {
                app.delete(&old.0).await;
                app.delete(&old.1).await;
            }
            log_state(
                state,
                json!({"intervals": snapshot.precipitation_sources.len(), "missing": missing}),
            );
            Disposition::Done
        }
    }
}

async fn handle_event(
    app: Arc<App>,
    event: LambdaEvent<SqsEvent>,
) -> Result<SqsBatchResponse, Error> {
    let mut retry = Vec::new();
    for record in event.payload.records {
        let identifier = record.message_id.clone().unwrap_or_default();
        if process(&app, record).await == Disposition::Retry {
            retry.push(identifier);
        }
    }
    Ok(response(retry))
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    logging::init();
    let data_bucket = std::env::var("DATA_BUCKET")?;
    let table = std::env::var("TABLE_NAME")?;
    let cache_bucket = std::env::var("CACHE_BUCKET")?;
    let weather_build = std::env::var("WEATHER_BUILD")?;
    if !climb_weather::contracts::compat::valid_weather_build(&weather_build) {
        return Err("WEATHER_BUILD is not a valid build token".into());
    }
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let s3 = aws_sdk_s3::Client::new(&config);
    let app = Arc::new(App {
        cache: S3CacheStore::new(s3.clone(), cache_bucket, tokio::runtime::Handle::current()),
        s3,
        dynamo: aws_sdk_dynamodb::Client::new(&config),
        data_bucket,
        table,
        weather_build,
    });
    lambda_runtime::run(service_fn(move |event| {
        handle_event(Arc::clone(&app), event)
    }))
    .await
}
