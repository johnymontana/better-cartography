//! Convert the selection in one SQL pass through a private candidate.
//! Inputs are generated relation/column expressions, never user-supplied SQL.
use super::*;
use crate::local::{FieldPolicy, LocalChoice};

impl Database {
    /// Local intake must work offline. Only load the spatial extension the
    /// distribution supplies or the developer installed during setup.
    pub fn open_local_candidate(path: Option<&Path>) -> Result<Self, DataError> {
        let flags = config()?.with("autoinstall_known_extensions", "false")?;
        let connection = match path {
            Some(path) => Connection::open_with_flags(path, flags)?,
            None => Connection::open_in_memory_with_flags(flags)?,
        };
        Self::init(
            connection,
            DATABASES_OPENED.fetch_add(1, Ordering::Relaxed) + 1,
        )
    }

    pub(crate) fn local_project(
        &self,
        table: &str,
        choice: &LocalChoice,
        cols: &[String],
        relation: &str,
        geom: &str,
    ) -> Result<(), DataError> {
        check_user_identifier(table)?;
        let mut projected = Vec::new();
        for (field, expr) in choice.fields.iter().zip(cols) {
            let name = quote_ident(&field.name);
            let value = match field.policy {
                // A DuckDB numeric cast can silently round 1.5 to 2.
                FieldPolicy::Integer => format!(
                    "CASE WHEN {expr} IS NULL OR system.main.regexp_full_match(CAST({expr} AS VARCHAR), '[+-]?[0-9]+') THEN CAST({expr} AS BIGINT) ELSE system.main.error('Expected an integer without rounding') END"
                ),
                FieldPolicy::Real => format!(
                    "CASE WHEN {expr} IS NULL OR system.main.isfinite(CAST({expr} AS DOUBLE)) THEN CAST({expr} AS DOUBLE) ELSE system.main.error('Expected a finite real number') END"
                ),
                other => format!("CAST({expr} AS {})", other.sql()),
            };
            projected.push(format!("{value} AS {name}"));
        }
        let geometry = if let (Some(x), Some(y)) = (&choice.x, &choice.y) {
            let coordinate = |name: &str| -> String {
                let i = choice
                    .fields
                    .iter()
                    .position(|f| f.name == name)
                    .expect("validated point coordinate");
                format!("CAST({} AS DOUBLE)", cols[i])
            };
            let (x, y) = (coordinate(x), coordinate(y));
            format!(
                "CASE WHEN system.main.isfinite({x}) AND system.main.isfinite({y}) THEN system.main.ST_Point({x},{y}) ELSE system.main.error('Expected finite X and Y in every row') END"
            )
        } else {
            geom.into()
        };
        projected.push(format!("{geometry} AS geom"));
        self.execute_batch(&format!(
            "CREATE TABLE {} AS SELECT {} FROM {relation}",
            quote_ident(table),
            projected.join(",")
        ))
    }

    pub(crate) fn finish_local(
        &self,
        table: &str,
        expected: u64,
        crs: Option<String>,
    ) -> Result<ImportSummary, DataError> {
        let rows = self.row_count(table)?;
        if u64::try_from(rows) != Ok(expected) {
            return Err(DataError::Other(
                "The source row count changed during intake".into(),
            ));
        }
        let diagnostics =
            self.imported_table_diagnostics(table, Some("geom"), rows, crs.as_deref())?;
        if diagnostics
            .geometry
            .as_ref()
            .is_some_and(|g| g.invalid_geometries > 0)
        {
            return Err(DataError::Other(
                "Invalid geometry. No rows were added. Check and repair the source.".into(),
            ));
        }
        if crs.is_some() {
            self.execute_batch(&format!(
                "CREATE INDEX {} ON {} USING RTREE (geom)",
                quote_ident(&format!("{table}_geom_rtree")),
                quote_ident(table)
            ))?;
        }
        Ok(ImportSummary {
            table: table.into(),
            rows,
            geometry_column: Some("geom".into()),
            crs: self.geometry_crs(table, "geom")?,
            extent: self.extent(table, "geom")?,
            geometry_type: self.geometry_type(table, "geom")?,
            resolved_source_crs: crs,
            diagnostics,
        })
    }
}
