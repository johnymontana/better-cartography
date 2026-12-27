//! Version 1 of the file intake matrix (#433). The digest binds the entire
//! reviewed input, including sidecars. Never accept a caller's schema or SQL.
mod kml;
pub use kml::{KmlBatch, KmlInfo, KmlRefresh, KmlSaved};
mod filegdb;
pub mod gpx;
pub mod parquet;
pub mod sheet;
mod snapshot;
mod vector;

use crate::{DataError, Database, ImportSummary, RasterInfo};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use snapshot::{Snapshot, extension};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

type Result<T> = std::result::Result<T, DataError>;
fn invalid(s: impl Into<String>) -> DataError {
    DataError::Other(s.into())
}
fn check(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        Err(invalid("Local intake canceled"))
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalReport {
    /// Per-layer folder and rendering choices, aligned with layers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kml: Option<Vec<KmlInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<sheet::SheetFacts>,
    pub version: u32,
    pub digest: String,
    pub bytes: u64,
    pub layers: Vec<LocalLayer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalLayer {
    pub index: u32,
    pub name: String,
    pub driver: String,
    pub rows: u64,
    pub geometry: Option<String>,
    pub crs: Option<String>,
    pub units: Option<String>,
    pub fields: Vec<LocalField>,
    pub bands: Vec<String>,
    pub warnings: Vec<String>,
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalField {
    pub name: String,
    pub source_type: String,
    /// Absent when conversion would be ambiguous. Explicitly omit the field.
    pub suggested: Option<FieldPolicy>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldPolicy {
    Text,
    Integer,
    Real,
    Boolean,
}

impl FieldPolicy {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Text => "VARCHAR",
            Self::Integer => "BIGINT",
            Self::Real => "DOUBLE",
            Self::Boolean => "BOOLEAN",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalSelection {
    /// Reinspect a KML/KMZ snapshot as a new version of this group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<KmlRefresh>,
    pub version: u32,
    pub digest: String,
    pub layers: Vec<LocalChoice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parquet: Option<parquet::ParquetRead>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<sheet::TableRead>,
    pub index: u32,
    pub fields: Vec<FieldChoice>,
    pub missing_crs: Option<String>,
    /// Pair X (longitude/easting) and Y (latitude/northing) in a table.
    pub x: Option<String>,
    pub y: Option<String>,
    pub accept_warnings: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldChoice {
    pub name: String,
    pub policy: FieldPolicy,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct IntakeSchemas {
    imports: Vec<KmlBatch>,
    parquet: parquet::ParquetReview,
    join: crate::join::sheet::SheetReview,
    report: LocalReport,
    selection: LocalSelection,
}

pub fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<IntakeSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

#[derive(Debug)]
enum Source {
    Kml(kml::Table),
    Gpx(Box<gpx::Table>),
    Table(sheet::Cells),
    Vector(PathBuf, usize),
    Raster(Box<RasterInfo>),
    Parquet(Box<parquet::ParquetColumn>),
}

pub struct LocalFile {
    _snapshot: Snapshot,
    pub report: LocalReport,
    sources: Vec<Source>,
}

impl LocalFile {
    pub fn inspect(path: &Path, stop: &AtomicBool) -> Result<Self> {
        Self::inspect_with(path, None, stop)
    }

    pub fn inspect_with(
        path: &Path,
        options: Option<&sheet::TableRead>,
        stop: &AtomicBool,
    ) -> Result<Self> {
        let snapshot = Snapshot::capture(path, stop)?;
        let mut facts = None;
        if options.is_some() && !matches!(extension(path).as_str(), "csv" | "tsv" | "xlsx") {
            return Err(invalid("Sheet choices require CSV, TSV or XLSX"));
        }
        let mut layers = vec![];
        let mut sources = vec![];
        for name in &snapshot.files {
            check(stop)?;
            let file = snapshot.root.path().join(name);
            let entries = match extension(&file).as_str() {
                "kml" | "kmz" => kml::inspect(&file, stop)?,
                "gpx" => gpx::inspect(&file, stop)?,
                "xlsx" | "csv" | "tsv" => {
                    let (layer, cells, report) =
                        sheet::inspect(&file, options.cloned().unwrap_or_default(), stop)?;
                    facts = Some(report);
                    vec![(layer, Source::Table(cells))]
                }
                "tif" | "tiff" => vec![vector::raster(&file)?],
                "parquet" | "geoparquet" => parquet::inspect(&file)?,
                _ => vector::inspect(&file, stop)?,
            };
            for (mut layer, source) in entries {
                if layers.len() >= 64
                    || layer.fields.len() > 256
                    || layer.rows > 5_000_000 && layer.bands.is_empty()
                {
                    return Err(invalid(
                        "Local intake is limited to 64 layers, 256 fields and 5 million rows per table",
                    ));
                }
                layer.index = layers.len() as u32;
                layers.push(layer);
                sources.push(source);
            }
        }
        check(stop)?;
        if layers.is_empty() {
            return Err(invalid("No supported layers in the dataset"));
        }
        let kml = sources
            .iter()
            .map(|source| match source {
                Source::Kml(table) => Some(table.info.clone()),
                _ => None,
            })
            .collect();
        let digest = if let Some(f) = &facts {
            use sha2::{Digest, Sha256};
            let mut hash = Sha256::new();
            hash.update(b"carto/table-read/v1");
            hash.update(&snapshot.digest);
            hash.update(serde_json::to_vec(&f.options).map_err(|e| invalid(e.to_string()))?);
            format!("{:x}", hash.finalize())
        } else {
            snapshot.digest.clone()
        };
        let report = LocalReport {
            sheet: facts,
            kml,
            version: 1,
            digest,
            bytes: snapshot.bytes,
            layers,
        };
        Ok(Self {
            _snapshot: snapshot,
            report,
            sources,
        })
    }

    pub fn verify(&self, selection: &LocalSelection) -> Result<()> {
        if selection.refresh.is_some() && self.report.kml.is_none() {
            return Err(invalid(
                "A KML refresh requires an inspected KML or KMZ file",
            ));
        }
        if selection.version != 1 || selection.digest != self.report.digest {
            return Err(invalid(
                "The dataset or intake policy changed. Inspect it again",
            ));
        }
        if selection.layers.is_empty() || selection.layers.len() > self.sources.len() {
            return Err(invalid("Choose at least one available layer"));
        }
        let mut seen = std::collections::HashSet::new();
        for choice in &selection.layers {
            if !seen.insert(choice.index) {
                return Err(invalid("Repeated layer index"));
            }
            let layer = self.layer(choice)?;
            if choice.parquet.is_some()
                && !matches!(self.sources[choice.index as usize], Source::Parquet(_))
            {
                return Err(invalid("Parquet choices require a Parquet source"));
            }
            if let Some(opts) = &choice.sheet
                && self
                    .report
                    .sheet
                    .as_ref()
                    .is_none_or(|f| f.options != *opts)
            {
                return Err(invalid("Sheet options changed. Inspect the source again"));
            }
            if let Some(reason) = &layer.blocked {
                return Err(invalid(reason));
            }
            if !layer.warnings.is_empty() && !choice.accept_warnings {
                return Err(invalid("Review and acknowledge the layer warnings"));
            }
            if self.report.kml.is_some() {
                for required in ["kml_id", "kml_key"] {
                    if !choice
                        .fields
                        .iter()
                        .any(|f| f.name == required && f.policy == FieldPolicy::Text)
                    {
                        return Err(invalid(
                            "Keep kml_id and kml_key as Text to preserve source identities",
                        ));
                    }
                }
            }
            let columns = choice.columns(layer)?;
            if let Source::Gpx(_) = &self.sources[choice.index as usize] {
                gpx::verify(layer, choice)?;
            }
            if !layer.bands.is_empty() {
                if !columns.is_empty() || choice.missing_crs.is_some() || choice.x.is_some() {
                    return Err(invalid(
                        "GeoTIFF requires a declared CRS and uses the original bands",
                    ));
                }
            } else {
                choice.crs(layer)?;
                if layer.geometry.is_none() && columns.is_empty() {
                    return Err(invalid("Select at least one field for a table"));
                }
            }
        }
        Ok(())
    }

    pub fn layer(&self, choice: &LocalChoice) -> Result<&LocalLayer> {
        self.report
            .layers
            .get(choice.index as usize)
            .ok_or_else(|| invalid("Unknown sublayer"))
    }
    pub fn raster(&self) -> Option<&RasterInfo> {
        if let [Source::Raster(info)] = &self.sources[..] {
            Some(info)
        } else {
            None
        }
    }

    pub fn materialize_interruptible(
        &self,
        db: &Database,
        table: &str,
        choice: &LocalChoice,
        stop: &std::sync::Arc<AtomicBool>,
    ) -> Result<ImportSummary> {
        let _cancel =
            crate::interrupt_guard::InterruptGuard::new(db.conn(), stop.clone(), "local-file")
                .map_err(|e| invalid(e.to_string()))?;
        self.materialize(db, table, choice, stop)
    }

    /// Populate one *fresh* table on a private candidate database. The caller
    /// discards the entire database on failure, including failed conversions.
    pub fn materialize(
        &self,
        db: &Database,
        table: &str,
        choice: &LocalChoice,
        stop: &AtomicBool,
    ) -> Result<ImportSummary> {
        self.verify(&LocalSelection {
            refresh: None,
            version: 1,
            digest: self.report.digest.clone(),
            layers: vec![choice.clone()],
        })?;
        let layer = self.layer(choice)?;
        check(stop)?;
        match &self.sources[choice.index as usize] {
            Source::Kml(data) => data.load(db, table, layer, choice, stop)?,
            Source::Gpx(data) => data.load(db, table, layer, choice, stop)?,
            Source::Table(cells) => cells.load(db, table, layer, choice, stop)?,
            Source::Vector(path, index) => {
                vector::load(db, table, path, *index, layer, choice, stop)?
            }
            Source::Parquet(column) => {
                let rows = column.load(db, table, layer, choice, stop)?;
                check(stop)?;
                return db.finish_local(table, rows, choice.crs(layer)?);
            }
            Source::Raster(_) => return Err(invalid("Use raster intake for GeoTIFF")),
        }
        check(stop)?;
        db.finish_local(table, layer.rows, choice.crs(layer)?)
    }
}

impl LocalChoice {
    fn crs(&self, layer: &LocalLayer) -> Result<Option<String>> {
        if layer.geometry.is_none() && self.x.is_none() {
            if self.missing_crs.is_some() {
                return Err(invalid("An attribute table has no coordinates"));
            }
            return Ok(None);
        }
        if self.missing_crs.is_some() && layer.crs.is_some() {
            return Err(invalid(
                "A missing CRS choice cannot replace a declared CRS",
            ));
        }
        let crs = layer
            .crs
            .as_ref()
            .or(self.missing_crs.as_ref())
            .ok_or_else(|| invalid("Specify the missing coordinate system"))?;
        crate::validate_crs(crs)?;
        Ok(Some(crs.clone()))
    }

    fn columns(&self, layer: &LocalLayer) -> Result<Vec<(usize, FieldPolicy)>> {
        let mut seen = std::collections::HashSet::new();
        let mut columns = vec![];
        for f in &self.fields {
            crate::check_user_identifier(&f.name)?;
            if f.name.is_empty()
                || f.name.contains('\0')
                || f.name.eq_ignore_ascii_case("geom")
                || !seen.insert(f.name.to_ascii_lowercase())
            {
                return Err(invalid(format!(
                    "Repeated or reserved column name: {}",
                    f.name
                )));
            }
            let i = layer
                .fields
                .iter()
                .position(|c| c.name == f.name && c.suggested.is_some())
                .ok_or_else(|| invalid(format!("Unknown or unsupported field: {}", f.name)))?;
            columns.push((i, f.policy));
        }
        match (&self.x, &self.y) {
            (None, None) => (),
            (Some(x), Some(y))
                if x != y
                    && layer.geometry.is_none()
                    && [x, y]
                        .iter()
                        .all(|v| self.fields.iter().any(|f| f.name == v.as_str())) => {}
            _ => {
                return Err(invalid(
                    "Choose two distinct, included X and Y fields on a table",
                ));
            }
        }
        Ok(columns)
    }
}
