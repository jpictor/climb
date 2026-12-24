use crate::{
    Version1,
    compat::{DerivedLabels, LabelsInput},
    time::DecimalOne,
    weather::{OwnerWeatherSnapshot, PublicWeatherSnapshot},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerSettings {
    pub body_weight_lb: DecimalOne,
    pub resting_hr_bpm: u16,
    pub timezone: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerClimb {
    pub version: Version1,
    pub climb_id: String,
    pub label: String,
    pub filename: String,
    pub status: String,
    pub pack_weight_lb: Option<DecimalOne>,
    pub notes: Option<String>,
    pub settings: OwnerSettings,
    pub labels: LabelsInput,
    pub derived: DerivedLabels,
    pub weather: Option<OwnerWeatherSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicLabelSummary {
    pub terrain: Vec<crate::compat::LabelRange>,
    pub shares: BTreeMap<String, DecimalOne>,
    pub fill_overlap: DecimalOne,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicClimb {
    pub version: Version1,
    pub climb_id: String,
    pub label: String,
    pub status: String,
    pub labels: PublicLabelSummary,
    pub weather: Option<PublicWeatherSnapshot>,
}

impl From<OwnerClimb> for PublicClimb {
    fn from(owner: OwnerClimb) -> Self {
        let weather = owner.weather.map(PublicWeatherSnapshot::from);
        Self {
            version: owner.version,
            climb_id: owner.climb_id,
            label: owner.label,
            status: owner.status,
            labels: PublicLabelSummary {
                terrain: owner.labels.terrain,
                shares: owner.derived.shares,
                fill_overlap: owner.derived.fill_overlap,
            },
            weather,
        }
    }
}
