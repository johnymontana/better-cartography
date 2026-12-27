use carto_core::{Bbox, DocumentId, LayerId, raster_preparation::*};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterEstimate {
    pub input: RasterSourceFacts,
    pub extent: Bbox,
    pub output_bytes: u64,
    pub temporary_bytes: u64,
    pub working_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterReport {
    pub document_id: DocumentId,
    pub revision: u64,
    pub recipe: RasterPreparation,
    pub output_bytes: u64,
    pub ranges: Vec<[f64; 2]>,
    pub max_error: f64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterStatus {
    pub layer: LayerId,
    pub recipe: RasterPreparation,
    pub stale: bool,
    pub warnings: Vec<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct RasterSchemas {
    request: RasterRequest,
    estimate: RasterEstimate,
    report: RasterReport,
    status: RasterStatus,
}

pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<RasterSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}
