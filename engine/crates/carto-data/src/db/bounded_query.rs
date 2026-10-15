//! Bounded external query replies (#605). DuckDB query execution and sorting
//! retain their own memory budget; these limits bound result transfer/retention.
use super::*;
use duckdb::arrow::array::{Array, StringArray};
use serde::Serialize;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{collections::BTreeSet, fmt, io};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct QueryResultLimits {
    pub rows: usize,
    /// UTF-8 JSON bytes of the retained rows array, including commas/brackets.
    pub result_bytes: usize,
    pub row_bytes: usize,
    /// Encoded JSON bytes per scalar or object key, including escaping/quotes.
    pub value_bytes: usize,
    /// Every scalar/container value and object key counts, including nested ones.
    pub cells: usize,
    pub columns: usize,
    pub depth: usize,
    /// Maximum table names admitted for the existing SQL read allow-list.
    pub tables: usize,
}

pub const DATABASE_QUERY_LIMITS: QueryResultLimits = QueryResultLimits {
    rows: 1000,
    result_bytes: 256 * 1024,
    row_bytes: 32 * 1024,
    value_bytes: 8 * 1024,
    cells: 16 * 1024,
    columns: 64,
    depth: 16,
    tables: 4096,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryTruncation {
    Rows,
    ResultBytes,
    RowBytes,
    ValueBytes,
    Cells,
    Columns,
    Depth,
    /// The existing JSON result transport cannot preserve this integer exactly.
    IntegerPrecision,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoundedQueryResult {
    pub rows: Vec<Value>,
    pub returned_rows: usize,
    pub truncated: bool,
    pub truncation_reason: Option<QueryTruncation>,
    pub limits: QueryResultLimits,
    /// Encoded retained rows array only, not the metadata/enclosing invoke reply.
    pub result_bytes: usize,
}

impl BoundedQueryResult {
    fn empty() -> Self {
        Self {
            rows: Vec::new(),
            returned_rows: 0,
            truncated: false,
            truncation_reason: None,
            limits: DATABASE_QUERY_LIMITS,
            result_bytes: 2,
        }
    }

    fn truncate(&mut self, reason: QueryTruncation) {
        self.truncated = true;
        self.truncation_reason = Some(reason);
    }
}

fn invalid(message: impl fmt::Display) -> DataError {
    DataError::Other(format!("could not decode bounded query result: {message}"))
}

/// Count JSON encoding without allocating an encoded copy of a cell/row.
struct EncodedBytes(usize);
impl io::Write for EncodedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .ok_or_else(|| io::Error::other("query result byte count overflow"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encoded_bytes(value: &impl Serialize) -> Result<usize, DataError> {
    let mut count = EncodedBytes(0);
    serde_json::to_writer(&mut count, value).map_err(invalid)?;
    Ok(count.0)
}

struct Inspection {
    cells: usize,
    reason: Option<QueryTruncation>,
}
impl Inspection {
    fn check<E: de::Error>(&mut self, condition: bool, reason: QueryTruncation) -> Result<(), E> {
        if condition {
            return Ok(());
        }
        self.reason = Some(reason);
        Err(E::custom("bounded query result limit"))
    }
    fn cell<E: de::Error>(&mut self) -> Result<(), E> {
        self.cells += 1;
        self.check(
            self.cells <= DATABASE_QUERY_LIMITS.cells,
            QueryTruncation::Cells,
        )
    }
    fn scalar<E: de::Error>(&mut self, value: &impl Serialize) -> Result<(), E> {
        let bytes = encoded_bytes(value).map_err(E::custom)?;
        self.check(
            bytes <= DATABASE_QUERY_LIMITS.value_bytes,
            QueryTruncation::ValueBytes,
        )
    }
}

struct Shape<'a> {
    inspection: &'a mut Inspection,
    depth: usize,
}
impl<'de> DeserializeSeed<'de> for Shape<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        self.inspection.cell()?;
        self.inspection.check(
            self.depth <= DATABASE_QUERY_LIMITS.depth,
            QueryTruncation::Depth,
        )?;
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Shape<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a bounded query JSON value")
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<(), E> {
        self.inspection.scalar(&value)
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<(), E> {
        self.inspection.scalar(&value)
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<(), E> {
        self.inspection.scalar(&value)
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<(), E> {
        self.inspection.scalar(&value)
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<(), E> {
        self.inspection.scalar(&value)
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut sequence: S) -> Result<(), S::Error> {
        while sequence
            .next_element_seed(Shape {
                inspection: &mut *self.inspection,
                depth: self.depth + 1,
            })?
            .is_some()
        {}
        Ok(())
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        // The row byte cap bounds parser scratch and these bounded key copies;
        // duplicates must fail, rather than silently drop a cell during DOM conversion.
        let mut keys = BTreeSet::new();
        let mut columns = 0;
        while let Some(key) = map.next_key_seed(Key(&mut *self.inspection))? {
            columns += 1;
            if self.depth == 0 {
                self.inspection.check(
                    columns <= DATABASE_QUERY_LIMITS.columns,
                    QueryTruncation::Columns,
                )?;
            }
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate query object key"));
            }
            map.next_value_seed(Shape {
                inspection: &mut *self.inspection,
                depth: self.depth + 1,
            })?;
        }
        Ok(())
    }
}
struct Key<'a>(&'a mut Inspection);
impl<'de> DeserializeSeed<'de> for Key<'_> {
    type Value = String;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<String, D::Error> {
        deserializer.deserialize_str(self)
    }
}
impl<'de> Visitor<'de> for Key<'_> {
    type Value = String;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a bounded query column/key name")
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<String, E> {
        self.0.cell()?;
        self.0.scalar(&value)?;
        Ok(value.to_owned())
    }
}

/// Integers outside serde_json's exact i64/u64 representation must not silently
/// become rounded floats. Scan borrowed tokens; no alternate SQL/JSON parser is used.
fn exact_integers(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    index += 2;
                } else if bytes[index] == b'"' {
                    index += 1;
                    break;
                } else {
                    index += 1;
                }
            }
        } else if bytes[index].is_ascii_digit() || bytes[index] == b'-' {
            let start = index;
            while index < bytes.len()
                && matches!(bytes[index], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
            {
                index += 1;
            }
            let number = &text[start..index];
            if !number.contains(['.', 'e', 'E'])
                && number.parse::<i64>().is_err()
                && number.parse::<u64>().is_err()
            {
                return false;
            }
        } else {
            index += 1;
        }
    }
    true
}

