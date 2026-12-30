#![forbid(unsafe_code)]
//! Acquisition Lambda: SQS messages (a time window, the daily ingestion or one request) fill the
//! weather cache from the three allowlisted providers. Environment: CACHE_BUCKET, WEATHER_BUILD.

use aws_lambda_events::event::sqs::{SqsBatchResponse, SqsEvent};
use climb_weather::{cache::CacheCoordinator, contracts::acquisition::AcquisitionMessage};
use climb_weather_lambda::{
    acquire::{acquire_all, requests_for_message},
    decode::SourceDecoders,
    fetch::HttpFetcher,
    logging,
    s3_cache::S3CacheStore,
    sqs::{receive_count, response},
    time_util::now_epoch_s,
};
use lambda_runtime::{Error, LambdaEvent, service_fn};
use serde_json::json;
use std::sync::Arc;

struct App {
    coordinator: CacheCoordinator<S3CacheStore>,
    fetcher: HttpFetcher,
}

fn writer_token(request_id: &str) -> String {
    let token = request_id
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .take(64)
        .collect::<String>();
    if token.is_empty() {
        "weather-acquire".to_owned()
    } else {
        token
    }
}

async fn handle_event(
    app: Arc<App>,
    event: LambdaEvent<SqsEvent>,
) -> Result<SqsBatchResponse, Error> {
    let writer = writer_token(&event.context.request_id);
    let mut retry = Vec::new();
    for record in event.payload.records {
        let identifier = record.message_id.clone().unwrap_or_default();
        let receives = receive_count(&record);
        let message = record
            .body
            .as_deref()
            .and_then(|body| serde_json::from_str::<AcquisitionMessage>(body).ok());
        let Some(message) = message else {
            logging::line(json!({"acquire_rejected": "invalid_message"}));
            continue;
        };
        let now = now_epoch_s();
        let Ok(requests) = requests_for_message(&message, now) else {
            logging::line(json!({"acquire_rejected": "invalid_window"}));
            continue;
        };
        let app = Arc::clone(&app);
        let writer = writer.clone();
        let summary = tokio::task::spawn_blocking(move || {
            acquire_all(
                &app.coordinator,
                &app.fetcher,
                &SourceDecoders,
                &requests,
                now,
                &writer,
                receives,
            )
        })
        .await;
        if !summary.is_ok_and(|summary| !summary.retry) {
            retry.push(identifier);
        }
    }
    Ok(response(retry))
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    logging::init();
    let bucket = std::env::var("CACHE_BUCKET")?;
    std::env::var("WEATHER_BUILD")?;
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let handle = tokio::runtime::Handle::current();
    let store = S3CacheStore::new(aws_sdk_s3::Client::new(&config), bucket, handle.clone());
    let app = Arc::new(App {
        coordinator: CacheCoordinator::new(store),
        fetcher: HttpFetcher::new(handle).map_err(|error| error.to_string())?,
    });
    lambda_runtime::run(service_fn(move |event| {
        handle_event(Arc::clone(&app), event)
    }))
    .await
}
