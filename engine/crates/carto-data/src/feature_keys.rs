//! Feature keys to `rowid`s (#876): which rows of a table a set of
//! feature-override keys names, read in one query. Shared by the scene
//! builder, which draws the overrides, and the session, which refuses a
//! key that names no row or several.

use crate::{DataError, Database, quote_ident, quote_literal};

fn filter(key_column: Option<&str>, keys: &[&str]) -> Option<(String, String)> {
    let (key, values): (String, Vec<String>) = match key_column {
        Some(c) => (
            format!("CAST({} AS VARCHAR)", quote_ident(c)),
            keys.iter().map(|k| quote_literal(k)).collect(),
        ),
        None => (
            "rowid".into(),
            keys.iter()
                .filter_map(|k| k.parse::<i64>().ok())
                .map(|k| k.to_string())
                .collect(),
        ),
    };
    (!values.is_empty()).then(|| (key, values.join(", ")))
}

impl Database {
    /// Count matches and retain only the first rowid per supplied key. Even
    /// a source with millions of duplicates returns one aggregate per key.
    pub fn feature_key_counts(
        &self,
        table: &str,
        key_column: Option<&str>,
        keys: &[&str],
    ) -> Result<Vec<(String, i64, u64)>, DataError> {
        // Bound the SQL literals and the returned strings, ids, maps and
        // diagnostics before allocating. Project keys are already validated.
        self.admit_feature_keys(
            keys.len(),
            carto_core::feature_override::MAX_KEY_BYTES * 12 + 256,
        )?;
        let Some((key, list)) = filter(key_column, keys) else {
            return Ok(vec![]);
        };
        let sql = format!(
            "SELECT CAST({key} AS VARCHAR), min(rowid), count(*) FROM {} WHERE {key} IN ({list}) GROUP BY 1 ORDER BY 1",
            quote_ident(table)
        );
        self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        })
    }

    /// At most one small, bounded chunk of *drawn* features. An oversized
    /// source key cannot match a stored key, so never copy it in full.
    pub fn visible_feature_keys(
        &self,
        table: &str,
        column: &str,
        ids: &[i64],
    ) -> Result<Vec<(String, i64)>, DataError> {
        if ids.len() > 128 {
            return Err(DataError::Other(
                "feature key lookup exceeds 128 rows".into(),
            ));
        }
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let max = carto_core::feature_override::MAX_KEY_BYTES;
        // A UTF-8 scalar occupies up to four bytes. Include the returned
        // strings, row buffers, lookup construction and appearance map growth.
        self.admit_feature_keys(ids.len(), (max + 1) * 4 + 256)?;
        let list: Vec<_> = ids.iter().map(i64::to_string).collect();
        let c = quote_ident(column);
        let sql = format!(
            "SELECT left(CAST({c} AS VARCHAR), {}), rowid FROM {} WHERE rowid IN ({}) AND {c} IS NOT NULL",
            max + 1,
            quote_ident(table),
            list.join(",")
        );
        self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// Legacy full row listing. One-row inspection and rendering use bounded
    /// key counts or visible chunks instead.
    pub fn rowids_for_keys(
        &self,
        table: &str,
        key_column: Option<&str>,
        keys: &[&str],
    ) -> Result<Vec<(String, i64)>, DataError> {
        let Some((key, list)) = filter(key_column, keys) else {
            return Ok(vec![]);
        };
        let sql = format!(
            "SELECT CAST({key} AS VARCHAR), rowid FROM {} WHERE {key} IN ({list}) ORDER BY rowid",
            quote_ident(table)
        );
        self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editable_source_digest_excludes_large_collection_and_z_replacements() {
        let db = Database::open_in_memory().unwrap();
        let digest = crate::style_query::editable_geometry_hash("g");
        let rows = db.query_json(&format!("SELECT {digest} AS digest FROM (SELECT unnest([ST_Point(1,2), ST_GeomFromText('POINT Z (1 2 3)'),ST_GeomFromText('GEOMETRYCOLLECTION (POINT (1 2))'), ST_MakeLine(list_transform(range(20000), i -> ST_Point(i,0)))]) AS g)")).unwrap();
        let values: Vec<serde_json::Value> = rows
            .iter()
            .map(|v| serde_json::from_str(v).unwrap())
            .collect();
        assert_eq!(values[0]["digest"].as_str().unwrap().len(), 64);
        assert!(values[1..].iter().all(|v| v["digest"].is_null()));
    }

    #[test]
    fn keys_name_rows_by_column_or_rowid() {
        let db = Database::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE t (id VARCHAR, n INTEGER); \
             INSERT INTO t VALUES ('a', 1), ('b', 2), ('b', 3), ('it''s', 4);",
        )
        .unwrap();
        let got = db
            .rowids_for_keys("t", Some("id"), &["a", "b", "it's", "zzz"])
            .unwrap();
        assert_eq!(
            got,
            [
                ("a".to_string(), 0),
                ("b".to_string(), 1),
                ("b".to_string(), 2),
                ("it's".to_string(), 3)
            ]
        );
        assert_eq!(
            db.rowids_for_keys("t", Some("n"), &["3"]).unwrap(),
            [("3".to_string(), 2)]
        );
        assert_eq!(
            db.rowids_for_keys("t", None, &["1", "x", "99"]).unwrap(),
            [("1".to_string(), 1)]
        );
        assert!(db.rowids_for_keys("t", None, &["x"]).unwrap().is_empty());
        assert!(db.rowids_for_keys("t", Some("missing"), &["a"]).is_err());
    }
}