fn admit_row(
    text: &str,
    cells: &mut usize,
    result: &mut BoundedQueryResult,
) -> Result<bool, DataError> {
    if text.len() > DATABASE_QUERY_LIMITS.row_bytes {
        result.truncate(QueryTruncation::RowBytes);
        return Ok(false);
    }
    let mut inspection = Inspection {
        cells: *cells,
        reason: None,
    };
    let mut deserializer = serde_json::Deserializer::from_str(text);
    if let Err(error) = (Shape {
        inspection: &mut inspection,
        depth: 0,
    })
    .deserialize(&mut deserializer)
    {
        if let Some(reason) = inspection.reason {
            result.truncate(reason);
            return Ok(false);
        }
        return Err(invalid(error));
    }
    deserializer.end().map_err(invalid)?;
    if !exact_integers(text) {
        result.truncate(QueryTruncation::IntegerPrecision);
        return Ok(false);
    }
    // Only admitted values reach the owning DOM conversion. Scratch for one
    // encoded row is bounded above independently of retained result storage.
    let row: Value = serde_json::from_str(text).map_err(invalid)?;
    if !row.is_object() {
        return Err(invalid("query row is not an object"));
    }
    let row_bytes = encoded_bytes(&row)?;
    let bytes = result.result_bytes + row_bytes + usize::from(!result.rows.is_empty());
    if bytes > DATABASE_QUERY_LIMITS.result_bytes {
        result.truncate(QueryTruncation::ResultBytes);
        return Ok(false);
    }
    result.rows.push(row);
    result.returned_rows = result.rows.len();
    result.result_bytes = bytes;
    *cells = inspection.cells;
    Ok(true)
}

fn borrowed_text(values: &StringArray, index: usize, limit: usize) -> Result<&str, DataError> {
    let offsets = values.value_offsets();
    let start = usize::try_from(offsets[index]).map_err(invalid)?;
    let end = usize::try_from(offsets[index + 1]).map_err(invalid)?;
    if end < start || end - start > limit {
        return Err(invalid("native text offsets exceed transfer bound"));
    }
    let bytes = values
        .value_data()
        .get(start..end)
        .ok_or_else(|| invalid("invalid native text offset"))?;
    std::str::from_utf8(bytes).map_err(invalid)
}

