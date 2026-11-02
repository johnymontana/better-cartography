use super::{StagedIntakeTable, problem};
use crate::{ColumnInfo, DataError, Database, check_user_identifier, quote_ident, quote_literal};

impl StagedIntakeTable {
    /// Copy an already normalized, private GeoPackage to a new table on a
    /// candidate document database. Project only the admitted fields, so the
    /// temporary GeoPackage's synthetic feature ID never replaces a source ID.
    pub fn copy_into(
        &self,
        candidate: &Database,
        table: &str,
    ) -> Result<Vec<ColumnInfo>, DataError> {
        self.write_selected(candidate, table)
    }
    pub fn copy_into_cancellable(
        &self,
        candidate: &Database,
        table: &str,
        control: &carto_terrain::TerrainReadControl,
    ) -> Result<Vec<ColumnInfo>, DataError> {
        let _guard = crate::interrupt_guard::InterruptGuard::new(
            candidate.conn(),
            std::sync::Arc::clone(control.cancellation_token()),
            "intake-table-copy",
        )
        .map_err(problem)?;
        self.write_selected(candidate, table)
    }
    fn write_selected(
        &self,
        candidate: &Database,
        table: &str,
    ) -> Result<Vec<ColumnInfo>, DataError> {
        if !carto_core::intake::is_intake_table(table) {
            check_user_identifier(table)?;
        }
        let path = self.path();
        let reader = format!(
            "ST_Read({}, layer='intake')",
            quote_literal(&path.to_string_lossy())
        );
        let schema: Vec<(String, String)> = candidate.run(|conn| {
            let mut stmt = conn.prepare(&format!("DESCRIBE SELECT * FROM {reader}"))?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })?;
        let mut expressions = Vec::new();
        for field in &self.manifest.fields {
            check_user_identifier(&field.name)?;
            let name = schema
                .iter()
                .find(|(name, t)| name == &field.name && !t.starts_with("GEOMETRY"))
                .ok_or_else(|| {
                    problem(format!(
                        "Normalized field {:?} changed in the document database adapter",
                        field.name
                    ))
                })?;
            expressions.push(quote_ident(&name.0));
        }
        if let Some(name) = &self.manifest.geometry {
            let mut geometries = schema.iter().filter(|(_, t)| t.starts_with("GEOMETRY"));
            let (input, _) = geometries.next().ok_or_else(|| {
                problem("Normalized geometry is missing in the document database adapter")
            })?;
            if geometries.next().is_some() {
                return Err(problem("Normalized sublayer has ambiguous geometry"));
            }
            expressions.push(format!("{} AS {}", quote_ident(input), quote_ident(name)));
        }
        if expressions.is_empty() {
            return Err(problem(
                "Select a geometry or at least one attribute column",
            ));
        }
        let t = quote_ident(table);
        candidate.execute_batch(&format!(
            "CREATE TABLE {t} AS SELECT {} FROM {reader}",
            expressions.join(", ")
        ))?;
        if candidate.row_count(table)? != i64::try_from(self.manifest.rows).map_err(problem)? {
            return Err(problem(
                "Prepared record count differs from the admitted source",
            ));
        }
        if let Some(name) = &self.manifest.geometry {
            let index = quote_ident(&format!("{table}_geom_rtree"));
            candidate.execute_batch(&format!(
                "CREATE INDEX {index} ON {t} USING RTREE ({})",
                quote_ident(name)
            ))?;
        }
        candidate.describe(table)
    }
}
