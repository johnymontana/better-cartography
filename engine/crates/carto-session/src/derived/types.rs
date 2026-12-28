//! Versioned, bounded Extract receipts shared by native, CLI and agent.
pub use carto_core::derived::process::{
    Aggregate, BufferJoin, BufferSettings, Comparison, DistanceUnit, EndCap, FieldFilter,
    LocationOutput, Radius, Reduction, SecondaryLayer, SpatialOperation, SpatialPredicate,
    SpatialProcess,
};
pub use carto_core::raster_sampling::SampleOptions;
use carto_core::{DocumentId, LayerId};
pub use carto_data::derived_vector::extract::process::{
    SpatialReview,
    distance::{DistanceReview, DistanceSample, SpatialProjection},
    location::{LocationReview, NullSummary},
};
pub use carto_data::derived_vector::extract::sampling::SampleReview;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedRequest {
    pub source: LayerId,
    pub key_column: String,
    /// Null selects every row. Otherwise supply unique text or decimal integer keys.
    pub keys: Option<Vec<String>>,
    pub name: String,
    /// Reruns must use the saved recipe of this result, including its selection.
    pub replace: Option<LayerId>,
    /// True runs MakeValid Linework on invalid geometries. Never modifies the source.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repair: bool,
    /// A finite projected operation. Mutually exclusive with repair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<SpatialProcess>,
    /// Attribute authoritative point geometries from a local GeoTIFF layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<SampleOptions>,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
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
    /// Every changed, empty or missing feature in a repair preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<RepairReview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<SpatialReview>,
    /// One validity and reason record for every selected source key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<SampleReview>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedResult {
    pub layer: LayerId,
    pub report: DerivedReport,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedParentSnapshot {
    pub layer: LayerId,
    pub saved: String,
    /// Absent when the source could not be verified.
    pub current: Option<String>,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedStatus {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<DerivedParentSnapshot>,
    pub layer: LayerId,
    /// Immutable band facts and field names stay inspectable without the input file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<carto_core::raster_sampling::SampleRecipe>,
    /// Includes the current layer name and result id for a rerun.
    pub request: DerivedRequest,
    pub stale: bool,
    pub rows: u64,
    pub warnings: Vec<String>,
    pub snapshot: String,
    pub crs: String,
    pub version: u32,
}

pub use carto_data::derived_vector::extract::geometry::{
    GeometryDiagnostic, GeometryFindings, RepairChange, RepairReview,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryCheckRequest {
    pub source: LayerId,
    pub key_column: String,
    /// Null skips coverage. Zero checks shared edges. Positive values also
    /// check narrow gaps, in raw coordinates of the layer's declared CRS.
    pub coverage_tolerance: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryCheckReport {
    pub request: GeometryCheckRequest,
    pub document_id: DocumentId,
    pub revision: u64,
    pub snapshot: String,
    pub crs: String,
    pub findings: GeometryFindings,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct DerivedSchemas {
    projection: SpatialProjection,
    geometry_request: GeometryCheckRequest,
    geometry_report: GeometryCheckReport,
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
