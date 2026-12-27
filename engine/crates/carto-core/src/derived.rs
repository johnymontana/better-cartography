//! Finite spatial recipes and the stable identity of each output generation.
//! The table holds the materialized rows, including the source keys. Identity
//! never depends on a table's physical order or DuckDB's hidden row number.
pub mod process;
use crate::{Layer, LayerId, LayerKind, VectorSource, feature_override::validate_key};
use process::SpatialProcess;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MAX_SELECTED_KEYS: usize = 4096;
pub const MAX_DERIVED_ROWS: u64 = 100_000;
pub const MAX_DERIVED_COLUMNS: usize = 128;
pub const MAX_DERIVED_BYTES: u64 = 64 << 20;
pub const GENERATION_PREFIX: &str = "__carto_derived_spatial_";

/// A named output column with the precise database type, including any CRS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedColumn {
    pub name: String,
    pub data_type: String,
}

/// A recipe has a closed set of parameters. Extract v1 copies source geometry
/// and fields unchanged, without measuring, simplifying or reprojecting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum DerivedRecipe {
    /// An immutable sequence of local revisions. The first generation is a
    /// persistent three-way comparison base. Source attribution is retained.
    EditableV1 {
        source: LayerId,
        source_key: String,
        base_table: String,
        base_digest: String,
        family: String,
        /// Per-source-key digest of the last incoming value explicitly reviewed.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        decisions: std::collections::BTreeMap<String, String>,
    },
    ExtractV1 {
        source: LayerId,
        key_column: String,
        /// None means the whole snapshot. A selection is canonical key order.
        keys: Option<Vec<String>>,
    },
    /// DuckDB spatial 1.5.6 / GEOS Linework. Keep every resulting part
    /// together in its original keyed row, including collapsed linework.
    MakeValidV1 {
        source: LayerId,
        key_column: String,
        keys: Option<Vec<String>>,
    },
    RasterSampleV1 {
        source: LayerId,
        key_column: String,
        keys: Option<Vec<String>>,
        sample: Box<crate::raster_sampling::SampleRecipe>,
    },
    ProcessV1 {
        source: LayerId,
        key_column: String,
        keys: Option<Vec<String>>,
        process: Box<SpatialProcess>,
        other_snapshot: Option<String>,
        other_catalog_snapshot: Option<serde_json::Value>,
    },
}

impl DerivedRecipe {
    pub fn sample(&self) -> Option<&crate::raster_sampling::SampleRecipe> {
        match self {
            Self::RasterSampleV1 { sample, .. } => Some(sample),
            _ => None,
        }
    }
    pub fn process(&self) -> Option<&SpatialProcess> {
        match self {
            Self::ProcessV1 { process, .. } => Some(process),
            _ => None,
        }
    }
    pub fn output_key(&self) -> &str {
        if self.process().is_some() {
            process::RESULT_KEY
        } else {
            self.input().1
        }
    }
    pub fn input(&self) -> (LayerId, &str, Option<&[String]>) {
        match self {
            Self::EditableV1 { source, .. } => (*source, crate::editable::FEATURE, None),
            Self::RasterSampleV1 {
                source,
                key_column,
                keys,
                ..
            }
            | Self::ProcessV1 {
                source,
                key_column,
                keys,
                ..
            }
            | Self::ExtractV1 {
                source,
                key_column,
                keys,
            }
            | Self::MakeValidV1 {
                source,
                key_column,
                keys,
            } => (*source, key_column, keys.as_deref()),
        }
    }
}

/// Key contract for matching edits. Only one-to-one is produced by Extract.
/// A split must identify the particular part, and an aggregate its membership.
/// Moving between any two such groups requires review, never an ordinal match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DerivedLineage {
    /// Immutable UUID, immediate parent UUIDs and transitive original keys.
    Editable,
    OneToOne {
        key_column: String,
    },
    Split {
        key_column: String,
        part_column: String,
    },
    Aggregate {
        key_column: String,
        members_column: String,
    },
}

