//! Versioned, bounded Extract receipts shared by native, CLI and agent.
use carto_core::{DocumentId, LayerId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedRequest {
    pub source: LayerId,
    pub key_column: String,
    /// Null selects every row. Otherwise supply unique text or decimal integer keys.
    pub keys: Option<Vec<String>>,
    pub name: String,
    /// Reruns must use the saved recipe of this result, including its selection.
    pub replace: Option<LayerId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedEstimate {
    pub source_rows: u64,
    pub maximum_rows: u64,
    pub max_output_bytes: u64,
    pub crs: String,
    /// Potential stable keys. Uniqueness and completeness are checked at preview.
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedReport {
    pub request: DerivedRequest,
    pub document_id: DocumentId,
    pub revision: u64,
    /// Digest of the reviewed receipt, used to recognize a completed operation.
    pub operation_id: String,
    /// Input and output content, previous generation and document state.
    pub snapshot: String,
    pub crs: String,
    pub source_rows: u64,
    pub rows: u64,
    pub estimated_bytes: u64,
    pub added: u64,
    pub removed: u64,
    pub changed: u64,
    pub schema_changed: bool,
    pub affected_labels: u64,
    pub affected_overrides: u64,
    pub warnings: Vec<String>,
    /// Nonempty conflicts always block publication, including with approval.
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedResult {
    pub layer: LayerId,
    pub report: DerivedReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedStatus {
    pub layer: LayerId,
    /// Includes the current layer name and result id for a rerun.
    pub request: DerivedRequest,
    pub stale: bool,
    pub rows: u64,
    pub warnings: Vec<String>,
    pub snapshot: String,
    pub crs: String,
    pub version: u32,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct DerivedSchemas {
    request: DerivedRequest,
    estimate: DerivedEstimate,
    report: DerivedReport,
    result: DerivedResult,
    status: DerivedStatus,
}

pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<DerivedSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}
