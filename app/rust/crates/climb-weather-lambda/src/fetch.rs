//! The only HTTP client in the weather Lambdas. It fetches planned objects from the three
//! allowlisted provider hosts over HTTPS, with redirects disabled, a timeout and a byte cap per
//! object, and logs one `fetch` line per request.

use crate::logging;
use climb_weather::{
    contracts::acquisition::Product,
    source::{ALLOWED_HOSTS, PlannedObject, SourceMethod},
};
use serde_json::json;
use std::time::Duration;
use thiserror::Error;

pub const SNODAS_MAX_BYTES: u64 = 40 * 1024 * 1024;
pub const HRRR_MESSAGE_MAX_BYTES: u64 = 20 * 1024 * 1024;
pub const HRRR_INDEX_MAX_BYTES: u64 = 128 * 1024;
pub const AWDB_MAX_BYTES: u64 = 30 * 1024 * 1024;
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// Query parameter names that would carry a position. No planned object uses them; the check
/// is a second line of defence after the planner's fixed templates.
const POSITION_PARAMETERS: [&str; 10] = [
    "lat",
    "lon",
    "lng",
    "latitude",
    "longitude",
    "bbox",
    "point",
    "points",
    "coordinates",
    "geometry",
];

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum FetchError {
    #[error("source URL is not allowlisted")]
    NotAllowed,
    #[error("source object does not exist (HTTP {0})")]
    NotFound(u16),
    #[error("source answered HTTP {0}")]
    Status(u16),
    #[error("source object exceeds its byte cap")]
    TooLarge,
    #[error("source request failed")]
    Transport,
    #[error("source did not report the object length")]
    MissingLength,
}

impl FetchError {
    /// Worth another attempt later (throttling, server errors, timeouts).
    pub fn retryable(&self) -> bool {
        match self {
            Self::Transport => true,
            Self::Status(status) => *status == 429 || *status >= 500,
            Self::NotAllowed | Self::NotFound(_) | Self::TooLarge | Self::MissingLength => false,
        }
    }
}

/// Byte cap for one object of a product (HRRR index files have their own, smaller cap).
pub fn max_bytes(product: Product, object: &PlannedObject) -> u64 {
    match product {
        Product::Snodas => SNODAS_MAX_BYTES,
        Product::Awdb => AWDB_MAX_BYTES,
        Product::Hrrr if object.path_and_query.ends_with(".idx") => HRRR_INDEX_MAX_BYTES,
        Product::Hrrr => HRRR_MESSAGE_MAX_BYTES,
        Product::GlobalHourly => 0,
    }
}

/// The URL of a planned object, after checking the host against the allowlist and the path and
/// query against position-like parameters.
pub fn source_url(object: &PlannedObject) -> Result<String, FetchError> {
    let path = object.path_and_query.as_str();
    if object.method != SourceMethod::Get
        || !ALLOWED_HOSTS.contains(&object.host)
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.contains("..")
        || path
            .bytes()
            .any(|byte| !byte.is_ascii_graphic() || matches!(byte, b'@' | b'#' | b'\\'))
    {
        return Err(FetchError::NotAllowed);
    }
    if let Some((_, query)) = path.split_once('?') {
        for pair in query.split('&') {
            let name = pair
                .split('=')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if POSITION_PARAMETERS.contains(&name.as_str()) {
                return Err(FetchError::NotAllowed);
            }
        }
    }
    Ok(format!("https://{}{}", object.host, path))
}

/// Source access used by the acquisition core; the HTTP client implements it, tests fake it.
pub trait SourceFetcher: Send + Sync {
    fn get(&self, object: &PlannedObject, max_bytes: u64) -> Result<Vec<u8>, FetchError>;
    fn content_length(&self, object: &PlannedObject) -> Result<u64, FetchError>;
}

/// HTTPS client for the provider hosts. Its methods block, so call them only from blocking
/// threads (`spawn_blocking`).
pub struct HttpFetcher {
    client: reqwest::Client,
    handle: tokio::runtime::Handle,
}

impl HttpFetcher {
    pub fn new(handle: tokio::runtime::Handle) -> Result<Self, FetchError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .timeout(TIMEOUT)
            .user_agent("climb-weather/1")
            .build()
            .map_err(|_| FetchError::Transport)?;
        Ok(Self { client, handle })
    }
}

fn log_fetch(object: &PlannedObject, method: &str, bytes: u64, status: u16) {
    logging::line(json!({
        "fetch": object.host,
        "method": method,
        "path": object.path_and_query,
        "range": object.range.map(|range| [range.start, range.end_inclusive]),
        "bytes": bytes,
        "status": status,
    }));
}

impl SourceFetcher for HttpFetcher {
    fn get(&self, object: &PlannedObject, max_bytes: u64) -> Result<Vec<u8>, FetchError> {
        let url = source_url(object)?;
        let mut request = self.client.get(url);
        if let Some(range) = object.range {
            if range.end_inclusive < range.start || range.end_inclusive - range.start >= max_bytes {
                return Err(FetchError::TooLarge);
            }
            request = request.header(
                reqwest::header::RANGE,
                format!("bytes={}-{}", range.start, range.end_inclusive),
            );
        }
        let expected_status = if object.range.is_some() { 206 } else { 200 };
        let result = self.handle.block_on(async {
            let mut response = request
                .send()
                .await
                .map_err(|_| (FetchError::Transport, 0))?;
            let status = response.status().as_u16();
            if status == 404 || status == 403 {
                return Err((FetchError::NotFound(status), status));
            }
            if status != expected_status {
                return Err((FetchError::Status(status), status));
            }
            if response
                .content_length()
                .is_some_and(|length| length > max_bytes)
            {
                return Err((FetchError::TooLarge, status));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| (FetchError::Transport, status))?
            {
                if bytes.len() as u64 + chunk.len() as u64 > max_bytes {
                    return Err((FetchError::TooLarge, status));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok((bytes, status))
        });
        match result {
            Ok((bytes, status)) => {
                log_fetch(object, "GET", bytes.len() as u64, status);
                Ok(bytes)
            }
            Err((error, status)) => {
                log_fetch(object, "GET", 0, status);
                Err(error)
            }
        }
    }

    fn content_length(&self, object: &PlannedObject) -> Result<u64, FetchError> {
        let url = source_url(object)?;
        let request = self.client.head(url);
        let result = self.handle.block_on(async {
            let response = request
                .send()
                .await
                .map_err(|_| (FetchError::Transport, 0))?;
            let status = response.status().as_u16();
            if status == 404 || status == 403 {
                return Err((FetchError::NotFound(status), status));
            }
            if status != 200 {
                return Err((FetchError::Status(status), status));
            }
            response
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .map(|length| (length, status))
                .ok_or((FetchError::MissingLength, status))
        });
        match result {
            Ok((length, status)) => {
                log_fetch(object, "HEAD", 0, status);
                Ok(length)
            }
            Err((error, status)) => {
                log_fetch(object, "HEAD", 0, status);
                Err(error)
            }
        }
    }
}
