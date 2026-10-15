//! Actual retained-table observations shared only by the import path and its tests.
use super::Database;
use crate::{DataError, ImportDiagnostics, ImportWarning, ImportedGeometryFacts, quote_ident};

impl Database {
    /// Keep this private: these facts describe the table at this import boundary,
    /// not a new public way to relabel later edits as original source diagnostics.
    pub(super) fn imported_table_diagnostics(
        &self,
        table: &str,
        geometry_column: Option<&str>,
        rows: i64,
        resolved_source_crs: Option<&str>,
    ) -> Result<ImportDiagnostics, DataError> {
        let mut diagnostics = ImportDiagnostics::default();
        diagnostics.record_source_crs(resolved_source_crs);
        if let Some(geometry) = geometry_column {
            let g = quote_ident(geometry);
            let t = quote_ident(table);
            let (nulls, empty, invalid): (u64, u64, u64) = self.run(|conn| {
                conn.query_row(&format!("SELECT count(*) FILTER (WHERE {g} IS NULL), count(*) FILTER (WHERE {g} IS NOT NULL AND ST_IsEmpty({g})), count(*) FILTER (WHERE {g} IS NOT NULL AND NOT ST_IsValid({g})) FROM {t}"), [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            })?;
            diagnostics.geometry = Some(ImportedGeometryFacts {
                retained_rows: u64::try_from(rows)
                    .map_err(|error| DataError::Other(error.to_string()))?,
                invalid_geometries: invalid,
                null_geometries: nulls,
                empty_geometries: empty,
                dropped_source_features: None,
            });
            if resolved_source_crs.is_none() {
                diagnostics.warnings.push(ImportWarning::MissingSourceCrs);
            }
            if invalid > 0 {
                diagnostics
                    .warnings
                    .push(ImportWarning::InvalidGeometriesRetained { count: invalid });
            }
            if nulls > 0 {
                diagnostics
                    .warnings
                    .push(ImportWarning::NullGeometriesRetained { count: nulls });
            }
            if empty > 0 {
                diagnostics
                    .warnings
                    .push(ImportWarning::EmptyGeometriesRetained { count: empty });
            }
        }
        Ok(diagnostics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_empty_geometry_diagnostics_match_actual_predicates_after_native_import() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("retained.geojson");
        std::fs::write(&source, r#"{"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{"n":1},"geometry":{"type":"Polygon","coordinates":[[[0,0],[2,2],[0,2],[2,0],[0,0]]]}},
            {"type":"Feature","properties":{"n":2},"geometry":null},
            {"type":"Feature","properties":{"n":3},"geometry":{"type":"Point","coordinates":[0,0]}},
            {"type":"Feature","properties":{"n":4},"geometry":{"type":"Point","coordinates":[1,1]}}
        ]}"#).unwrap();
        let db = Database::open_in_memory().unwrap();
        let imported = db.import_vector(&source, "retained").unwrap();
        let geometry = imported.geometry_column.as_deref().unwrap();
        let g = quote_ident(geometry);
        // Construct an actual stored empty after the native reader. This avoids
        // treating a source GeoJSON empty as proof that the reader retains it.
        db.execute_batch(&format!(
            "UPDATE retained SET {g} = ST_GeomFromText('POLYGON EMPTY') WHERE n = 3"
        ))
        .unwrap();
        let observed: Vec<(i64, bool, Option<bool>, Option<bool>)> = db
            .run(|conn| {
                let mut statement = conn.prepare(&format!(
                    "SELECT n, {g} IS NULL, {g} IS NOT NULL AND ST_IsEmpty({g}), \
                     {g} IS NOT NULL AND NOT ST_IsValid({g}) FROM retained ORDER BY n"
                ))?;
                statement
                    .query_map([], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })?
                    .collect()
            })
            .unwrap();
        assert_eq!(observed.len(), 4, "all native-import rows remain stored");
        assert_eq!(
            observed[0],
            (1, false, Some(false), Some(true)),
            "invalid bow-tie"
        );
        assert_eq!(
            observed[1],
            (2, true, Some(false), Some(false)),
            "null control"
        );
        assert_eq!(observed[2].0, 3);
        assert!(
            !observed[2].1 && observed[2].2 == Some(true),
            "actual non-null stored empty"
        );
        // Empty geometry validity is observed, not guessed from its WKT or the
        // source reader. Optional predicate results retain any native NULL;
        // only true contributes to the aggregate SQL FILTER count.
        assert_eq!(
            observed[3],
            (4, false, Some(false), Some(false)),
            "valid nonempty point"
        );
        let invalid = observed.iter().filter(|row| row.3 == Some(true)).count() as u64;
        let nulls = observed.iter().filter(|row| row.1).count() as u64;
        let empty = observed.iter().filter(|row| row.2 == Some(true)).count() as u64;
        assert!(invalid > 0 && nulls > 0 && empty > 0);
        let actual_rows = db.row_count("retained").unwrap();
        assert_eq!(actual_rows, 4);
        let diagnostics = db
            .imported_table_diagnostics(
                "retained",
                Some(geometry),
                actual_rows,
                imported.resolved_source_crs.as_deref(),
            )
            .unwrap();
        assert_eq!(diagnostics.source_crs, imported.diagnostics.source_crs);
        assert_eq!(
            diagnostics.geometry,
            Some(ImportedGeometryFacts {
                retained_rows: actual_rows as u64,
                invalid_geometries: invalid,
                null_geometries: nulls,
                empty_geometries: empty,
                dropped_source_features: None,
            })
        );
        let mut warnings = Vec::new();
        if imported.resolved_source_crs.is_none() {
            warnings.push(ImportWarning::MissingSourceCrs);
        }
        warnings.extend([
            ImportWarning::InvalidGeometriesRetained { count: invalid },
            ImportWarning::NullGeometriesRetained { count: nulls },
            ImportWarning::EmptyGeometriesRetained { count: empty },
        ]);
        assert_eq!(diagnostics.warnings, warnings);
    }
}
