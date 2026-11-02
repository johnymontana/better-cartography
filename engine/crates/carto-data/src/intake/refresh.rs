//! Inspect physical, admitted worksheet data without evaluating project expressions.
use crate::{ColumnInfo, DataError, Database, quote_ident};
use carto_core::intake::is_intake_table;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct IntakeKeyChanges {
    pub added: u64,
    pub removed: u64,
    pub changed: u64,
    pub unchanged: u64,
    pub added_examples: Vec<String>,
    pub removed_examples: Vec<String>,
    pub changed_examples: Vec<String>,
}

struct Physical {
    table: String,
    columns: Vec<ColumnInfo>,
}
impl Physical {
    fn content(&self) -> String {
        let fields = self
            .columns
            .iter()
            .map(|c| {
                let field = quote_ident(&c.name);
                if crate::db::is_geometry_type(&c.data_type) {
                    format!("system.main.hex(system.main.ST_AsWKB({field}))")
                } else {
                    field
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        format!("system.main.sha256(CAST(system.main.json_array({fields}) AS VARCHAR))")
    }
    fn keyed(mut self, key: &str, names: &[String]) -> Result<String, DataError> {
        // GDAL may add storage-only row numbers. A reordered input row with the same
        // stable key and exactly the same selected values is still unchanged.
        let selected = names
            .iter()
            .map(|name| {
                self.columns
                    .iter()
                    .find(|col| &col.name == name)
                    .cloned()
                    .ok_or_else(|| {
                        DataError::Other(format!(
                            "Retained field {name} is missing from a refresh generation"
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.columns = selected;
        if !self
            .columns
            .iter()
            .any(|col| col.name == key && !crate::db::is_geometry_type(&col.data_type))
        {
            return Err(DataError::Other(format!(
                "Choose a retained scalar key field from both table revisions: {key}"
            )));
        }
        Ok(format!(
            "SELECT CAST({} AS VARCHAR) AS k, {} AS row_hash FROM {}",
            quote_ident(key),
            self.content(),
            self.table
        ))
    }
}
impl Database {
    fn intake_physical(&self, table: &str, key: &str) -> Result<Physical, DataError> {
        if !is_intake_table(table) {
            return Err(DataError::Other("Expected a saved intake table".into()));
        }
        let table = self.constraint_base_table(table, key)?.ok_or_else(|| {
            DataError::Other(
                "The saved intake table or key is missing, shadowed or computed".into(),
            )
        })?;
        let columns = self.run(|conn| {
            let mut stmt = conn.prepare(
                "SELECT name,type,dflt_value FROM system.main.pragma_table_info(?) ORDER BY cid",
            )?;
            let mut rows = stmt.query([&table])?;
            let mut columns = Vec::new();
            while let Some(row) = rows.next()? {
                let expression: Option<String> = row.get(2)?;
                if expression.is_some() {
                    return Err(duckdb::Error::InvalidQuery);
                }
                columns.push(ColumnInfo {
                    name: row.get(0)?,
                    data_type: row.get(1)?,
                });
            }
            Ok(columns)
        })?;
        Ok(Physical { table, columns })
    }

    /// Includes schema, geometry, and every physical value (including manual additions).
    pub fn intake_read_baseline(
        &self,
        table: &str,
        physical_field: &str,
    ) -> Result<String, DataError> {
        let physical = self.intake_physical(table, physical_field)?;
        let mut digest = Sha256::new();
        for column in &physical.columns {
            digest.update(column.name.as_bytes());
            digest.update([0]);
            digest.update(column.data_type.as_bytes());
            digest.update([0]);
        }
        let sql = format!(
            "SELECT {} AS d FROM {} ORDER BY d",
            physical.content(),
            physical.table
        );
        let mut query = self.conn().prepare(&sql)?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let hash: String = row.get(0)?;
            digest.update(hash.as_bytes());
        }
        Ok(format!("{:x}", digest.finalize()))
    }

    pub fn compare_intake_keys(
        &self,
        old: &str,
        new: &str,
        key: &str,
        old_columns: &[String],
        new_columns: &[String],
    ) -> Result<IntakeKeyChanges, DataError> {
        let a = self.intake_physical(old, key)?.keyed(key, old_columns)?;
        let b = self.intake_physical(new, key)?.keyed(key, new_columns)?;
        for sql in [&a, &b] {
            let invalid: bool = self.conn().query_row(&format!("SELECT EXISTS(SELECT 1 FROM ({sql}) GROUP BY k HAVING k IS NULL OR count(*) > 1)"), [], |r| r.get(0))?;
            if invalid {
                return Err(DataError::Other(format!(
                    "The refresh key {key} must be unique and non-NULL in each revision"
                )));
            }
        }
        let sql = format!(
            "WITH old_data AS ({a}), incoming AS ({b}) SELECT coalesce(o.k,n.k), CASE WHEN o.k IS NULL THEN 0 WHEN n.k IS NULL THEN 1 WHEN o.row_hash <> n.row_hash THEN 2 ELSE 3 END AS change FROM old_data o FULL OUTER JOIN incoming n ON o.k=n.k ORDER BY 1"
        );
        let mut query = self.conn().prepare(&sql)?;
        let mut rows = query.query([])?;
        let mut counts = [0_u64; 4];
        let mut examples = [Vec::new(), Vec::new(), Vec::new()];
        while let Some(row) = rows.next()? {
            let code: u8 = row.get(1)?;
            let i = usize::from(code);
            counts[i] += 1;
            if let Some(samples) = examples.get_mut(i)
                && samples.len() < 8
            {
                let key: String = row.get(0)?;
                samples.push(key.chars().take(128).collect());
            }
        }
        let [added_examples, removed_examples, changed_examples] = examples;
        let [added, removed, changed, unchanged] = counts;
        Ok(IntakeKeyChanges {
            added,
            removed,
            changed,
            unchanged,
            added_examples,
            removed_examples,
            changed_examples,
        })
    }
}
