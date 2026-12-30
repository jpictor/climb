#![forbid(unsafe_code)]
//! The two weather Lambdas. `weather-acquire` has internet access and no user data: it turns
//! time windows into full-region source requests and fills the weather cache. `weather-enrich`
//! has no internet access: it reads one climb's stored analysis profile and the cache, builds
//! the weather snapshot, and records the result on the climb item.

pub mod acquire;
pub mod decode;
pub mod document;
pub mod enrich;
pub mod fetch;
pub mod logging;
pub mod s3_cache;
pub mod sqs;
pub mod time_util;
