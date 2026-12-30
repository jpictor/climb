use crate::{
    ContractError, Version1,
    time::{CalendarDate, Hour, epoch_in_range},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Nohrsc,
    Nrcs,
    Noaa,
    Ncei,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Product {
    Snodas,
    Awdb,
    Hrrr,
    GlobalHourly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceVersion {
    G02158V1,
    AwdbV1,
    HrrrV1,
    GlobalHourlyV1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variable {
    SnowDepth,
    SnowWaterEquivalent,
    Temperature2m,
    WindU10m,
    WindV10m,
    Precipitation1h,
    CategoricalRain,
    CategoricalSnow,
    CategoricalIcePellets,
    CategoricalFreezingRain,
    SurfaceHeight,
    StationCatalog,
    StationObservations,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FixedRegion {
    Conus,
    PnwV1,
    PnwStations,
}

/// A route-independent request. Unknown fields are rejected by construction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionRequest {
    pub version: Version1,
    pub provider: Provider,
    pub product: Product,
    pub source_version: SourceVersion,
    pub date: CalendarDate,
    pub hour: Option<Hour>,
    pub variable: Variable,
    pub fixed_region: FixedRegion,
    pub chunk: Option<u16>,
}

/// The longest time window one acquisition message may ask for.
pub const MAX_WINDOW_SECONDS: i64 = 48 * 3_600;
/// One message on the acquisition queue. It names a time window, the daily ingestion, or one
/// route-independent request; it never carries a position, an account or a climb.
///
/// Wire shape (internally tagged, unknown fields rejected):
/// `{"version":1,"kind":"window","start_epoch_s":S,"end_epoch_s":E}`,
/// `{"version":1,"kind":"daily"}`, `{"version":1,"kind":"request","request":{...}}`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawAcquisitionMessage", into = "RawAcquisitionMessage")]
pub enum AcquisitionMessage {
    Window {
        start_epoch_s: i64,
        end_epoch_s: i64,
    },
    Daily,
    Request(AcquisitionRequest),
}

impl AcquisitionMessage {
    /// A validated window: both ends in the contract range, end after start, at most 48 h.
    pub fn window(start_epoch_s: i64, end_epoch_s: i64) -> Result<Self, ContractError> {
        validate_window(start_epoch_s, end_epoch_s)?;
        Ok(Self::Window {
            start_epoch_s,
            end_epoch_s,
        })
    }
}

pub fn validate_window(start_epoch_s: i64, end_epoch_s: i64) -> Result<(), ContractError> {
    if !epoch_in_range(start_epoch_s)
        || !epoch_in_range(end_epoch_s)
        || end_epoch_s <= start_epoch_s
        || end_epoch_s - start_epoch_s > MAX_WINDOW_SECONDS
    {
        Err(ContractError::InvalidWindow)
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MessageKind {
    Window,
    Daily,
    Request,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAcquisitionMessage {
    version: Version1,
    kind: MessageKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_epoch_s: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end_epoch_s: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<AcquisitionRequest>,
}

impl TryFrom<RawAcquisitionMessage> for AcquisitionMessage {
    type Error = ContractError;
    fn try_from(raw: RawAcquisitionMessage) -> Result<Self, Self::Error> {
        match (raw.kind, raw.start_epoch_s, raw.end_epoch_s, raw.request) {
            (MessageKind::Window, Some(start), Some(end), None) => Self::window(start, end),
            (MessageKind::Daily, None, None, None) => Ok(Self::Daily),
            (MessageKind::Request, None, None, Some(request)) => Ok(Self::Request(request)),
            _ => Err(ContractError::InvalidAcquisitionMessage),
        }
    }
}

impl From<AcquisitionMessage> for RawAcquisitionMessage {
    fn from(message: AcquisitionMessage) -> Self {
        let (kind, start_epoch_s, end_epoch_s, request) = match message {
            AcquisitionMessage::Window {
                start_epoch_s,
                end_epoch_s,
            } => (
                MessageKind::Window,
                Some(start_epoch_s),
                Some(end_epoch_s),
                None,
            ),
            AcquisitionMessage::Daily => (MessageKind::Daily, None, None, None),
            AcquisitionMessage::Request(request) => {
                (MessageKind::Request, None, None, Some(request))
            }
        };
        Self {
            version: Version1,
            kind,
            start_epoch_s,
            end_epoch_s,
            request,
        }
    }
}
