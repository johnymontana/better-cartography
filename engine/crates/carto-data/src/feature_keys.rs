//! Feature keys to `rowid`s (#876): which rows of a table a set of
//! feature-override keys names, read in one query. Shared by the scene
//! builder, which draws the overrides, and the session, which refuses a
//! key that names no row or several.

use crate::{DataError, Database, quote_ident, quote_literal};

impl Database {
    /// The `(key, rowid)` of every row of `table` whose key is one of
    /// `keys`: the value of `key_column` cast to text, or, with
    /// `key_column` `None`, the `rowid` itself (a key that is not an
    /// integer then names no row). A key may name several rows, or none;
    /// rows come in `rowid` order. No query runs for no keys.
    pub fn rowids_for_keys(
        &self,
        table: &str,
        key_column: Option<&str>,
        keys: &[&str],
    ) -> Result<Vec<(String, i64)>, DataError> {
        let list: Vec<String> = match key_column {
            Some(_) => keys.iter().map(|k| quote_literal(k)).collect(),
            None => keys
                .iter()
                .filter_map(|k| k.parse::<i64>().ok())
                .map(|k| k.to_string())
                .collect(),
        };
        if list.is_empty() {
            return Ok(Vec::new());
        }
        let key = match key_column {
            Some(column) => format!("CAST({} AS VARCHAR)", quote_ident(column)),
            None => "rowid".to_string(),
        };
        let sql = format!(
            "SELECT CAST({key} AS VARCHAR), rowid FROM {} WHERE {key} IN ({}) ORDER BY rowid",
            quote_ident(table),
            list.join(", ")
        );
        self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            rows.collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
