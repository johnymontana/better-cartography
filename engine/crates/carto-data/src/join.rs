//! Plain-table imports and deterministic attribute joins (#205).
pub mod sheet;
use std::path::Path;

use crate::{
    ColumnInfo, DataError, Database, ImportSummary, check_user_identifier, quote_ident,
    quote_literal,
};

/// Immutable source tables retained by join commands for deterministic redo.
pub const JOIN_SNAPSHOT_PREFIX: &str = "__carto_join_";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct JoinSummary {
    /// Layer rows with a matching file key (not the number of pairs).
    pub matched: i64,
    pub unmatched_layer_rows: i64,
    pub unmatched_other_rows: i64,
    /// Non-NULL file keys that TRY_CAST could not convert to the layer's key type.
    pub unconvertible_keys: i64,
}

impl Database {
    fn table_reader(&self, path: &Path) -> Result<String, DataError> {
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let path = quote_literal(&path.to_string_lossy());
        Ok(match extension.as_str() {
            "csv" | "txt" => format!("read_csv_auto({path}, sample_size = -1)"),
            "tsv" => format!("read_csv_auto({path}, delim = '\t', sample_size = -1)"),
            "parquet" | "geoparquet" => format!("read_parquet({path})"),
            "xlsx" => {
                self.load_import_extension("excel").map_err(|e| {
                    DataError::Other(format!(
                        "XLSX import needs DuckDB's optional excel extension: {e}"
                    ))
                })?;
                format!("read_xlsx({path})")
            }
            _ => format!("ST_Read({path})"),
        })
    }

    /// Describe a file without materializing it in the project database.
    pub fn table_columns(&self, path: &Path) -> Result<Vec<ColumnInfo>, DataError> {
        let reader = self.table_reader(path)?;
        let columns: Vec<ColumnInfo> = self.run(|conn| {
            let mut stmt = conn.prepare(&format!("DESCRIBE SELECT * FROM {reader}"))?;
            stmt.query_map([], |r| {
                Ok(ColumnInfo {
                    name: r.get(0)?,
                    data_type: r.get(1)?,
                })
            })?
            .collect()
        })?;
        for column in &columns {
            check_user_identifier(&column.name)?;
        }
        Ok(columns)
    }

    /// Import a plain table under a new name. Unlike vector import, this
    /// preserves every source field and adds neither a layer nor an index.
    /// Existing tables are refused, never replaced underneath an undo step.
    pub fn import_table(&self, path: &Path, table: &str) -> Result<ImportSummary, DataError> {
        check_user_identifier(table)?;
        self.import_table_inner(path, table)
    }

