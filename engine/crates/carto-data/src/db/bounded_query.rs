//! Bounded external query replies (#605). DuckDB query execution and sorting
//! retain their own memory budget; these limits bound result transfer/retention.
use super::*;
use duckdb::arrow::array::{Array, StringArray};
use serde::Serialize;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Number, Value, value::RawValue};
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
    /// The existing JSON value transport would change this numeric value.
    NumericPrecision,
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
    numeric_precision_lost: bool,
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
        // Borrow a syntactically validated value before any numeric conversion.
        // RawValue's number scanner accepts valid numbers of arbitrary magnitude;
        // it cannot turn a huge valid BIGNUM into a JSON range/decoding failure.
        let raw: &'de RawValue = serde::Deserialize::deserialize(deserializer)?;
        let text = raw.get();
        if self.depth == 0 && !text.starts_with('{') {
            return Err(de::Error::custom("query row is not an object"));
        }
        self.inspection.cell()?;
        self.inspection.check(
            self.depth <= DATABASE_QUERY_LIMITS.depth,
            QueryTruncation::Depth,
        )?;
        if matches!(text.as_bytes()[0], b'-' | b'0'..=b'9') {
            self.inspection.check(
                text.len() <= DATABASE_QUERY_LIMITS.value_bytes,
                QueryTruncation::ValueBytes,
            )?;
            if !numeric_roundtrip_is_exact(text) {
                // Continue shape/string/key validation: a later malformed value
                // or duplicate key must fail rather than look like truncation.
                self.inspection.numeric_precision_lost = true;
            }
            return Ok(());
        }
        let mut decoder = serde_json::Deserializer::from_str(text);
        match text.as_bytes()[0] {
            b'{' => de::Deserializer::deserialize_map(&mut decoder, self),
            b'[' => de::Deserializer::deserialize_seq(&mut decoder, self),
            _ => de::Deserializer::deserialize_any(&mut decoder, self),
        }
        .map_err(de::Error::custom)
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

/// Exact decimal identity of a validated numeric lexeme: sign, significant
/// digits (borrowing the original mantissa), and a power of ten. This does no
/// floating conversion or coefficient allocation. Dot/zero/exponent formatting
/// differences do not change identity; signed zero keeps its sign.
struct DecimalIdentity<'a> {
    negative: bool,
    significant: &'a str,
    exponent: i64,
}

impl<'a> DecimalIdentity<'a> {
    fn of(text: &'a str) -> Option<Self> {
        let negative = text.starts_with('-');
        let unsigned = text.strip_prefix('-').unwrap_or(text);
        let (mantissa, explicit_exponent) = unsigned
            .split_once(['e', 'E'])
            .map_or((unsigned, None), |(mantissa, exponent)| {
                (mantissa, Some(exponent))
            });
        let first = mantissa
            .bytes()
            .position(|byte| matches!(byte, b'1'..=b'9'));
        let Some(first) = first else {
            return Some(Self {
                negative,
                significant: "",
                exponent: 0,
            });
        };
        let last = mantissa
            .bytes()
            .rposition(|byte| matches!(byte, b'1'..=b'9'))?;
        let fractional = mantissa
            .split_once('.')
            .map_or(0, |(_, digits)| digits.len());
        let trailing = mantissa[last + 1..]
            .bytes()
            .filter(u8::is_ascii_digit)
            .count();
        let exponent = explicit_exponent
            .map_or(Some(0), |value| value.parse::<i64>().ok())?
            .checked_sub(i64::try_from(fractional).ok()?)?
            .checked_add(i64::try_from(trailing).ok()?)?;
        Some(Self {
            negative,
            significant: &mantissa[first..=last],
            exponent,
        })
    }

    fn same_value(&self, other: &DecimalIdentity<'_>) -> bool {
        self.negative == other.negative
            && self.exponent == other.exponent
            && self
                .significant
                .bytes()
                .filter(|byte| *byte != b'.')
                .eq(other.significant.bytes().filter(|byte| *byte != b'.'))
    }
}

/// Compare two numeric strings returned or accepted by the SQL type conversion. The
/// SQL parser also accepts non-decimal forms; those require the literal canonical spelling.
pub(crate) fn same_decimal_value(input: &str, stored: &str) -> bool {
    let decimal = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'))
            && s.bytes().any(|b| b.is_ascii_digit())
    };
    if !decimal(input) || !decimal(stored) {
        return false;
    }
    let input = input.strip_prefix('+').unwrap_or(input);
    matches!((DecimalIdentity::of(input), DecimalIdentity::of(stored)), (Some(a), Some(b)) if a.same_value(&b))
}

