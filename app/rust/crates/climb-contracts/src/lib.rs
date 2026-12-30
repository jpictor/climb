#![forbid(unsafe_code)]

//! Strict, versioned contracts for the additive Rust migration.

pub mod acquisition;
pub mod cache;
pub mod compat;
pub mod error;
pub mod redaction;
pub mod time;
pub mod weather;
pub mod weather_item;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt;

pub use error::ContractError;

/// The only contract version accepted by R0/R1 readers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Version1;

impl Serialize for Version1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(1)
    }
}

impl<'de> Deserialize<'de> for Version1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct VersionVisitor;

        impl<'de> de::Visitor<'de> for VersionVisitor {
            type Value = Version1;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("contract version 1")
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value == 1 {
                    Ok(Version1)
                } else {
                    Err(E::custom(format!("unsupported contract version {value}")))
                }
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value == 1 {
                    Ok(Version1)
                } else {
                    Err(E::custom(format!("unsupported contract version {value}")))
                }
            }
        }

        deserializer.deserialize_u8(VersionVisitor)
    }
}
