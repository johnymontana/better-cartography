//! Extend #205 with read-only cardinality and refresh checks. The conversion
//! expressions are shared with the write so the preview sees cast collisions.
use super::*;
use crate::local::{FieldPolicy, LocalSelection};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheetMapping {
    pub key: String,
    pub other_key: String,
    pub prefix: String,
    pub selection: LocalSelection,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheetReview {
    pub incarnation: String,
    pub revision: u64,
    pub layer_id: String,
    pub mapping: SheetMapping,
    pub file_name: String,
    pub targets: Vec<String>,
    pub inferred: Vec<(String, FieldPolicy)>,
    pub warnings: Vec<String>,
    pub refresh: bool,
    pub changed_types: Vec<String>,
    pub diagnostics: SheetDiagnostics,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheetDiagnostics {
    pub matched: i64,
    pub unmatched_layer: i64,
    pub unmatched_sheet: i64,
    pub null_layer: i64,
    pub null_sheet: i64,
    pub duplicate_layer: i64,
    pub duplicate_sheet: i64,
    pub unconvertible: i64,
    pub added_keys: i64,
    pub removed_keys: i64,
    pub edited_rows: i64,
}

impl Database {
    pub fn sheet_policy(&self, name: &str) -> Result<Option<String>, DataError> {
        if !self.list_tables()?.iter().any(|t| t.name == name) {
            return Ok(None);
        }
        let t = quote_ident(name);
        let sql = format!("SELECT policy FROM {t} WHERE octet_length(encode(policy))<=1048576");
        if self.row_count(name)? != 1 {
            return Err(DataError::Other("Invalid saved join mapping".into()));
        }
        self.run(|c| c.query_row(&sql, [], |r| r.get(0))).map(Some)
    }
    pub fn set_sheet_policy(&self, name: &str, value: Option<&str>) -> Result<(), DataError> {
        if !name.starts_with("__carto_join_sheet_") {
            return Err(DataError::Other("Invalid mapping table".into()));
        }
        let t = quote_ident(name);
        if let Some(value) = value {
            if value.len() > 1048576 {
                return Err(DataError::Other("Join policy exceeds 1 MiB".into()));
            }
            self.execute_batch(&format!(
                "CREATE OR REPLACE TABLE {t} AS SELECT {} AS policy",
                quote_literal(value)
            ))
        } else {
            self.execute_batch(&format!("DROP TABLE {t}"))
        }
    }

    pub fn sheet_diagnostics(
        &self,
        table: &str,
        key: &str,
        other_table: &str,
        other_key: &str,
        prior: Option<&str>,
        columns: &[(String, String, String)],
    ) -> Result<SheetDiagnostics, DataError> {
        let (left, right, _) = self.join_keys(table, key, other_table, other_key)?;
        let layer = quote_ident(table);
        let sheet = quote_ident(other_table);
        let raw = format!("o.{}", quote_ident(other_key));
        let count = |query: String| self.run(|c| c.query_row(&query, [], |r| r.get::<_, i64>(0)));
        let groups = |table: &str, expr: &str| {
            count(format!(
                "SELECT count(*) FROM (SELECT {expr} FROM {table} WHERE {expr} IS NOT NULL GROUP BY 1 HAVING count(*)>1)"
            ))
        };
        let matched = count(format!(
            "SELECT count(*) FROM {layer} t WHERE EXISTS(SELECT 1 FROM {sheet} o WHERE {left}={right})"
        ))?;
        let mut out = SheetDiagnostics {
            matched,
            unmatched_layer: self.row_count(table)? - matched,
            unmatched_sheet: count(format!(
                "SELECT count(*) FROM {sheet} o WHERE NOT EXISTS(SELECT 1 FROM {layer} t WHERE {left}={right})"
            ))?,
            null_layer: count(format!(
                "SELECT count(*) FROM {layer} t WHERE {left} IS NULL"
            ))?,
            null_sheet: count(format!(
                "SELECT count(*) FROM {sheet} o WHERE {raw} IS NULL"
            ))?,
            unconvertible: count(format!(
                "SELECT count(*) FROM {sheet} o WHERE {raw} IS NOT NULL AND {right} IS NULL"
            ))?,
            duplicate_layer: groups(&format!("{layer} t"), &left)?,
            duplicate_sheet: groups(&format!("{sheet} o"), &right)?,
            ..Default::default()
        };
        if let Some(previous) = prior {
            let old = quote_ident(previous);
            let diff = |a: &str, b: &str| {
                count(format!(
                    "SELECT count(*) FROM (SELECT {right} FROM {a} o WHERE {right} IS NOT NULL EXCEPT SELECT {right} FROM {b} o WHERE {right} IS NOT NULL)"
                ))
            };
            out.added_keys = diff(&sheet, &old)?;
            out.removed_keys = diff(&old, &sheet)?;
            let changes = columns
                .iter()
                .map(|(source, dest, _)| {
                    format!(
                        "t.{} IS DISTINCT FROM o.{}",
                        quote_ident(dest),
                        quote_ident(source)
                    )
                })
                .collect::<Vec<_>>()
                .join(" OR ");
            out.edited_rows = count(format!(
                "SELECT count(*) FROM {layer} t LEFT JOIN {old} o ON {left}={right} WHERE {changes}"
            ))?;
        }
        Ok(out)
    }
}