/// A checked candidate conversion is admitted only if its serialized decimal
/// value exactly equals the borrowed source lexeme and the existing Swift JSON
/// carrier can preserve it. That carrier decodes Int64 before Double: unsigned
/// integers above Int64::MAX and negative zero therefore refuse conservatively.
/// Overflow/underflow and decimal rounding are precision omissions, not
/// malformed-JSON failures. The caller checks the borrowed scalar byte cap first.
fn numeric_roundtrip_is_exact(text: &str) -> bool {
    let Some(original) = DecimalIdentity::of(text) else {
        return false;
    };
    if original.negative && original.significant.is_empty() {
        // Swift's Int64-first decoder turns native -0.0 into integer 0.
        return false;
    }
    let Ok(candidate) = serde_json::from_str::<Number>(text) else {
        return false;
    };
    if candidate
        .as_u64()
        .is_some_and(|value| value > i64::MAX as u64)
    {
        // A Rust u64 is exact here, but Swift would fall back to Double.
        return false;
    }
    let encoded = candidate.to_string();
    let Some(returned) = DecimalIdentity::of(&encoded) else {
        return false;
    };
    original.same_value(&returned)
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
        numeric_precision_lost: false,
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
    if inspection.numeric_precision_lost {
        result.truncate(QueryTruncation::NumericPrecision);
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

/// One dedicated read-only connection. Fields drop in declaration order: join
/// the watcher before closing the native connection, including initialization
/// failure. Consuming query() prevents cancelled connections from being reused.
pub struct CancellableDatabaseRead {
    _interrupt: crate::interrupt_guard::InterruptGuard,
    database: Database,
    control: carto_terrain::TerrainReadControl,
}
struct InitializingRead {
    interrupt: crate::interrupt_guard::InterruptGuard,
    connection: Connection,
}
impl CancellableDatabaseRead {
    pub fn open(
        path: &Path,
        control: &carto_terrain::TerrainReadControl,
    ) -> Result<Self, DataError> {
        let check = || {
            control
                .check_cancelled()
                .map_err(|error| DataError::Other(error.to_string()))
        };
        check()?;
        let connection = Database::read_only_connection(path)?;
        check()?;
        let interrupt = crate::interrupt_guard::InterruptGuard::new(
            &connection,
            Arc::clone(control.cancellation_token()),
            "external-query-cancel",
        )
        .map_err(|error| {
            DataError::Other(format!(
                "could not start external query cancellation: {error}"
            ))
        })?;
        let owned = InitializingRead {
            interrupt,
            connection,
        };
        let catalog = ProjectCatalog::capture(&owned.connection)?;
        Database::initialize_connection(&owned.connection)?;
        check()?;
        let InitializingRead {
            interrupt,
            connection,
        } = owned;
        Ok(Self {
            _interrupt: interrupt,
            database: Database::initialized(
                connection,
                DATABASES_OPENED.fetch_add(1, Ordering::Relaxed) + 1,
                catalog,
            ),
            control: control.clone(),
        })
    }
    pub fn database(&self) -> &Database {
        &self.database
    }
    pub fn query(self, sql: &str) -> Result<BoundedQueryResult, QueryJsonError> {
        self.control
            .check_cancelled()
            .map_err(|error| QueryJsonError::Failed(DataError::Other(error.to_string())))?;
        // The dedicated connection closes after this returns, without running
        // recovery SQL under a cancelled watcher or exposing it to another caller.
        self.database.query_json_bounded_inner(sql)
    }
}

impl Database {
    fn bounded_query_tables(&self) -> Result<Vec<String>, DataError> {
        // Bound the allow-list inventory as well: no metadata String is copied
        // before its native byte length is admitted.
        let max_tables = DATABASE_QUERY_LIMITS.tables;
        (|| {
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
        })()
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
        let result = self.query_json_bounded_inner(sql);
        if result.is_err() {
            self.recover();
        }
        result
    }

    fn query_json_bounded_inner(&self, sql: &str) -> Result<BoundedQueryResult, QueryJsonError> {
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
        (|| {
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
        })()
    }
}

#[cfg(test)]
mod tests;
