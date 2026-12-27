//! Local GPX 1.0/1.1. Geometry is always XY. Elevation and time are optional
//! per *position*, not homogeneous dimensions of a polyline.
mod input;
mod output;
mod source;
pub(super) use input::inspect;
pub use output::{GpxExport, GpxKind, GpxMapping, GpxPolicy, GpxReport, schema_file_contents};

use super::*;
use crate::quote_ident;
use std::sync::Arc;

pub(super) const MAX_BYTES: usize = 8 << 20;
const MAX_FEATURES: usize = 10_000;
const MAX_POINTS: usize = 50_000;
const MAX_NAME: usize = 4096;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Vertex {
    // Bind metadata to the ordered source XY. Never attach it to a different
    // vertex after edits, deletion, reordering or replacing a geometry.
    xy: [f64; 2],
    name: Option<String>,
    ele_m: Option<f64>,
    time: Option<String>,
}

fn valid_time(time: &str) -> bool {
    time.len() <= 48
        && time.as_bytes().get(10) == Some(&b'T')
        && chrono::DateTime::parse_from_rfc3339(time).is_ok()
}

fn valid_xy([lon, lat]: [f64; 2]) -> bool {
    (-180.0..180.0).contains(&lon) && (-90.0..=90.0).contains(&lat)
}

#[derive(Debug)]
struct Original {
    bytes: Vec<u8>,
    version: String,
    extensions: usize,
    omitted: usize,
}
#[derive(Debug)]
struct Row {
    wkb: Vec<u8>,
    fields: Vec<Option<String>>,
}
#[derive(Debug)]
pub(super) struct Table {
    original: Arc<Original>,
    rows: Vec<Row>,
}

impl LocalFile {
    fn gpx_original(&self) -> Option<&Original> {
        match self.sources.first()? {
            Source::Gpx(table) => Some(&table.original),
            _ => None,
        }
    }

    /// Once per private candidate, including when several sublayers are chosen.
    /// The reserved table survives the same package snapshot as its layers.
    pub fn archive_gpx(&self, db: &Database, table: &str) -> Result<()> {
        if let Some(origin) = self.gpx_original() {
            if !table.starts_with("__carto_gpx_") {
                return Err(invalid("Expected a private GPX archive table"));
            }
            db.conn().execute(
                &format!(
                    "CREATE TABLE {} AS SELECT CAST(? AS BLOB) AS original_xml",
                    quote_ident(table)
                ),
                [origin.bytes.as_slice()],
            )?;
        }
        Ok(())
    }

    pub fn gpx_provenance(&self, table: &str) -> Option<serde_json::Value> {
        let origin = self.gpx_original()?;
        Some(serde_json::json!({
            "original_table": table, "version": origin.version, "horizontal": "EPSG:4326",
            "elevation_units": "metres", "vertical_datum": null,
            "extensions": origin.extensions, "other_omissions": origin.omitted,
        }))
    }
}

fn identity(name: &str) -> bool {
    matches!(
        name,
        "gpx_id" | "gpx_order" | "gpx_parent" | "gpx_segment" | "gpx_point"
    )
}

pub(super) fn verify(layer: &LocalLayer, choice: &LocalChoice) -> Result<()> {
    for field in &layer.fields {
        let selected = choice.fields.iter().find(|f| f.name == field.name);
        if selected.is_none() && identity(&field.name)
            || selected.is_some_and(|f| Some(f.policy) != field.suggested)
        {
            return Err(invalid(
                "Keep the GPX identity and order fields and the declared types of included fields",
            ));
        }
    }
    Ok(())
}

impl Table {
    pub(super) fn load(
        &self,
        db: &Database,
        table: &str,
        layer: &LocalLayer,
        choice: &LocalChoice,
        stop: &AtomicBool,
    ) -> Result<()> {
        let columns = choice.columns(layer)?;
        let stage = format!("{table}_gpx_stage");
        let sql = (0..columns.len())
            .map(|i| format!(", c{i} VARCHAR"))
            .collect::<String>();
        db.execute_batch(&format!(
            "CREATE TABLE {} (wkb BLOB{sql})",
            quote_ident(&stage)
        ))?;
        {
            use duckdb::types::Value;
            let mut writer = db.conn().appender(&stage)?;
            for row in &self.rows {
                check(stop)?;
                let cells = columns
                    .iter()
                    .map(|(i, _)| row.fields[*i].clone().map_or(Value::Null, Value::Text));
                writer.append_row(duckdb::appender_params_from_iter(
                    std::iter::once(Value::Blob(row.wkb.clone())).chain(cells),
                ))?;
            }
            writer.flush()?;
        }
        let cols = (0..columns.len())
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>();
        db.local_project(
            table,
            choice,
            &cols,
            &quote_ident(&stage),
            "system.main.ST_GeomFromWKB(wkb)",
        )?;
        db.execute_batch(&format!("DROP TABLE {}", quote_ident(&stage)))?;
        Ok(())
    }
}
