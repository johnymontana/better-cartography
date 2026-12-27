//! Bounded geographic delivery (#452). Read one verified table snapshot.
//! No style SQL, render cache, clipping, simplification or offsets participate.
mod output;
mod read;
mod shape;
use crate::{DataError, DatabaseReadCapture};
use carto_core::measurement::CoordinateOperation;
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

type Result<T> = std::result::Result<T, DataError>;
fn invalid(reason: impl ToString) -> DataError {
    DataError::Other(reason.to_string())
}
fn check(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        Err(invalid("Data export cancelled"))
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DataFormat {
    Geopackage,
    Geojson,
    Csv,
}
impl DataFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Geopackage => "gpkg",
            Self::Geojson => "geojson",
            Self::Csv => "csv",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CsvGeometry {
    Attributes,
    Xy,
    Wkt,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportField {
    pub source: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportTable {
    pub layer_id: String,
    /// Output table name. Must be unique within this file.
    pub name: String,
    /// Omit for all features. IDs are the physical IDs of the reviewed snapshot.
    pub row_ids: Option<Vec<i64>>,
    pub fields: Vec<ExportField>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DataExportRequest {
    pub format: DataFormat,
    /// Required only for CSV. X/Y is limited to single points.
    pub csv: Option<CsvGeometry>,
    /// Optional EPSG code. GeoJSON is always WGS 84 longitude/latitude.
    pub target_crs: Option<String>,
    /// All output is horizontal. Require consent if heights or measures exist.
    pub discard_zm: bool,
    pub layers: Vec<ExportTable>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ExportColumn {
    pub source: String,
    pub name: String,
    pub source_type: String,
    pub output_type: String,
    pub nulls: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ExportLayerReport {
    pub layer_id: String,
    pub name: String,
    pub derived: bool,
    pub rows: u64,
    pub fields: Vec<ExportColumn>,
    pub omitted: Vec<String>,
    pub source_crs: Option<String>,
    pub target_crs: Option<String>,
    pub operation: Option<CoordinateOperation>,
    pub families: BTreeSet<String>,
    pub null_geometry: u64,
    pub z_rows: u64,
    pub m_rows: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DataExportReport {
    pub review: String,
    pub revision: u64,
    pub data_revision: u64,
    pub format: DataFormat,
    pub csv: Option<CsvGeometry>,
    pub encoding: String,
    pub layers: Vec<ExportLayerReport>,
    pub warnings: Vec<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct DeliverySchemas {
    request: DataExportRequest,
    report: DataExportReport,
}
pub fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<DeliverySchemas>();
    let mut output = serde_json::to_string_pretty(&schema).expect("schema serializes");
    output.push('\n');
    output
}

/// Source names come only from Session, never from user SQL.
pub struct ExportSource {
    pub table: String,
    pub geometry: String,
    pub crs: String,
    pub derived: bool,
}

#[derive(Serialize)]
struct Row {
    id: i64,
    geometry: Option<Vec<u8>>,
    fields: Vec<serde_json::Value>,
}
pub struct PreparedData {
    report: DataExportReport,
    tables: Vec<Vec<Row>>,
    stop: Arc<AtomicBool>,
}
impl PreparedData {
    pub fn report(&self) -> &DataExportReport {
        &self.report
    }
    pub fn is_cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    pub fn into_report(self) -> DataExportReport {
        self.report
    }
}

impl DataExportRequest {
    pub fn validate(&self) -> Result<()> {
        if self.layers.is_empty()
            || self.layers.len() > 16
            || self.format != DataFormat::Geopackage && self.layers.len() != 1
        {
            return Err(invalid(
                "Choose one layer, or up to 16 layers for GeoPackage",
            ));
        }
        if self.csv.is_some() != (self.format == DataFormat::Csv) {
            return Err(invalid("Choose Attributes, X/Y or WKT only for CSV"));
        }
        if let Some(target) = &self.target_crs {
            if self.format == DataFormat::Geojson && target != "EPSG:4326"
                || self.csv == Some(CsvGeometry::Attributes)
            {
                return Err(invalid(
                    "GeoJSON requires EPSG:4326. Attribute CSV has no target CRS.",
                ));
            }
            if target.strip_prefix("EPSG:").is_none_or(|n| {
                n.is_empty() || n.len() > 8 || !n.bytes().all(|b| b.is_ascii_digit())
            }) {
                return Err(invalid("Choose a target EPSG code, for example EPSG:3857"));
            }
            crate::vector::validate_crs(target)?;
        }
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for layer in &self.layers {
            let name = layer.name.to_lowercase();
            if !read::valid_name(&layer.name)
                || name.starts_with("gpkg_")
                || name.starts_with("sqlite_")
                || name.starts_with("rtree_")
                || !names.insert(name)
                || !ids.insert(&layer.layer_id)
            {
                return Err(invalid(
                    "Choose unique layers and unique output names without reserved prefixes",
                ));
            }
            if layer.fields.len() > 128
                || layer
                    .row_ids
                    .as_ref()
                    .is_some_and(|ids| ids.is_empty() || ids.len() > 20_000)
            {
                return Err(invalid(
                    "Choose up to 128 attributes and either all rows or 1–20,000 feature IDs",
                ));
            }
        }
        Ok(())
    }

    pub fn prepare(
        &self,
        capture: DatabaseReadCapture,
        sources: &[ExportSource],
        revision: u64,
        data_revision: u64,
        stop: Arc<AtomicBool>,
    ) -> Result<PreparedData> {
        check(&stop)?;
        self.validate()?;
        if self.layers.len() != sources.len() {
            return Err(invalid("Missing export sources"));
        }
        let control =
            TerrainReadControl::with_cancellation(256 << 20, stop.clone()).map_err(invalid)?;
        let snapshot = capture.prepare_cancellable(&control, "geographic-export")?;
        let mut report=DataExportReport{review:String::new(),revision,data_revision,format:self.format,csv:self.csv,encoding:"UTF-8".into(),layers:vec![],warnings:vec![
            "Exports table geometry and attributes. Layer filters, cartographic displacement, clipping and render simplification do not apply.".into(),
            "This writes a separate file. Undo cannot reverse a file write. Replacement replaces the entire file, including every existing table.".into(),
        ]};
        report.warnings.push(match self.format {
            DataFormat::Geopackage=>"GeoPackage stores XY as double precision. The writer generates new feature IDs. Boolean fields become integers (1 or 0).",
            DataFormat::Geojson=>"WGS 84 longitude/latitude with double precision. Features are not split at the antimeridian. Integers outside the exact JSON interoperability range are refused.",
            DataFormat::Csv=>r"CSV fields are text. Nulls use \N. Keep codes as text and disable formula evaluation in spreadsheets. WKT decimal formatting may round coordinates.",
        }.into());
        let mut budget = read::Budget::default();
        let mut tables = vec![];
        for (choice, source) in self.layers.iter().zip(sources) {
            let (summary, rows) = budget.layer(snapshot.database(), self, choice, source, &stop)?;
            report.layers.push(summary);
            tables.push(rows);
        }
        snapshot.validate()?;
        drop(snapshot);
        // Bind the actual selected rows and transformed coordinates, including nulls.
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&(self, &report)).map_err(invalid)?);
        for table in &tables {
            for row in table {
                check(&stop)?;
                hash.update(row.id.to_le_bytes());
                hash.update(serde_json::to_vec(&row.fields).map_err(invalid)?);
                let geom = row.geometry.as_deref().unwrap_or_default();
                hash.update((geom.len() as u64).to_le_bytes());
                hash.update(geom);
            }
        }
        report.review = format!("{:x}", hash.finalize());
        Ok(PreparedData {
            report,
            tables,
            stop,
        })
    }
}

#[cfg(test)]
mod tests;
