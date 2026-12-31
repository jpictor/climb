#![forbid(unsafe_code)]

//! Local-only, storage-agnostic weather source and cache core.

pub mod alignment;
pub mod cache;
pub mod confidence;
pub mod coverage;
pub mod engine;
pub mod lapse;
pub mod precipitation;
pub mod segment;
pub mod snow_ground;
pub mod source;
pub mod spatial;
pub mod suggestion;
pub mod wind_chill;

pub use climb_contracts as contracts;