impl DerivedLineage {
    pub fn permits_key_transfer(&self, next: &Self) -> bool {
        matches!(self, Self::OneToOne { .. }) && self == next
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedDescriptor {
    pub version: u32,
    pub result_id: LayerId,
    pub recipe: DerivedRecipe,
    pub lineage: DerivedLineage,
    /// Digest of the complete keyed input, schema, CRS and provenance.
    pub source_snapshot: String,
    /// A catalog source's immutable attribution at materialization time.
    pub catalog_snapshot: Option<serde_json::Value>,
    pub crs: String,
    /// No measurement is performed by Extract. Preserve the document's
    /// declared policy for inspection instead of inventing a ground unit.
    pub measurement_policy: Option<crate::measurement::MeasurementPolicy>,
    pub schema: Vec<DerivedColumn>,
    pub rows: u64,
    pub content_snapshot: String,
    pub operation_id: String,
    pub warnings: Vec<String>,
}

impl DerivedDescriptor {
    pub fn validate_for(&self, layer: &Layer) -> Result<(), String> {
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    crs,
                    derived: None,
                },
            ..
        } = &layer.kind
        else {
            return Err("a derived result needs its own materialized vector table".into());
        };
        let valid_digest = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        if self.version != 1
            || self.result_id != layer.id
            || layer.source.is_some()
            || !table.strip_prefix(GENERATION_PREFIX).is_some_and(|suffix| {
                suffix.len() == 32 && suffix.bytes().all(|c| c.is_ascii_hexdigit())
            })
            || !valid_digest(&self.operation_id)
            || !valid_digest(&self.source_snapshot)
            || !valid_digest(&self.content_snapshot)
            || self.crs.is_empty()
            || self.crs != crs.to_auth_string()
            || self.rows > MAX_DERIVED_ROWS
            || self.schema.len() > MAX_DERIVED_COLUMNS
            || self.warnings.len() > 128
            || self.warnings.iter().any(|s| s.len() > 4096)
        {
            return Err("invalid materialized result identity, version, size or CRS".into());
        }
        if let Some(policy) = &self.measurement_policy {
            policy.validate()?;
        }
        let (source, key_column, keys) = self.recipe.input();
        validate_key(key_column, false)?;
        let mut columns = std::collections::BTreeSet::new();
        for c in &self.schema {
            if c.name.is_empty()
                || c.name.len() > 256
                || c.data_type.is_empty()
                || c.data_type.len() > 65536
                || c.name.eq_ignore_ascii_case("rowid")
                || !columns.insert(c.name.to_ascii_lowercase())
            {
                return Err("invalid or duplicate result column".into());
            }
        }
        if let Some(sample) = self.recipe.sample() {
            sample.validate(source, layer.id, crs, &self.schema)?;
            if self.rows > crate::raster_sampling::MAX_SAMPLE_ROWS as u64 {
                return Err("Too many sampled points".into());
            }
        }
        let expected = if let DerivedRecipe::ProcessV1 {
            process,
            other_snapshot,
            other_catalog_snapshot,
            ..
        } = &self.recipe
        {
            process.validate(source)?;
            let other = process.operation.other();
            if process.crs() != *crs
                || other.is_some() != other_snapshot.is_some()
                || other_snapshot.as_ref().is_some_and(|s| !valid_digest(s))
                || (other.is_none() && other_catalog_snapshot.is_some())
                || other.is_some_and(|o| o.layer == layer.id)
                || geometry_column != process::RESULT_GEOMETRY
                || ![process::LEFT_KEYS, process::RIGHT_KEYS]
                    .iter()
                    .all(|c| columns.contains(*c))
            {
                return Err("invalid spatial processing provenance".into());
            }
            process.operation.lineage()
        } else {
            DerivedLineage::OneToOne {
                key_column: key_column.into(),
            }
        };
        let key_column = self.recipe.output_key();
        let valid_lineage = match (&self.recipe, &self.lineage) {
            (
                DerivedRecipe::EditableV1 {
                    source_key,
                    base_table,
                    base_digest,
                    family,
                    decisions,
                    ..
                },
                DerivedLineage::Editable,
            ) => {
                validate_key(source_key, false)?;
                decisions.len() <= MAX_SELECTED_KEYS
                    && decisions.iter().all(|(key, digest)| {
                        validate_key(key, false).is_ok() && valid_digest(digest)
                    })
                    && matches!(family.as_str(), "point" | "line" | "polygon")
                    && valid_digest(base_digest)
                    && base_table
                        .strip_prefix(GENERATION_PREFIX)
                        .is_some_and(|name| {
                            name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                    && [
                        source_key.as_str(),
                        crate::editable::PARENTS,
                        crate::editable::SOURCES,
                    ]
                    .iter()
                    .all(|k| self.schema.iter().any(|c| c.name == *k))
            }
            (DerivedRecipe::EditableV1 { .. }, _) => false,
            _ => self.lineage == expected,
        };
        if source == layer.id
            || !valid_lineage
            || geometry_column == key_column
            || !self.schema.iter().any(|c| c.name == key_column)
            || !self.schema.iter().any(|c| c.name == *geometry_column)
            || (!layer.feature_overrides.is_empty()
                && layer.feature_overrides.key_column.as_deref() != Some(key_column))
        {
            return Err("invalid derived source or feature identity contract".into());
        }
        if let Some(keys) = keys {
            if keys.is_empty()
                || keys.len() > MAX_SELECTED_KEYS
                || (self.recipe.process().is_none() && self.rows > keys.len() as u64)
                || keys.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err("invalid derived feature selection".into());
            }
            for key in keys {
                validate_key(key, false)?;
            }
        }
        Ok(())
    }
}

/// Project-wide checks cover nested layers, including hidden sources. A
/// removed source is allowed, but resolving an id in two ways is never safe.
pub(crate) fn validate_identities(layers: &[Layer]) -> Result<(), String> {
    use std::collections::BTreeSet;
    let mut pending: Vec<_> = layers.iter().collect();
    let mut ids = BTreeSet::new();
    let mut operations = BTreeSet::new();
    let mut generations = BTreeSet::new();
    let mut sources = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    let mut repaired = BTreeSet::new();
    let mut ordinary_sources = BTreeSet::new();
    while let Some(layer) = pending.pop() {
        if !ids.insert(layer.id) {
            return Err("ambiguous layer id in a project with spatial results".into());
        }
        if let Some(children) = layer.children() {
            pending.extend(children);
        }
        if let Some(descriptor) = &layer.derived_result {
            sources.insert(descriptor.recipe.input().0);
            if let Some(other) = descriptor
                .recipe
                .process()
                .and_then(|p| p.operation.other())
            {
                sources.insert(other.layer);
            }
            if descriptor.recipe.process().is_none() {
                ordinary_sources.insert(descriptor.recipe.input().0);
            }
            if matches!(descriptor.recipe, DerivedRecipe::MakeValidV1 { .. }) {
                repaired.insert(layer.id);
            } else {
                outputs.insert(layer.id);
            }
            if !operations.insert(&descriptor.operation_id) {
                return Err("a materialization operation belongs to more than one layer".into());
            }
            if let LayerKind::Vector {
                source: VectorSource::Table { table, .. },
                ..
            } = &layer.kind
                && !generations.insert(table.to_ascii_lowercase())
            {
                return Err("a generation table belongs to more than one result".into());
            }
        }
    }
    if !sources.is_disjoint(&outputs) || !ordinary_sources.is_disjoint(&repaired) {
        return Err("an extract cannot depend on another derived result".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_and_aggregates_need_review_even_with_matching_key_columns() {
        let direct = DerivedLineage::OneToOne {
            key_column: "id".into(),
        };
        let split = DerivedLineage::Split {
            key_column: "id".into(),
            part_column: "part".into(),
        };
        let merged = DerivedLineage::Aggregate {
            key_column: "id".into(),
            members_column: "members".into(),
        };
        assert!(direct.permits_key_transfer(&direct));
        for ambiguous in [&split, &merged] {
            assert!(!direct.permits_key_transfer(ambiguous));
            assert!(!ambiguous.permits_key_transfer(&direct));
            assert!(!ambiguous.permits_key_transfer(ambiguous));
        }
    }

    #[test]
    fn nested_results_require_the_new_reader_and_unique_identities() {
        use crate::{Crs, Project, VectorStyle};
        let mut project = Project::new("Materialization");
        let base = project.schema_version;
        let mut layer = Layer::vector(
            "Review",
            VectorSource::Table {
                table: format!("{GENERATION_PREFIX}{}", "b".repeat(32)),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            VectorStyle::default_point(),
        );
        let source = LayerId::new();
        layer.derived_result = Some(Box::new(DerivedDescriptor {
            version: 1,
            result_id: layer.id,
            recipe: DerivedRecipe::ExtractV1 {
                source,
                key_column: "code".into(),
                keys: None,
            },
            lineage: DerivedLineage::OneToOne {
                key_column: "code".into(),
            },
            source_snapshot: "a".repeat(64),
            catalog_snapshot: None,
            crs: "EPSG:4326".into(),
            measurement_policy: None,
            schema: vec![
                DerivedColumn {
                    name: "code".into(),
                    data_type: "VARCHAR".into(),
                },
                DerivedColumn {
                    name: "geom".into(),
                    data_type: "GEOMETRY".into(),
                },
            ],
            rows: 1,
            content_snapshot: "c".repeat(64),
            operation_id: "d".repeat(64),
            warnings: vec![],
        }));
        let id = layer.id;
        project
            .attach(None, 0, Layer::group("Results", vec![layer.clone()]))
            .unwrap();
        assert_eq!(
            project.schema_version,
            crate::project::DERIVED_SCHEMA_VERSION
        );
        let json = project.to_json().unwrap();
        assert_eq!(Project::from_json(&json).unwrap(), project);
        let schema = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
        let mut doc: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(schema.is_valid(&doc));
        doc["schema_version"] = base.into();
        assert!(!schema.is_valid(&doc));
        assert!(serde_json::from_value::<Project>(doc).is_err());
        let mut duplicate = project.clone();
        duplicate.attach(None, 1, layer.clone()).unwrap();
        assert!(duplicate.validate_terrain_storage().is_err());
        let mut fork = layer.clone();
        fork.id = LayerId::new();
        fork.derived_result.as_mut().unwrap().result_id = fork.id;
        let mut reused = project.clone();
        reused.attach(None, 1, fork).unwrap();
        assert!(reused.validate_terrain_storage().is_err());
        assert_eq!(project.detach(id), Some(layer));
        assert_eq!(project.schema_version, base);
    }
}
