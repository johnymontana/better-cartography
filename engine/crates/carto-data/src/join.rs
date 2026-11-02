//! Plain-table imports and deterministic attribute joins (#205).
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

/// Compare an admitted source against the layer using exactly the key
/// conversion that JoinColumns will apply. SQL NULL never matches a key.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct JoinKeyAudit {
    pub matched_layer_rows: i64,
    pub unmatched_layer_rows: i64,
    pub unmatched_source_rows: i64,
    pub null_layer_keys: i64,
    pub null_source_keys: i64,
    pub unconvertible_source_keys: i64,
    pub duplicate_layer_keys: i64,
    pub duplicate_source_keys: i64,
    /// Cardinality of keys present on both sides, before refusal of ambiguous matches.
    pub cardinality: JoinCardinality,
    pub duplicate_source_examples: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JoinCardinality {
    NoMatches,
    OneToOne,
    ManyToOne,
    OneToMany,
    ManyToMany,
}
impl Database {
    /// The registered intake table can be referenced only by its admitted, physical
    /// columns. Never make a join command the owner of the original intake table.
    pub fn copy_intake_join_snapshot(
        &self,
        source: &str,
        fields: &[&str],
        target: &str,
    ) -> Result<(), DataError> {
        if !carto_core::intake::is_intake_table(source)
            || !valid_snapshot_name(target)
            || fields.is_empty()
        {
            return Err(DataError::Other(
                "Invalid imported table or join snapshot".into(),
            ));
        }
        let qualified = self
            .constraint_base_table(source, fields[0])?
            .ok_or_else(|| {
                DataError::Other("The imported join source is no longer a physical table".into())
            })?;
        let allowed = self.run(|c| {
            let mut stmt = c.prepare(
                "SELECT name FROM system.main.pragma_table_info(?) WHERE dflt_value IS NULL",
            )?;
            stmt.query_map([&qualified], |r| r.get::<_, String>(0))?
                .collect::<Result<std::collections::HashSet<_>, _>>()
        })?;
        if fields.iter().any(|f| !allowed.contains(*f)) {
            return Err(DataError::Other(
                "An admitted source field is missing or is now computed".into(),
            ));
        }
        let columns = fields
            .iter()
            .map(|f| quote_ident(f))
            .collect::<Vec<_>>()
            .join(",");
        self.execute_batch(&format!(
            "CREATE TABLE {} AS SELECT {columns} FROM {qualified}",
            quote_ident(target)
        ))
    }
    /// Arms all the worker's source import, key audit and fingerprint SQL for Stop.
    pub fn join_interrupt(
        &self,
        control: &carto_terrain::TerrainReadControl,
    ) -> Result<impl Drop + use<>, DataError> {
        crate::interrupt_guard::InterruptGuard::new(
            self.conn(),
            std::sync::Arc::clone(control.cancellation_token()),
            "join-review",
        )
        .map_err(|e| DataError::Other(e.to_string()))
    }
    /// Stream an order-independent digest of the reviewed key and scalar values.
    pub fn join_content_digest(
        &self,
        snapshot: &str,
        fields: &[&str],
    ) -> Result<String, DataError> {
        use sha2::{Digest, Sha256};
        if !valid_snapshot_name(snapshot) || fields.is_empty() {
            return Err(DataError::Other("Expected a private join snapshot".into()));
        }
        let args = fields
            .iter()
            .map(|f| quote_ident(f))
            .collect::<Vec<_>>()
            .join(",");
        let mut q=self.conn().prepare(&format!("SELECT system.main.sha256(CAST(system.main.json_array({args}) AS VARCHAR)) AS d FROM {} ORDER BY d",quote_ident(snapshot)))?;
        let mut rows = q.query([])?;
        let mut digest = Sha256::new();
        while let Some(r) = rows.next()? {
            let part: String = r.get(0)?;
            digest.update(part.as_bytes());
        }
        Ok(format!("{:x}", digest.finalize()))
    }
}
fn valid_snapshot_name(name: &str) -> bool {
    name.strip_prefix(JOIN_SNAPSHOT_PREFIX)
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

impl Database {
    pub fn audit_join_keys(
        &self,
        table: &str,
        key: &str,
        other_table: &str,
        other_key: &str,
    ) -> Result<JoinKeyAudit, DataError> {
        let (left, right, _) = self.join_keys(table, key, other_table, other_key)?;
        let (table, other, raw) = (
            quote_ident(table),
            quote_ident(other_table),
            quote_ident(other_key),
        );
        // Grouping before the full join avoids allocating a potentially quadratic
        // Cartesian product even when both sides contain the same duplicate key.
        let groups = format!(
            "WITH l AS (
            SELECT {left} AS k, count(*) AS n FROM {table} t GROUP BY 1
        ), r AS (
            SELECT {right} AS k, count(*) AS n, count(o.{raw}) AS nonnull FROM {other} o GROUP BY 1
        )"
        );
        let sql = format!(
            "{groups} SELECT
            coalesce(sum(l.n) FILTER (WHERE r.n IS NOT NULL), 0)::BIGINT,
            coalesce(sum(l.n) FILTER (WHERE r.n IS NULL), 0)::BIGINT,
            coalesce(sum(r.n) FILTER (WHERE l.n IS NULL), 0)::BIGINT,
            coalesce(sum(l.n) FILTER (WHERE l.k IS NULL), 0)::BIGINT,
            coalesce(sum(r.n-r.nonnull) FILTER (WHERE r.k IS NULL), 0)::BIGINT,
            coalesce(sum(r.nonnull) FILTER (WHERE r.k IS NULL), 0)::BIGINT,
            count(*) FILTER (WHERE l.k IS NOT NULL AND l.n > 1),
            count(*) FILTER (WHERE r.k IS NOT NULL AND r.n > 1),
            count(*) FILTER (WHERE l.n > 1 AND r.n IS NOT NULL) > 0,
            count(*) FILTER (WHERE r.n > 1 AND l.n IS NOT NULL) > 0
            FROM l FULL OUTER JOIN r ON l.k=r.k"
        );
        let mut audit = self.run(|conn| {
            conn.query_row(&sql, [], |row| {
                let matched: i64 = row.get(0)?;
                let cardinality = if matched == 0 {
                    JoinCardinality::NoMatches
                } else {
                    match (row.get::<_, bool>(8)?, row.get::<_, bool>(9)?) {
                        (false, false) => JoinCardinality::OneToOne,
                        (true, false) => JoinCardinality::ManyToOne,
                        (false, true) => JoinCardinality::OneToMany,
                        (true, true) => JoinCardinality::ManyToMany,
                    }
                };
                Ok(JoinKeyAudit {
                    matched_layer_rows: matched,
                    unmatched_layer_rows: row.get(1)?,
                    unmatched_source_rows: row.get(2)?,
                    null_layer_keys: row.get(3)?,
                    null_source_keys: row.get(4)?,
                    unconvertible_source_keys: row.get(5)?,
                    duplicate_layer_keys: row.get(6)?,
                    duplicate_source_keys: row.get(7)?,
                    cardinality,
                    duplicate_source_examples: vec![],
                })
            })
        })?;
        if audit.duplicate_source_keys > 0 {
            audit.duplicate_source_examples = self.run(|conn| {
                let mut q=conn.prepare(&format!("{groups} SELECT left(CAST(k AS VARCHAR),256) FROM r WHERE k IS NOT NULL AND n>1 ORDER BY k LIMIT 8"))?;
                q.query_map([], |row| row.get(0))?.collect()
            })?;
        }
        Ok(audit)
    }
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
                self.execute_batch("LOAD excel;").map_err(|e| {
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
        if !valid_snapshot_name(table) {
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
        let audit = self.audit_join_keys(table, key, other_table, other_key)?;
        if audit.duplicate_source_keys > 0 {
            return Err(DataError::Other(format!(
                "the file key “{other_key}” has duplicate values after conversion to the layer key type; make the file key unique before joining"
            )));
        }
        Ok(JoinSummary {
            matched: audit.matched_layer_rows,
            unmatched_layer_rows: audit.unmatched_layer_rows,
            unmatched_other_rows: audit.unmatched_source_rows,
            unconvertible_keys: audit.unconvertible_source_keys,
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

#[cfg(test)]
mod tests {
    use super::*;
    fn database() -> Option<Database> {
        Database::open_in_memory()
            .map_err(|e| eprintln!("skipping: spatial unavailable ({e})"))
            .ok()
    }
    #[test]
    fn audit_explains_duplicate_null_unmatched_and_converted_keys_before_apply() {
        let Some(db) = database() else { return };
        db.execute_batch("CREATE TABLE districts(id BIGINT); INSERT INTO districts VALUES (1),(1),(2),(NULL); CREATE TABLE roster(code VARCHAR); INSERT INTO roster VALUES ('1'),('01'),('3'),('none'),(NULL)").unwrap();
        let audit = db
            .audit_join_keys("districts", "id", "roster", "code")
            .unwrap();
        assert_eq!(audit.matched_layer_rows, 2);
        assert_eq!(
            (audit.unmatched_layer_rows, audit.unmatched_source_rows),
            (2, 3)
        );
        assert_eq!(
            (
                audit.null_layer_keys,
                audit.null_source_keys,
                audit.unconvertible_source_keys
            ),
            (1, 1, 1)
        );
        assert_eq!(
            (audit.duplicate_layer_keys, audit.duplicate_source_keys),
            (1, 1)
        );
        assert_eq!(audit.duplicate_source_examples, ["1"]);
        assert_eq!(audit.cardinality, JoinCardinality::ManyToMany);
        assert!(
            db.join_summary("districts", "id", "roster", "code")
                .is_err()
        );
        db.execute_batch("DELETE FROM roster WHERE code='01'")
            .unwrap();
        assert_eq!(
            db.audit_join_keys("districts", "id", "roster", "code")
                .unwrap()
                .cardinality,
            JoinCardinality::ManyToOne
        );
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
