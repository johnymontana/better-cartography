//! Provenance of an admitted local original. Optional map layers and
//! attribute-only document tables retain one common source snapshot.
use crate::{Crs, LayerId, terrain::ManagedTerrainFile};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntakeMember {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalIntake {
    pub id: Uuid,
    pub generation: Uuid,
    pub reviewed_revision: u64,
    pub version: u32,
    pub gdal_version: String,
    pub name: String,
    pub container: IntakeMember,
    pub members: Vec<IntakeMember>,
    pub snapshot_sha256: String,
    pub selection_sha256: String,
    pub outputs: Vec<LocalIntakeOutput>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalIntakeOutput {
    pub member: String,
    pub name: String,
    pub driver: String,
    pub storage: LocalIntakeStorage,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LocalIntakeStorage {
    Table {
        source_table: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        read_policy: Option<TableReadPolicy>,
        /// Physical schema and data immediately after the reviewed read, to detect manual edits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        read_baseline: Option<String>,
        table: String,
        rows: u64,
        fields: Vec<IntakeField>,
        mapping: IntakeGeometryPolicy,
        spatial: Option<IntakeSpatialColumn>,
    },
    Raster {
        layer_id: LayerId,
        file: ManagedTerrainFile,
        source_bands: Vec<usize>,
        numeric_band_display: bool,
        size: [usize; 2],
        transform: [f64; 6],
        crs: IntakeResolvedCrs,
    },
}
/// Explicit worksheet or delimited interpretation, retained with the frozen source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TableReadPolicy {
    Worksheet {
        range: Option<String>,
        header_row: Option<u32>,
    },
    Delimited {
        delimiter: Delimiter,
        encoding: TableEncoding,
        header_row: Option<u32>,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Delimiter {
    Comma,
    Tab,
    Semicolon,
    Pipe,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TableEncoding {
    Utf8,
    Latin1,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntakeField {
    pub name: String,
    pub source_type: String,
    pub saved_type: String,
    pub converted_to_text: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum IntakeGeometryPolicy {
    Declared,
    AttributeTable,
    Xy { x: String, y: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntakeSpatialColumn {
    pub layer_id: LayerId,
    pub column: String,
    pub crs: IntakeResolvedCrs,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntakeResolvedCrs {
    pub value: Crs,
    pub assigned: bool,
}

pub fn table_name(intake: Uuid, index: usize) -> String {
    format!("__carto_intake_{}_{}", intake.simple(), index)
}

pub fn is_intake_table(name: &str) -> bool {
    name.strip_prefix("__carto_intake_")
        .and_then(|n| n.split_once('_'))
        .is_some_and(|(id, index)| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                && index
                    .parse::<usize>()
                    .is_ok_and(|n| n < 512 && n.to_string() == index)
        })
}

fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn member(m: &IntakeMember) -> bool {
    text(&m.path, 1024)
        && !m.path.contains(['\\', ':'])
        && !m
            .path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == ".." || p.len() > 255)
        && !Path::new(&m.path).is_absolute()
        && sha(&m.sha256)
        && m.bytes <= 2_u64 << 30
}
/// The versioned fingerprint covers the container and each admitted sidecar in
/// canonical member order, including original file names and lengths.
pub fn snapshot_sha256(
    container: &IntakeMember,
    members: &[IntakeMember],
) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(&(1, container, members)).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn crs_ok(crs: &IntakeResolvedCrs) -> bool {
    match &crs.value {
        Crs::Epsg { code } => *code > 0,
        Crs::Proj { definition } => text(definition, 64 * 1024),
    }
}
impl LocalIntakeStorage {
    pub fn has_table_policy(&self) -> bool {
        matches!(
            self,
            Self::Table {
                read_policy: Some(_),
                ..
            }
        )
    }
    pub fn layer_id(&self) -> Option<LayerId> {
        match self {
            Self::Table { spatial, .. } => spatial.as_ref().map(|s| s.layer_id),
            Self::Raster { layer_id, .. } => Some(*layer_id),
        }
    }
}
impl LocalIntake {
    pub fn validate(&self) -> Result<(), String> {
        let fail = || "Invalid local intake declaration".to_string();
        if self.id.is_nil()
            || self.generation.is_nil()
            || self.version != 1
            || !text(&self.name, 256)
            || !text(&self.gdal_version, 64)
            || !member(&self.container)
            || self.members.is_empty()
            || self.members.len() > 512
            || self.outputs.is_empty()
            || self.outputs.len() > 512
            || !sha(&self.snapshot_sha256)
            || !sha(&self.selection_sha256)
        {
            return Err(fail());
        }
        let names: BTreeSet<_> = self.members.iter().map(|m| &m.path).collect();
        if self.members.iter().any(|m| !member(m))
            || self
                .members
                .windows(2)
                .any(|pair| pair[0].path >= pair[1].path)
            || names.len() != self.members.len()
            || self
                .members
                .iter()
                .map(|m| m.path.to_lowercase())
                .collect::<BTreeSet<_>>()
                .len()
                != self.members.len()
            || !self.container.path.to_ascii_lowercase().ends_with(".zip")
                && !self.members.contains(&self.container)
            || snapshot_sha256(&self.container, &self.members)? != self.snapshot_sha256
            || self.members.iter().map(|m| m.bytes).sum::<u64>() > 4_u64 << 30
        {
            return Err(fail());
        }
        let mut layers = BTreeSet::new();
        for (index, o) in self.outputs.iter().enumerate() {
            if !names.contains(&o.member)
                || !text(&o.name, 256)
                || !text(&o.driver, 64)
                || o.storage
                    .layer_id()
                    .is_some_and(|id| id.0.is_nil() || !layers.insert(id))
            {
                return Err(fail());
            }
            let ok = match &o.storage {
                LocalIntakeStorage::Table {
                    source_table,
                    read_baseline,
                    read_policy,
                    table,
                    rows,
                    fields,
                    mapping,
                    spatial,
                } => {
                    let unique: BTreeSet<_> =
                        fields.iter().map(|f| f.name.to_lowercase()).collect();
                    text(source_table, 1024)
                        && match read_policy {
                            Some(TableReadPolicy::Worksheet { range, header_row }) => {
                                o.member.to_ascii_lowercase().ends_with(".xlsx")
                                    && range.as_ref().is_none_or(|r| text(r, 32))
                                    && header_row.is_none_or(|r| (1..=1_048_576).contains(&r))
                            }
                            Some(TableReadPolicy::Delimited { header_row, .. }) => {
                                [".csv", ".tsv"]
                                    .iter()
                                    .any(|suffix| o.member.to_ascii_lowercase().ends_with(suffix))
                                    && header_row.is_none_or(|r| (1..=50_000).contains(&r))
                            }
                            None => !o.member.to_ascii_lowercase().ends_with(".xlsx"),
                        }
                        && read_baseline
                            .as_deref()
                            .is_none_or(|b| sha(b) && read_policy.is_some())
                        && table == &table_name(self.generation, index)
                        && *rows <= 10_000_000
                        && fields.len() <= 2048
                        && (!fields.is_empty() || spatial.is_some())
                        && unique.len() == fields.len()
                        && fields.iter().all(|f| {
                            text(&f.name, 1024)
                                && text(&f.source_type, 256)
                                && text(&f.saved_type, 256)
                        })
                        && match mapping {
                            IntakeGeometryPolicy::Xy { x, y } => {
                                spatial.is_some() && text(x, 1024) && text(y, 1024) && x != y
                            }
                            IntakeGeometryPolicy::AttributeTable => spatial.is_none(),
                            IntakeGeometryPolicy::Declared => true,
                        }
                        && spatial
                            .as_ref()
                            .is_none_or(|s| text(&s.column, 1024) && crs_ok(&s.crs))
                }
                LocalIntakeStorage::Raster {
                    file,
                    source_bands,
                    size,
                    transform,
                    crs,
                    ..
                } => {
                    let unique: BTreeSet<_> = source_bands.iter().collect();
                    let det = transform[1] * transform[5] - transform[2] * transform[4];
                    sha(&file.sha256)
                        && file.path == format!("assets/rasters/{}.tif", file.sha256)
                        && file.bytes > 0
                        && !source_bands.is_empty()
                        && source_bands.len() <= 2048
                        && source_bands.iter().all(|b| (1..=2048).contains(b))
                        && unique.len() == source_bands.len()
                        && size.iter().all(|n| *n > 0)
                        && transform.iter().all(|n| n.is_finite())
                        && det.is_finite()
                        && det != 0.
                        && crs_ok(crs)
                }
            };
            if !ok {
                return Err(fail());
            }
        }
        Ok(())
    }
}
pub fn validate_index(records: &BTreeMap<Uuid, LocalIntake>) -> Result<(), String> {
    if records.len() > 4096 {
        return Err("Too many local intakes".into());
    }
    let mut layers = BTreeSet::new();
    for (id, record) in records {
        if id != &record.id
            || record
                .outputs
                .iter()
                .filter_map(|o| o.storage.layer_id())
                .any(|l| !layers.insert(l))
        {
            return Err("Duplicate local intake identity".into());
        }
        record.validate()?;
    }
    Ok(())
}
