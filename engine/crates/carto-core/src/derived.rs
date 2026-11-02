//! Durable spatial results. The recipe describes a finite operation, not SQL.
//! Only verified, committed materializations are serialized; preview jobs stay
//! in the existing job registry. Table generations and managed files survive
//! independently of the original layer's current position in the layer tree.
use crate::{LayerId, measurement::MeasurementPolicy, terrain::ManagedTerrainFile};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub type ResultId = Uuid;
pub const MAX_RESULTS: usize = 4096;
pub const MAX_FEATURE_KEYS: usize = 50_000;
pub const RESULT_TABLE_PREFIX: &str = "__carto_derived_result_";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DerivedSelection {
    All,
    /// Sorted unique values of an explicit source column. Never DuckDB rowids.
    Keys {
        values: Vec<String>,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum DerivedOperation {
    SamplePointsV1 {
        record: Box<crate::raster_samples::PointSamplingRecord>,
    },
    PrepareRasterV1 {
        record: Box<crate::raster_preparation::RasterPreparationRecord>,
    },
    ExtractByKeyV1 {
        key_column: String,
        selection: DerivedSelection,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedField {
    pub name: String,
    pub data_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DerivedStorage {
    /// An immutable private generation of the package database.
    Table { table: String },
    /// Files always use the normal package asset store with checked hash and size.
    File { file: ManagedTerrainFile },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedSource {
    pub layer_id: LayerId,
    pub content_sha256: String,
    pub crs: String,
    pub snapshot: DerivedStorage,
    pub parent_result: Option<ResultId>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedRecipe {
    pub version: u32,
    pub sources: Vec<DerivedSource>,
    pub parameters: DerivedOperation,
    pub measurement: MeasurementPolicy,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineageCardinality {
    OneToOne,
    Split,
    Aggregate,
    ManyToMany,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DerivedLineage {
    /// Raster grids and summaries depend on the ordered recipe sources as a whole.
    SourceSet,
    FeatureEdges {
        cardinality: LineageCardinality,
        /// Sorted result-key/source-snapshot/source-key relationships. Stored in
        /// the DB so statewide features do not inflate project.json.
        edges_table: String,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedOutput {
    pub role: String,
    pub layer_id: Option<LayerId>,
    pub storage: DerivedStorage,
    pub content_sha256: String,
    pub records: u64,
    pub schema: Vec<DerivedField>,
    pub lineage: DerivedLineage,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedResult {
    pub id: ResultId,
    pub run_id: Uuid,
    /// Applied request hashes survive a restart and a subsequent refresh.
    pub applied_runs: BTreeMap<Uuid, String>,
    pub name: String,
    pub recipe: DerivedRecipe,
    pub outputs: Vec<DerivedOutput>,
    pub warnings: Vec<String>,
}
pub fn is_result_table(t: &str) -> bool {
    let Some(suffix) = t.strip_prefix(RESULT_TABLE_PREFIX) else {
        return false;
    };
    let Some((id, role)) = suffix.split_once('_') else {
        return false;
    };
    id.len() == 32
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && matches!(role, "input" | "output" | "edges")
}
pub fn result_table(run: Uuid, role: &str) -> String {
    format!("{RESULT_TABLE_PREFIX}{}_{}", run.simple(), role)
}
fn printable(s: &str, cap: usize) -> bool {
    !s.trim().is_empty() && s.len() <= cap && !s.chars().any(char::is_control)
}
fn hash(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
impl DerivedStorage {
    fn validate(&self) -> Result<(), String> {
        match self {
            Self::Table { table } if is_result_table(table) => Ok(()),
            Self::Table { .. } => Err("invalid private result table".into()),
            Self::File { file } => file.validate_package_file().map_err(|e| e.to_string()),
        }
    }
}
impl DerivedOperation {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::PrepareRasterV1 { record } => record.validate(),
            Self::SamplePointsV1 { record } => record.validate(),
            Self::ExtractByKeyV1 {
                key_column,
                selection,
            } => {
                if !printable(key_column, 256) || key_column.eq_ignore_ascii_case("rowid") {
                    return Err("choose a persistent attribute for the source key".into());
                }
                if let DerivedSelection::Keys { values } = selection
                    && (values.is_empty()
                        || values.len() > MAX_FEATURE_KEYS
                        || !values.iter().all(|s| printable(s, 512))
                        || !values.windows(2).all(|p| p[0] < p[1]))
                {
                    return Err("selected source keys must be nonempty, unique, and sorted".into());
                }
                Ok(())
            }
        }
    }
}
impl DerivedResult {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_nil()
            || self.run_id.is_nil()
            || self.applied_runs.len() > 1024
            || !self.applied_runs.contains_key(&self.run_id)
            || self
                .applied_runs
                .iter()
                .any(|(id, digest)| id.is_nil() || !hash(digest))
            || !printable(&self.name, 256)
            || self.recipe.version != 1
            || self.recipe.sources.is_empty()
            || self.recipe.sources.len() > 512
            || self.outputs.is_empty()
            || self.outputs.len() > 64
            || self.warnings.len() > 128
            || !self.warnings.iter().all(|s| printable(s, 2048))
        {
            return Err("invalid derived-result envelope".into());
        }
        self.recipe.measurement.validate()?;
        self.recipe.parameters.validate()?;
        for src in &self.recipe.sources {
            src.snapshot.validate()?;
            if !hash(&src.content_sha256)
                || !printable(&src.crs, 8192)
                || src.parent_result == Some(self.id)
            {
                return Err("invalid derived source snapshot".into());
            }
        }
        match &self.recipe.parameters {
            DerivedOperation::PrepareRasterV1 { record } => {
                let [input] = self.recipe.sources.as_slice() else {
                    return Err("Raster preparation needs its exact source".into());
                };
                let [out] = self.outputs.as_slice() else {
                    return Err("Raster preparation needs one grid output".into());
                };
                if input.content_sha256 != record.input.source_sha256
                    || input.crs != record.input.source_crs.to_auth_string()
                    || !matches!(&input.snapshot, DerivedStorage::File {file} if file.sha256 == input.content_sha256 && file.bytes == record.input.source_bytes)
                    || !matches!(&out.storage,DerivedStorage::File {file} if file.sha256==out.content_sha256 && file.path==format!("assets/rasters/{}.tif",file.sha256))
                    || out.role != "grid"
                    || out.layer_id != Some(LayerId(self.id))
                    || out.schema.len() != record.spec.bands.len()
                    || out.records
                        != u64::from(record.input.grid.size[0])
                            * u64::from(record.input.grid.size[1])
                    || out.lineage != DerivedLineage::SourceSet
                {
                    return Err("Inconsistent raster source, grid or output manifest".into());
                }
            }
            DerivedOperation::ExtractByKeyV1 { .. } | DerivedOperation::SamplePointsV1 { .. } => {
                let is_sampling = if let DerivedOperation::SamplePointsV1 { record } =
                    &self.recipe.parameters
                {
                    let [points, raster] = self.recipe.sources.as_slice() else {
                        return Err(
                            "Point sampling requires ordered point and raster snapshots".into()
                        );
                    };
                    let [out] = self.outputs.as_slice() else {
                        return Err("Point sampling requires one generated point layer".into());
                    };
                    let e = &record.evidence;
                    let total = record
                        .counts
                        .missing
                        .values()
                        .try_fold(record.counts.valid, |n, v| n.checked_add(*v));
                    let n = out.schema.len();
                    let fields = n
                        .checked_sub(3)
                        .and_then(|split| out.schema.get(..split))
                        .ok_or("Missing sampled attributes")?;
                    let expected = record.fields.resolve(fields)?;
                    if total != Some(out.records)
                        || out.layer_id != Some(LayerId(self.id))
                        || points.layer_id == raster.layer_id
                        || points.crs != e.points_crs.to_auth_string()
                        || raster.crs != e.raster_crs.to_auth_string()
                        || raster.content_sha256 != e.source_sha256
                        || !matches!(&raster.snapshot,DerivedStorage::File{file} if file.sha256==e.source_sha256 && file.bytes==e.source_bytes)
                        || !out.schema[n - 3..]
                            .iter()
                            .zip(expected)
                            .zip(["DOUBLE", "BOOLEAN", "VARCHAR"])
                            .all(|((f, name), ty)| f.name == name && f.data_type == ty)
                    {
                        return Err("Sampled-point manifest differs from its original sources, fields or counts".into());
                    }
                    true
                } else {
                    false
                };
                let input = result_table(self.run_id, "input");
                let output = result_table(self.run_id, "output");
                let edges = result_table(self.run_id, "edges");
                if self.recipe.sources.len() != (if is_sampling { 2 } else { 1 })
                    || self.outputs.len() != 1
                    || self.outputs[0].role != "features"
                    || self.outputs[0].layer_id != Some(LayerId(self.id))
                    || !matches!(&self.recipe.sources[0].snapshot,DerivedStorage::Table{table} if table==&input)
                    || !matches!(&self.outputs[0].storage,DerivedStorage::Table{table} if table==&output)
                    || !matches!(&self.outputs[0].lineage,DerivedLineage::FeatureEdges{cardinality:LineageCardinality::OneToOne,edges_table} if edges_table==&edges)
                {
                    return Err("Extraction requires its own source, output and one-to-one lineage generations".into());
                }
            }
        }
        let mut roles = BTreeSet::new();
        for out in &self.outputs {
            out.storage.validate()?;
            if !hash(&out.content_sha256)
                || !printable(&out.role, 128)
                || !roles.insert(&out.role)
                || matches!(&out.lineage,DerivedLineage::FeatureEdges{edges_table,..} if !is_result_table(edges_table))
                || out.schema.is_empty()
                || out.schema.len() > 1024
            {
                return Err("invalid derived output manifest".into());
            }
            let mut names = BTreeSet::new();
            if !out.schema.iter().all(|s| {
                printable(&s.name, 256)
                    && printable(&s.data_type, 8192)
                    && names.insert(s.name.to_lowercase())
            }) {
                return Err("invalid or duplicate derived output fields".into());
            }
        }
        Ok(())
    }
    pub fn storages(&self) -> impl Iterator<Item = &DerivedStorage> {
        self.recipe
            .sources
            .iter()
            .map(|s| &s.snapshot)
            .chain(self.outputs.iter().map(|o| &o.storage))
    }
}
impl DerivedOutput {
    /// A removed output may still be inspected through its retained generation.
    /// A live destination must actually read the materialization it claims.
    pub fn validate_live_layer(&self, layer: &crate::Layer) -> Result<(), String> {
        if let DerivedStorage::Table { table } = &self.storage
            && !matches!(&layer.kind, crate::LayerKind::Vector {
                source: crate::VectorSource::Table { table: live, geometry_column, .. }, ..
            } if live == table && self.schema.iter().any(|f| f.name == *geometry_column &&
                (f.data_type == "GEOMETRY" || f.data_type.starts_with("GEOMETRY("))))
        {
            return Err("The result layer no longer reads its recorded geometry table".into());
        }
        if let DerivedStorage::File { file } = &self.storage
            && !matches!(&layer.kind, crate::LayerKind::Raster {
                source: crate::RasterSource::File { path, managed: Some(live) }, ..
            } if live == file && path.as_path() == std::path::Path::new(&file.path))
        {
            return Err("The result layer no longer reads its recorded managed raster".into());
        }
        Ok(())
    }
}
pub fn validate_index(index: &BTreeMap<ResultId, DerivedResult>) -> Result<(), String> {
    if index.len() > MAX_RESULTS {
        return Err("too many derived results".into());
    }
    let mut receipt_ids = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    for (id, r) in index {
        if !r.applied_runs.keys().all(|run| receipt_ids.insert(*run)) || receipt_ids.len() > 65536 {
            return Err(
                "The result registry exceeds its receipt budget or reuses an operation identity"
                    .into(),
            );
        }
        if !r
            .outputs
            .iter()
            .filter_map(|o| o.layer_id)
            .all(|id| outputs.insert(id))
        {
            return Err("Two results cannot own the same output layer".into());
        }
        if *id != r.id {
            return Err("result identity does not match its registry entry".into());
        }
        r.validate()?;
    }
    // A retained source snapshot remains usable after its originating layer
    // is removed. A dependency on another retained result must not cycle.
    let mut remaining: BTreeMap<_, BTreeSet<_>> = index
        .iter()
        .map(|(id, r)| {
            (
                *id,
                r.recipe
                    .sources
                    .iter()
                    .filter_map(|s| s.parent_result)
                    .filter(|id| index.contains_key(id))
                    .collect(),
            )
        })
        .collect();
    let mut ready: Vec<_> = remaining
        .iter()
        .filter(|(_, refs)| refs.is_empty())
        .map(|(id, _)| *id)
        .collect();
    while let Some(id) = ready.pop() {
        remaining.remove(&id);
        for (other, refs) in &mut remaining {
            if refs.remove(&id) && refs.is_empty() {
                ready.push(*other)
            }
        }
    }
    if remaining.is_empty() {
        Ok(())
    } else {
        Err("derived results contain a dependency cycle".into())
    }
}