    /// Create a join-owned snapshot only. User imports cannot address this
    /// reserved namespace, and CREATE TABLE refuses an existing snapshot.
    /// Source column names retain the usual user-schema validation.
    pub fn import_join_snapshot(
        &self,
        path: &Path,
        table: &str,
    ) -> Result<ImportSummary, DataError> {
        if !table
            .strip_prefix(JOIN_SNAPSHOT_PREFIX)
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Err(DataError::Other(
                "invalid internal join snapshot name".into(),
            ));
        }
        self.import_table_inner(path, table)
    }

    fn import_table_inner(&self, path: &Path, table: &str) -> Result<ImportSummary, DataError> {
        self.table_columns(path)?;
        let reader = self.table_reader(path)?;
        self.execute_batch(&format!(
            "CREATE TABLE {} AS SELECT * FROM {reader};",
            quote_ident(table)
        ))?;
        Ok(ImportSummary {
            table: table.to_owned(),
            rows: self.row_count(table)?,
            geometry_column: None,
            crs: None,
            extent: None,
            geometry_type: None,
            resolved_source_crs: None,
            diagnostics: Default::default(),
        })
    }

    fn join_keys(
        &self,
        table: &str,
        key: &str,
        other_table: &str,
        other_key: &str,
    ) -> Result<(String, String, bool), DataError> {
        let other_columns = self.describe(other_table)?;
        self.join_keys_in(table, key, other_table, &other_columns, other_key)
    }

    /// [`join_keys`](Self::join_keys) with the other side's columns given
    /// (`other_table` names them in messages only).
    fn join_keys_in(
        &self,
        table: &str,
        key: &str,
        other_table: &str,
        other_columns: &[ColumnInfo],
        other_key: &str,
    ) -> Result<(String, String, bool), DataError> {
        let find = |columns: &[ColumnInfo],
                    table: &str,
                    name: &str|
         -> Result<ColumnInfo, DataError> {
            columns
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(name))
                .cloned()
                .ok_or_else(|| DataError::Other(format!("table “{table}” has no column “{name}”")))
        };
        let key = find(&self.describe(table)?, table, key)?;
        let other = find(other_columns, other_table, other_key)?;
        let left = format!("t.{}", quote_ident(&key.name));
        let right = format!("o.{}", quote_ident(&other.name));
        let cast = key.data_type != other.data_type;
        Ok((
            left,
            if cast {
                format!("TRY_CAST({right} AS {})", key.data_type)
            } else {
                right
            },
            cast,
        ))
    }

    /// Count matches and reject ambiguous file keys, including keys that
    /// become duplicates only after conversion ("01" and "1" → BIGINT 1).
    pub fn join_summary(
        &self,
        table: &str,
        key: &str,
        other_table: &str,
        other_key: &str,
    ) -> Result<JoinSummary, DataError> {
        let (left, right, cast) = self.join_keys(table, key, other_table, other_key)?;
        let table = quote_ident(table);
        let other = quote_ident(other_table);
        self.check_unique_keys(&other, &right, other_key)?;
        let matched: i64 = self.run(|conn| conn.query_row(&format!(
            "SELECT count(*) FROM {table} t WHERE EXISTS(SELECT 1 FROM {other} o WHERE {left} = {right})"
        ), [], |r| r.get(0)))?;
        let unmatched_layer_rows = self.run(|conn| {
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
        })? - matched;
        let unmatched_other_rows = self.run(|conn| conn.query_row(&format!(
            "SELECT count(*) FROM {other} o WHERE NOT EXISTS(SELECT 1 FROM {table} t WHERE {left} = {right})"
        ), [], |r| r.get(0)))?;
        let unconvertible_keys = if cast {
            self.run(|conn| {
                conn.query_row(
                    &format!(
                        "SELECT count(*) FROM {other} o WHERE o.{} IS NOT NULL AND {right} IS NULL",
                        quote_ident(other_key)
                    ),
                    [],
                    |r| r.get(0),
                )
            })?
        } else {
            0
        };
        Ok(JoinSummary {
            matched,
            unmatched_layer_rows,
            unmatched_other_rows,
            unconvertible_keys,
        })
    }

    /// [`join_summary`](Self::join_summary)'s key check on the file at
    /// `path`, read in place: a file key with duplicate values (also after
    /// conversion to the layer key's type) is refused with the same
    /// message, and no table is created (#505: a change-set step checks
    /// its join at `begin` without importing the file).
    pub fn check_join_file_keys(
        &self,
        table: &str,
        key: &str,
        path: &Path,
        other_key: &str,
    ) -> Result<(), DataError> {
        let columns = self.table_columns(path)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let (_, right, _) = self.join_keys_in(table, key, &name, &columns, other_key)?;
        let reader = self.table_reader(path)?;
        self.check_unique_keys(&format!("(SELECT * FROM {reader})"), &right, other_key)
    }

    /// Refuse a join whose file key `right` (over `o`, the rows of
    /// `other`) repeats a value.
    fn check_unique_keys(
        &self,
        other: &str,
        right: &str,
        other_key: &str,
    ) -> Result<(), DataError> {
        let duplicate: bool = self.run(|conn| conn.query_row(&format!(
            "SELECT EXISTS(SELECT 1 FROM {other} o WHERE {right} IS NOT NULL GROUP BY {right} HAVING count(*) > 1)"
        ), [], |r| r.get(0)))?;
        if duplicate {
            return Err(DataError::Other(format!(
                "the file key “{other_key}” has duplicate values after conversion to the layer key type; make the file key unique before joining"
            )));
        }
        Ok(())
    }

    /// Add and fill the requested columns atomically, retaining feature
    /// rowids and recreating the existing R-tree through `alter_table`.
    pub fn join_columns(
        &self,
        table: &str,
        key: &str,
        other_table: &str,
        other_key: &str,
        columns: &[(String, String, String)],
    ) -> Result<(), DataError> {
        for (source, _, data_type) in columns {
            self.check_column_update_type(source, data_type)?;
        }
        self.join_summary(table, key, other_table, other_key)?;
        let (left, right, _) = self.join_keys(table, key, other_table, other_key)?;
        let t = quote_ident(table);
        let mut sql = String::new();
        for (_, name, data_type) in columns {
            check_user_identifier(name)?;
            sql += &format!(
                "ALTER TABLE {t} ADD COLUMN {} {data_type};\n",
                quote_ident(name)
            );
        }
        let assignments = columns
            .iter()
            .map(|(source, target, _)| {
                format!("{} = o.{}", quote_ident(target), quote_ident(source))
            })
            .collect::<Vec<_>>()
            .join(", ");
        sql += &format!(
            "UPDATE {t} AS t SET {assignments} FROM {} o WHERE {left} = {right};",
            quote_ident(other_table)
        );
        self.alter_table(table, &sql)
    }
}

