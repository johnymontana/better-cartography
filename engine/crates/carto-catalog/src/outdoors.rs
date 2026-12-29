//! Public land management, designations and trail presence answer different
//! questions. The offline comparison never grants access or contacts a host.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OutdoorSource {
    Usfs,
    Blm,
    PadUs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutdoorStatus {
    Unchecked,
    Unavailable,
    DisplayOnly,
    Empty,
    QueryVerified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutdoorListing {
    pub source: OutdoorSource,
    pub title: String,
    pub publisher: String,
    pub item_id: String,
    pub item_date: String,
    pub service_host: String,
    pub server: String,
    pub layer_id: u32,
    pub fields: Vec<String>,
    pub evidence: String,
    pub disclaimer: String,
    pub checked_on: Option<String>,
    pub status: OutdoorStatus,
    pub message: String,
    pub dataset_id: Option<String>,
    pub release_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutdoorComparison {
    pub listings: Vec<OutdoorListing>,
    pub access: String,
    pub overlap: String,
}