impl Database {
    fn bounded_query_tables(&self) -> Result<Vec<String>, DataError> {
        // Bound the allow-list inventory as well: no metadata String is copied
        // before its native byte length is admitted.
        let max_tables = DATABASE_QUERY_LIMITS.tables;
        let result = (|| {
            let mut statement = self.conn.prepare(&format!("SELECT CASE WHEN strlen(table_name) <= {} THEN table_name ELSE NULL END AS table_name FROM duckdb_tables() WHERE NOT internal AND database_name = current_database() LIMIT {}", DATABASE_QUERY_LIMITS.value_bytes, max_tables + 1))?;
            drop(statement.stream_arrow([])?);
            let mut names = Vec::new();
            while let Some(batch) = statement.step()? {
                let values = batch
                    .column(0)
                    .as_any()
                    .downcast_ref::<StringArray>()
                    .ok_or_else(|| invalid("unexpected table-name carrier"))?;
                if values.len() > max_tables + 1
                    || values.value_data().len()
                        > (max_tables + 1) * DATABASE_QUERY_LIMITS.value_bytes
                {
                    return Err(invalid("table inventory exceeds metadata bound"));
                }
                for index in 0..values.len() {
                    if names.len() == max_tables || values.is_null(index) {
                        return Err(invalid("table inventory exceeds metadata bound"));
                    }
                    let length = usize::try_from(values.value_length(index)).map_err(invalid)?;
                    if length > DATABASE_QUERY_LIMITS.value_bytes {
                        return Err(invalid("table name exceeds metadata bound"));
                    }
                    names.push(
                        borrowed_text(values, index, DATABASE_QUERY_LIMITS.value_bytes)?.to_owned(),
                    );
                }
            }
            Ok(names)
        })();
        if result.is_err() {
            self.recover();
        }
        result
    }

    /// A bounded faithful prefix for external callers. No full result collection
    /// occurs before admission; the internal unrestricted query API is unchanged.
    pub fn query_json_bounded(&self, sql: &str) -> Result<BoundedQueryResult, DataError> {
        self.query_json_bounded_classified(sql)
            .map_err(QueryJsonError::into_inner)
    }

    /// The bounded query with the same trusted input/runtime error distinction
    /// as [`Self::query_json_classified`]. Result decoding/admission failures are
    /// operational failures, never SQL input refusals or truncated successes.
    pub fn query_json_bounded_classified(
        &self,
        sql: &str,
    ) -> Result<BoundedQueryResult, QueryJsonError> {
        let inner = sql.trim().trim_end_matches(';');
        // Native strlen is byte length in the pinned DuckDB. Oversized encoded
        // rows become a NULL sentinel before any Arrow payload transfer/copy.
        let wrapped = format!(
            "SELECT CASE WHEN strlen(encoded) <= {} THEN encoded ELSE NULL END AS row_json FROM (SELECT CAST(to_json(q) AS VARCHAR) AS encoded FROM ({inner}) q LIMIT {}) bounded",
            DATABASE_QUERY_LIMITS.row_bytes,
            DATABASE_QUERY_LIMITS.rows + 1
        );
        let tables = self
            .bounded_query_tables()
            .map_err(QueryJsonError::Failed)?;
        one_select(
            self.parser().map_err(QueryJsonError::Failed)?,
            &wrapped,
            0,
            &tables.iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .map_err(QueryJsonError::guard)?;
        let result = (|| {
            let mut statement = self
                .conn
                .prepare(&wrapped)
                .map_err(QueryJsonError::prepare)?;
            let fetched: Result<BoundedQueryResult, DataError> = (|| {
                // ArrowStream's Iterator panics on late fetch errors; use the established
                // fallible streaming initialization/step pattern instead.
                drop(statement.stream_arrow([])?);
                let mut result = BoundedQueryResult::empty();
                let mut cells = 0;
                while let Some(batch) = statement.step()? {
                    if batch.num_columns() != 1 {
                        return Err(invalid("unexpected query batch shape"));
                    }
                    let values = batch
                        .column(0)
                        .as_any()
                        .downcast_ref::<StringArray>()
                        .ok_or_else(|| invalid("unexpected query JSON carrier"))?;
                    let max_batch =
                        (DATABASE_QUERY_LIMITS.rows + 1) * DATABASE_QUERY_LIMITS.row_bytes;
                    if values.len() > DATABASE_QUERY_LIMITS.rows + 1
                        || values.value_data().len() > max_batch
                    {
                        return Err(invalid("query batch exceeded native transfer bounds"));
                    }
                    for index in 0..values.len() {
                        if result.rows.len() == DATABASE_QUERY_LIMITS.rows {
                            result.truncate(QueryTruncation::Rows);
                            return Ok(result);
                        }
                        if values.is_null(index) {
                            result.truncate(QueryTruncation::RowBytes);
                            return Ok(result);
                        }
                        let length =
                            usize::try_from(values.value_length(index)).map_err(invalid)?;
                        if length > DATABASE_QUERY_LIMITS.row_bytes {
                            return Err(invalid("native query row exceeded transfer bound"));
                        }
                        if !admit_row(
                            borrowed_text(values, index, DATABASE_QUERY_LIMITS.row_bytes)?,
                            &mut cells,
                            &mut result,
                        )? {
                            return Ok(result);
                        }
                    }
                }
                Ok(result)
            })();
            fetched.map_err(QueryJsonError::Failed)
        })();
        if result.is_err() {
            self.recover();
        }
        result
    }
}

#[cfg(test)]
mod tests;