/// A Census boundary's key is only meaningful within its level and vintage.
/// Check every row, including those outside the map's clipped extent. Never
/// echo an untrusted row or coerce a numeric code back into padded text.
#[derive(Clone, Copy, Debug)]
pub struct CensusJoin {
    pub county: bool,
    pub vintage: u16,
}

impl CensusJoin {
    pub fn check_file(&self, db: &Database, path: &Path, key: &str) -> Result<(), DataError> {
        self.validate(db, &db.table_reader(path)?, &db.table_columns(path)?, key)
    }

    pub fn check_snapshot(&self, db: &Database, table: &str, key: &str) -> Result<(), DataError> {
        self.validate(db, &quote_ident(table), &db.describe(table)?, key)
    }

    fn validate(
        &self,
        db: &Database,
        reader: &str,
        columns: &[ColumnInfo],
        key: &str,
    ) -> Result<(), DataError> {
        let field = |name: &str| columns.iter().find(|c| c.name.eq_ignore_ascii_case(name));
        let (level, width) = if self.county {
            ("county", 5)
        } else {
            ("state", 2)
        };
        if field("GEOLEVEL").is_none() || field("VINTAGE").is_none() {
            return Err(DataError::Other(format!(
                "GEOID requires GEOLEVEL ({level}) and VINTAGE ({}) in the statistics table.",
                self.vintage
            )));
        }
        if field(key).is_none_or(|c| c.data_type != "VARCHAR") {
            return Err(DataError::Other(format!(
                "GEOID must be {width}-digit text, including leading zeros."
            )));
        }
        let sql = format!(
            "SELECT count(*)>0 AND count(*) FILTER (WHERE (lower(GEOLEVEL::VARCHAR)='{level}') IS NOT TRUE)=0,
            count(*) FILTER (WHERE (VINTAGE::VARCHAR='{}') IS NOT TRUE)=0,
            count(*) FILTER (WHERE regexp_full_match({},'[0-9]{{{width}}}') IS NOT TRUE)=0 FROM {reader}",
            self.vintage,
            quote_ident(key)
        );
        let (level_ok, vintage_ok, format_ok): (bool, bool, bool) =
            db.run(|conn| conn.query_row(&sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))))?;
        if !level_ok {
            return Err(DataError::Other(format!(
                "GEOID requires GEOLEVEL {level} on every statistics row."
            )));
        }
        if !vintage_ok {
            return Err(DataError::Other(format!(
                "GEOID requires VINTAGE {}. Review a crosswalk before switching years.",
                self.vintage
            )));
        }
        if !format_ok {
            return Err(DataError::Other(format!(
                "GEOID requires {width}-digit text on every statistics row."
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn database() -> Option<Database> {
        Database::open_in_memory()
            .map_err(|e| eprintln!("skipping: spatial unavailable ({e})"))
            .ok()
    }
    #[test]
    fn imports_csv_tsv_and_parquet_with_inferred_types() {
        let Some(db) = database() else { return };
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("data's.csv");
        std::fs::write(&csv, "code,value\nFRA,0.91\nDEU,0.95\n").unwrap();
        let schema = db.table_columns(&csv).unwrap();
        assert_eq!(schema[0].data_type, "VARCHAR");
        assert_eq!(schema[1].data_type, "DOUBLE");
        assert!(db.list_tables().unwrap().is_empty());
        assert_eq!(db.import_table(&csv, "csv").unwrap().rows, 2);
        let parquet = dir.path().join("data.parquet");
        db.execute_batch(&format!(
            "COPY csv TO {} (FORMAT PARQUET)",
            quote_literal(&parquet.to_string_lossy())
        ))
        .unwrap();
        assert_eq!(db.import_table(&parquet, "pq").unwrap().rows, 2);
        assert_eq!(db.describe("pq").unwrap(), schema);
        let tsv = dir.path().join("data.tsv");
        std::fs::write(&tsv, "code\tvalue\nFRA\t3\n").unwrap();
        assert_eq!(db.import_table(&tsv, "tsv").unwrap().rows, 1);
        assert!(db.import_table(&csv, "csv").is_err());
        assert_eq!(db.row_count("csv").unwrap(), 2);
        assert!(
            db.import_table(&dir.path().join("missing.csv"), "missing")
                .unwrap_err()
                .to_string()
                .contains("missing.csv")
        );
    }
    #[test]
    fn duplicate_layer_keys_match_independently_and_null_file_keys_never_match() {
        let Some(db) = database() else { return };
        db.execute_batch("CREATE TABLE target AS SELECT * FROM (VALUES ('A'), ('A'), ('B')) v(key); CREATE TABLE source AS SELECT * FROM (VALUES ('A', 1), ('X', 2), (NULL, 3), (NULL, 4)) v(key, score)").unwrap();
        assert_eq!(
            db.join_summary("target", "key", "source", "key").unwrap(),
            JoinSummary {
                matched: 2,
                unmatched_layer_rows: 1,
                unmatched_other_rows: 3,
                unconvertible_keys: 0,
            }
        );
        db.join_columns(
            "target",
            "key",
            "source",
            "key",
            &[("score".into(), "score".into(), "INTEGER".into())],
        )
        .unwrap();
        assert_eq!(
            db.query_json("SELECT score FROM target ORDER BY rowid")
                .unwrap(),
            ["{\"score\":1}", "{\"score\":1}", "{\"score\":null}"]
        );
    }

    #[test]
    fn nested_columns_are_refused_without_rewriting_feature_rowids() {
        let Some(db) = database() else { return };
        db.execute_batch("CREATE TABLE target AS SELECT * FROM (VALUES (1), (2), (3)) v(key); CREATE TABLE source AS SELECT * FROM (VALUES (1, [10,20]), (3, [30])) v(key, vals)").unwrap();
        let before = db
            .query_json("SELECT rowid AS fid, key FROM target ORDER BY key")
            .unwrap();
        assert!(
            db.join_columns(
                "target",
                "key",
                "source",
                "key",
                &[("vals".into(), "vals".into(), "INTEGER[]".into())]
            )
            .unwrap_err()
            .to_string()
            .contains("preserving feature IDs")
        );
        assert_eq!(
            db.query_json("SELECT rowid AS fid, key FROM target ORDER BY key")
                .unwrap(),
            before
        );
        assert_eq!(db.describe("target").unwrap().len(), 1);
        for ty in [
            "INTEGER[]",
            "INTEGER[2]",
            "MAP(VARCHAR, INTEGER)",
            "STRUCT(x INTEGER)",
            "UNION(i INTEGER, s VARCHAR)",
            "VARIANT",
            "GEOMETRY",
            "GEOMETRY('EPSG:4326')",
        ] {
            assert!(db.check_column_update_type("v", ty).is_err(), "{ty}");
        }
    }

    #[test]
    fn reserved_import_names_are_refused_before_mutation() {
        let Some(db) = database() else { return };
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("data.csv");
        std::fs::write(&csv, "__CARTO_secret,value\n1,2\n").unwrap();
        assert!(
            db.import_table(&csv, "data")
                .unwrap_err()
                .to_string()
                .contains("reserved")
        );
        assert!(db.list_tables().unwrap().is_empty());
        assert!(db.import_table(&csv, "__carto_data").is_err());
    }

    #[test]
    fn join_snapshot_import_is_narrow_and_never_replaces_existing_data() {
        let Some(db) = database() else { return };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stats.csv");
        std::fs::write(&path, "code,value\nA,1\n").unwrap();
        for name in [
            "stats",
            "__carto_undo_1",
            "__carto_join_",
            "__carto_join_bad",
        ] {
            assert!(db.import_join_snapshot(&path, name).is_err(), "{name}");
        }
        let name = "__carto_join_1";
        assert!(db.import_table(&path, name).is_err());
        db.import_join_snapshot(&path, name).unwrap();
        let before = db.query_json("SELECT * FROM __carto_join_1").unwrap();
        std::fs::write(&path, "code,value\nB,2\n").unwrap();
        assert!(db.import_join_snapshot(&path, name).is_err());
        assert_eq!(
            db.query_json("SELECT * FROM __carto_join_1").unwrap(),
            before
        );
        std::fs::write(&path, "__carto_secret,value\nB,2\n").unwrap();
        assert!(db.import_join_snapshot(&path, "__carto_join_2").is_err());
        assert_eq!(db.list_tables().unwrap().len(), 1);
    }
    #[test]
    fn imports_a_geopackage_attribute_table() {
        use gdal::vector::{
            Feature, FieldDefn, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType,
        };
        let Some(db) = database() else { return };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("attributes.gpkg");
        {
            let driver = gdal::DriverManager::get_driver_by_name("GPKG").unwrap();
            let mut dataset = driver.create_vector_only(&path).unwrap();
            let layer = dataset
                .create_layer(LayerOptions {
                    name: "attributes",
                    ty: OGRwkbGeometryType::wkbNone,
                    ..Default::default()
                })
                .unwrap();
            FieldDefn::new("code", OGRFieldType::OFTString)
                .unwrap()
                .add_to_layer(&layer)
                .unwrap();
            let mut feature = Feature::new(layer.defn()).unwrap();
            feature.set_field_string(0, "FRA").unwrap();
            feature.create(&layer).unwrap();
        }
        assert_eq!(db.import_table(&path, "attributes").unwrap().rows, 1);
        assert!(
            db.describe("attributes")
                .unwrap()
                .iter()
                .any(|c| c.name == "code")
        );
    }
}
