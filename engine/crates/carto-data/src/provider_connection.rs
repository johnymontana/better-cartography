//! Local processing of catalog GeoParquet (#340, #1143).
//!
//! The acquisition runner validates and budgets every HTTP range. DuckDB
//! receives only private staging paths. Its separate in-memory instance
//! loads spatial, disables extension autoloading, and permits file access
//! only inside that directory. A sparse part initially contains just its
//! metadata. After selection, the runner writes the approved row groups at
//! their original offsets. The file cache is off across this transition.
//!
//! The bundle still ships signed httpfs. Only the isolated extension probe
//! in [`for_test`] loads it, with no staged file access.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use duckdb::Connection;

use crate::interrupt_guard::InterruptGuard;
use crate::{ColumnInfo, DataError, quote_ident, quote_literal};

/// One Parquet file's footer, as DuckDB's `parquet_metadata()` and
/// `parquet_kv_metadata()` read it.
#[derive(Debug, Clone, PartialEq)]
pub struct ParquetFooter {
    pub num_rows: u64,
    /// Leaf column paths, dotted (`bbox.xmin`), in schema order.
    pub columns: Vec<String>,
    /// The GeoParquet `geo` key-value metadata, parsed; `None` when absent.
    pub geo: Option<serde_json::Value>,
    pub row_groups: Vec<ParquetRowGroup>,
}

/// One row group: its rows, its byte span and the bbox covering statistics.
#[derive(Debug, Clone, PartialEq)]
pub struct ParquetRowGroup {
    pub index: u32,
    pub rows: u64,
    /// The first byte of its column chunks (dictionary or data page).
    pub offset: u64,
    /// From `offset` to the end of its last column chunk, as declared.
    pub bytes: u64,
    /// Original byte interval of each leaf, in footer schema order.
    pub chunks: Vec<std::ops::Range<u64>>,
    /// `None` when any of the four `bbox.*` leaves lacks statistics.
    pub bbox: Option<RowGroupBbox>,
}

/// The extremes of a row group's `bbox` covering column: the smallest
/// `xmin` and `ymin`, the largest `xmax` and `ymax`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowGroupBbox {
    pub xmin_min: f64,
    pub xmax_max: f64,
    pub ymin_min: f64,
    pub ymax_max: f64,
}

impl RowGroupBbox {
    /// Whether a row in this group can have a bbox intersecting
    /// `[west, south, east, north]`, compared as the FLOAT bounds
    /// [`bbox_predicate`] sends, so the footer's choice and DuckDB's
    /// pruning agree.
    pub fn intersects(&self, bounds: [f64; 4]) -> bool {
        let [west, south, east, north] = float_bounds(bounds);
        self.xmin_min <= f64::from(east)
            && self.xmax_max >= f64::from(west)
            && self.ymin_min <= f64::from(north)
            && self.ymax_max >= f64::from(south)
    }
}

/// `[west, south, east, north]` as FLOAT, widened outwards so a row whose
/// FLOAT bbox touches the f64 area is never lost to rounding.
fn float_bounds([west, south, east, north]: [f64; 4]) -> [f32; 4] {
    let down = |v: f64| {
        let f = v as f32;
        if f64::from(f) > v { f.next_down() } else { f }
    };
    let up = |v: f64| {
        let f = v as f32;
        if f64::from(f) < v { f.next_up() } else { f }
    };
    [down(west), down(south), up(east), up(north)]
}

/// The row filter on an Overture-style `bbox` covering column that keeps
/// rows whose bbox intersects `[west, south, east, north]` (lon/lat). The
/// bounds are FLOAT literals, as the column is, so DuckDB prunes row groups
/// on all four leaves' statistics.
pub fn bbox_predicate(bounds: [f64; 4]) -> Result<String, DataError> {
    if bounds.iter().any(|v| !v.is_finite()) || bounds[0] > bounds[2] || bounds[1] > bounds[3] {
        return Err(DataError::Other(format!("invalid area bounds {bounds:?}")));
    }
    let [west, south, east, north] = float_bounds(bounds);
    Ok(format!(
        "bbox.xmin <= CAST({east:?} AS FLOAT) AND bbox.xmax >= CAST({west:?} AS FLOAT) \
         AND bbox.ymin <= CAST({north:?} AS FLOAT) AND bbox.ymax >= CAST({south:?} AS FLOAT)"
    ))
}

/// The isolated provider connection. See the module documentation.
pub struct ProviderConnection {
    // Dropped first: the watcher joins before the connection closes.
    _interrupt: InterruptGuard,
    cancel: Arc<AtomicBool>,
    conn: Connection,
    staging: Option<PathBuf>,
}

impl std::fmt::Debug for ProviderConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConnection").finish_non_exhaustive()
    }
}

/// Set to `1` to make tests that need httpfs fail, rather than skip, where
/// it cannot be loaded.
pub const REQUIRE_HTTPFS: &str = "CARTO_REQUIRE_HTTPFS";

/// A provider connection for the test `name`, or `None` (reported as
/// skipped on stderr) where httpfs cannot be loaded. With
/// `CARTO_REQUIRE_HTTPFS=1` a missing httpfs fails the test instead, so a
/// skip is never counted as a pass where the extension is expected.
#[doc(hidden)]
pub fn for_test(name: &str, cancel: Arc<AtomicBool>) -> Option<ProviderConnection> {
    match ProviderConnection::build(cancel, None) {
        Ok(c) => Some(c),
        Err(e) => {
            if std::env::var_os(REQUIRE_HTTPFS).is_some_and(|v| v == "1") {
                panic!("{name}: DuckDB httpfs is not available, and {REQUIRE_HTTPFS}=1: {e}");
            }
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "skipped {name}: DuckDB httpfs is not available here (set \
                 {REQUIRE_HTTPFS}=1 to fail instead): {e}"
            );
            None
        }
    }
}

/// Whether `httpfs` is loaded in `conn`'s database.
pub fn httpfs_loaded(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT coalesce(bool_or(loaded), false) FROM duckdb_extensions() \
         WHERE extension_name = 'httpfs'",
        [],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

impl ProviderConnection {
    /// Process private local files only. No URL is passed to DuckDB.
    pub fn open(cancel: Arc<AtomicBool>, staging: &Path) -> Result<Self, DataError> {
        let directory = staging
            .canonicalize()
            .map_err(|e| DataError::Other(e.to_string()))?;
        if !directory.is_dir() || directory.parent().is_none() {
            return Err(DataError::Other("invalid staging directory".into()));
        }
        Self::build(cancel, Some(directory))
    }

    fn build(cancel: Arc<AtomicBool>, staging: Option<PathBuf>) -> Result<Self, DataError> {
        let resources = crate::runtime::resources();
        let config = match &resources {
            Some(resources) => resources.config()?,
            None => crate::runtime::offline_config()?,
        }
        .with("allow_persistent_secrets", "false")?;
        let conn = Connection::open_in_memory_with_flags(crate::runtime::work_config(config)?)?;
        // A build with its extensions linked into DuckDB (iOS) loads nothing:
        // it only checks that the extension is there. httpfs is optional in
        // such a build, so a connection that needs it fails here if absent.
        let load = |extension: &str| {
            if crate::runtime::extensions_linked() {
                return crate::runtime::require_linked_extension(&conn, extension);
            }
            conn.execute_batch(&format!("LOAD {extension};"))
                .map_err(|e| {
                    DataError::Other(format!(
                        "the DuckDB {extension} extension is not installed for this \
                     development build; run `make duckdb-extensions` once: {e}"
                    ))
                })
        };
        if let Some(resources) = &resources {
            resources.load_spatial(&conn)?;
        } else {
            load("spatial")?;
        }
        if let Some(directory) = staging.as_deref() {
            let directory = directory
                .to_str()
                .filter(|p| !p.contains(['*', '?', '[', ']', '\\']))
                .ok_or_else(|| DataError::Other("unsupported staging path".into()))?;
            // A host may tighten, but never raise, the provider sandbox's limits.
            let profile = carto_terrain::process_resources();
            let bytes = profile
                .duckdb_memory_bytes
                .unwrap_or(u64::MAX)
                .min(512_000_000);
            let threads = profile.duckdb_threads.unwrap_or(2).min(2);
            conn.execute_batch(&format!(
                "SET temp_directory = {}; SET allowed_directories = [{}]; SET enable_external_access = false; \
                 SET enable_external_file_cache = false; SET max_temp_directory_size = '0B'; \
                 SET memory_limit = '{bytes}B'; SET threads = {threads};",
                quote_literal(&format!("{directory}/spill")),
                quote_literal(&format!("{directory}/"))
            ))?;
        } else if let Some(resources) = &resources {
            resources.load_httpfs(&conn)?;
        } else {
            load("httpfs")?;
        }
        let interrupt = InterruptGuard::new(&conn, cancel.clone(), "carto-provider-cancel")
            .map_err(|e| DataError::Other(format!("could not watch for cancel: {e}")))?;
        Ok(Self {
            _interrupt: interrupt,
            cancel,
            conn,
            staging,
        })
    }

    fn check(&self) -> Result<(), DataError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(DataError::Other("cancelled".into()));
        }
        Ok(())
    }

    // Rebuild from the canonical staging root, even on macOS where
    // /var is normally a symlink. Only simple, regular child paths may
    // reach DuckDB, which otherwise interprets globs and URI schemes.
    fn local_path(&self, path: &Path, create: bool) -> Result<String, DataError> {
        self.check()?;
        let invalid = || DataError::Other("expected a private staged Parquet file".into());
        let root = self.staging.as_ref().ok_or_else(invalid)?;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(invalid)?;
        if !name.ends_with(".parquet")
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            || path.parent().and_then(|p| p.canonicalize().ok()).as_ref() != Some(root)
        {
            return Err(invalid());
        }
        let path = root.join(name);
        match path.symlink_metadata() {
            Ok(m) if !create && m.is_file() => {}
            Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(invalid()),
        }
        Ok(path.to_str().ok_or_else(invalid)?.to_owned())
    }

    /// Row groups, byte spans, bbox statistics, leaf columns and GeoParquet metadata.
    pub fn parquet_footer(&self, path: &Path) -> Result<ParquetFooter, DataError> {
        let file = self.local_path(path, false)?;
        let u = quote_literal(&file);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT row_group_id, row_group_num_rows, path_in_schema, \
             dictionary_page_offset, data_page_offset, total_compressed_size, \
             CAST(stats_min_value AS VARCHAR), CAST(stats_max_value AS VARCHAR) \
             FROM parquet_metadata({u}) ORDER BY row_group_id, column_id"
        ))?;
        type Row = (
            i64,
            i64,
            String,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<String>,
            Option<String>,
        );
        let rows: Vec<Row> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })?
            .collect::<duckdb::Result<_>>()?;
        let mut columns = Vec::new();
        let mut row_groups: Vec<ParquetRowGroup> = Vec::new();
        // Per row group: the four bbox extremes, NaN until seen.
        let mut extremes: Vec<[Option<f64>; 4]> = Vec::new();
        for (group, num_rows, path, dictionary, data, size, min, max) in rows {
            // DuckDB formats a nested path as "bbox, xmin".
            let path = path.split(", ").collect::<Vec<_>>().join(".");
            let index = u32::try_from(group)
                .map_err(|_| DataError::Other(format!("{file}: a negative row group id")))?;
            if index == 0 {
                columns.push(path.clone());
            }
            let start = match (dictionary, data) {
                (Some(d), Some(p)) if d > 0 => d.min(p),
                (_, Some(p)) => p,
                (Some(d), None) => d,
                (None, None) => {
                    return Err(DataError::Other(format!(
                        "{file}: row group {index} has a column chunk without an offset"
                    )));
                }
            };
            let (start, size) = (
                non_negative(&file, start)?,
                non_negative(&file, size.unwrap_or(0))?,
            );
            if size == 0 {
                return Err(DataError::Other("missing Parquet column chunk size".into()));
            }
            if row_groups.last().is_none_or(|g| g.index != index) {
                row_groups.push(ParquetRowGroup {
                    index,
                    rows: non_negative(&file, num_rows)?,
                    offset: start,
                    bytes: 0,
                    chunks: Vec::new(),
                    bbox: None,
                });
                extremes.push([None; 4]);
            }
            let current = row_groups.last_mut().expect("pushed above");
            let end = start
                .checked_add(size)
                .ok_or_else(|| DataError::Other("invalid column chunk end".into()))?;
            let field = current.chunks.len();
            if current.chunks.last().is_some_and(|prev| start < prev.end)
                || columns.get(field) != Some(&path)
            {
                return Err(DataError::Other(
                    "overlapping chunks or changing Parquet schema".into(),
                ));
            }
            current.chunks.push(start..end);
            let end = (current.offset + current.bytes).max(end);
            current.offset = current.offset.min(start);
            current.bytes = end - current.offset;
            let slot = match path.as_str() {
                "bbox.xmin" => Some((0, min)),
                "bbox.xmax" => Some((1, max)),
                "bbox.ymin" => Some((2, min)),
                "bbox.ymax" => Some((3, max)),
                _ => None,
            };
            if let Some((i, value)) = slot {
                extremes.last_mut().expect("pushed above")[i] = value
                    // DuckDB formats the FLOAT extrema as shortest
                    // round-trip decimals. Parse back to FLOAT first:
                    // parsing directly to f64 can incorrectly skip a
                    // group that touches the exact predicate boundary.
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite())
                    .map(f64::from);
            }
        }
        for (group, [xmin, xmax, ymin, ymax]) in row_groups.iter_mut().zip(extremes) {
            if group.chunks.len() != columns.len() {
                return Err(DataError::Other("incomplete row group".into()));
            }
            if let (Some(xmin_min), Some(xmax_max), Some(ymin_min), Some(ymax_max)) =
                (xmin, xmax, ymin, ymax)
            {
                group.bbox = Some(RowGroupBbox {
                    xmin_min,
                    xmax_max,
                    ymin_min,
                    ymax_max,
                });
            }
        }
        let geo: Option<String> = self
            .conn
            .query_row(
                &format!(
                    "SELECT decode(value) FROM parquet_kv_metadata({u}) \
                     WHERE decode(key) = 'geo' LIMIT 1"
                ),
                [],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                duckdb::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        let geo = geo
            .map(|text| {
                serde_json::from_str(&text).map_err(|e| {
                    DataError::Other(format!("{file}: the GeoParquet metadata is not JSON: {e}"))
                })
            })
            .transpose()?;
        Ok(ParquetFooter {
            num_rows: row_groups
                .iter()
                .try_fold(0_u64, |n, g| n.checked_add(g.rows))
                .ok_or_else(|| DataError::Other("Parquet row count overflow".into()))?,
            columns,
            geo,
            row_groups,
        })
    }

    /// Permit spill only inside this import's private directory. Never
    /// inherit DuckDB's process-relative default temporary directory.
    pub fn allow_spill(&self, bytes: u64) -> Result<(), DataError> {
        if self.staging.is_none() || bytes > 128 * 1024 * 1024 {
            return Err(DataError::Other("invalid private spill allowance".into()));
        }
        self.conn
            .execute_batch(&format!("SET max_temp_directory_size = '{bytes}B';"))?;
        Ok(())
    }

    /// Split a dense scan into separately materialized batches. The
    /// original row number is used before filtering, not as a feature id.
    pub fn copy_partition_into(
        &self,
        path: &Path,
        select: &str,
        predicate: &str,
        table: &str,
        rows: std::ops::Range<u64>,
    ) -> Result<u64, DataError> {
        self.append(path, select, predicate, table, Some(rows))
    }

    /// Remove only identical seam copies. Different rows sharing one id
    /// cannot safely be resolved by taking whichever part arrived first.
    pub fn deduplicate_seams(&self, table: &str) -> Result<u64, DataError> {
        self.check()?;
        let t = quote_ident(table);
        let duplicates: bool = self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM {t} GROUP BY id HAVING id IS NULL OR count(*) > 1)"
            ),
            [],
            |row| row.get(0),
        )?;
        if duplicates {
            // Parallel DISTINCT has no stable output order. Refresh binds row
            // order to the review, so identical seam copies must collapse to
            // the same sequence on the next read of the same parts.
            self.conn.execute_batch(&format!(
                "CREATE OR REPLACE TABLE {t} AS SELECT DISTINCT * FROM {t} ORDER BY id"
            ))?;
            let conflict: bool = self.conn.query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM {t} GROUP BY id HAVING id IS NULL OR count(*) > 1)"),
                [], |row| row.get(0),
            )?;
            if conflict {
                return Err(DataError::Other("missing or conflicting feature id".into()));
            }
        }
        Ok(self.row_count(table)?.unwrap_or_default())
    }

    /// Append the rows of `path` that satisfy `predicate`, projected by
    /// `select`, to `table` (made by the first call); the rows added.
    /// `select` and `predicate` are engine constants and
    /// [`bbox_predicate`]'s output, never caller SQL. FLOAT statistics
    /// are trusted (`can_have_nan=false`): GeoParquet bboxes are never NaN,
    /// and without it DuckDB cannot prune on the `xmax`/`ymax` maxima.
    pub fn copy_rows_into(
        &self,
        path: &Path,
        select: &str,
        predicate: &str,
        table: &str,
    ) -> Result<u64, DataError> {
        self.append(path, select, predicate, table, None)
    }

    fn append(
        &self,
        path: &Path,
        select: &str,
        predicate: &str,
        table: &str,
        rows: Option<std::ops::Range<u64>>,
    ) -> Result<u64, DataError> {
        let u = quote_literal(&self.local_path(path, false)?);
        let t = quote_ident(table);
        let (options, filter) = match rows {
            None => ("", String::new()),
            Some(r) => (
                ", file_row_number = true",
                format!(
                    " AND file_row_number >= {} AND file_row_number < {}",
                    r.start, r.end
                ),
            ),
        };
        let source = format!(
            "SELECT {select} FROM read_parquet({u}, can_have_nan = false{options}) WHERE {predicate}{filter}"
        );
        let before = self.row_count(table)?;
        let sql = if before.is_some() {
            format!("INSERT INTO {t} {source}")
        } else {
            format!("CREATE TABLE {t} AS {source}")
        };
        self.conn.execute_batch(&sql)?;
        let after = self.row_count(table)?.unwrap_or(0);
        Ok(after - before.unwrap_or(0))
    }

    fn row_count(&self, table: &str) -> Result<Option<u64>, DataError> {
        let exists: bool = self.conn.query_row(
            "SELECT count(*) > 0 FROM duckdb_tables() WHERE table_name = ?",
            [table],
            |r| r.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        let n: i64 = self.conn.query_row(
            &format!("SELECT count(*) FROM {}", quote_ident(table)),
            [],
            |r| r.get(0),
        )?;
        Ok(Some(n.max(0) as u64))
    }

    /// Write `table` to `path` as GeoParquet (the geometry column keeps
    /// its CRS in the file's `geo` metadata).
    pub fn export_parquet(&self, table: &str, path: &Path) -> Result<(), DataError> {
        let p = self.local_path(path, true)?;
        self.conn.execute_batch(&format!(
            "COPY {} TO {} (FORMAT parquet);",
            quote_ident(table),
            quote_literal(&p)
        ))?;
        Ok(())
    }

    /// The columns of `table` in this connection's database.
    pub fn describe(&self, table: &str) -> Result<Vec<ColumnInfo>, DataError> {
        let mut stmt = self.conn.prepare(
            "SELECT column_name, data_type FROM duckdb_columns() \
             WHERE table_name = ? ORDER BY column_index",
        )?;
        let rows = stmt.query_map([table], |r| {
            Ok(ColumnInfo {
                name: r.get(0)?,
                data_type: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<duckdb::Result<_>>()?)
    }

    /// The columns and row count of a local Parquet file, read through
    /// this connection (Verify reads the staged file back).
    pub fn describe_file(&self, path: &Path) -> Result<(Vec<ColumnInfo>, u64), DataError> {
        let p = quote_literal(&self.local_path(path, false)?);
        let mut stmt = self
            .conn
            .prepare(&format!("DESCRIBE SELECT * FROM read_parquet({p})"))?;
        let columns = stmt
            .query_map([], |r| {
                Ok(ColumnInfo {
                    name: r.get(0)?,
                    data_type: r.get(1)?,
                })
            })?
            .collect::<duckdb::Result<_>>()?;
        let rows: i64 = self.conn.query_row(
            &format!("SELECT count(*) FROM read_parquet({p})"),
            [],
            |r| r.get(0),
        )?;
        Ok((columns, rows.max(0) as u64))
    }

    /// Only the isolated extension probe has httpfs loaded.
    pub fn has_httpfs(&self) -> bool {
        httpfs_loaded(&self.conn)
    }

    /// A DuckDB setting's current value, for tests.
    #[cfg(test)]
    fn setting(&self, name: &str) -> String {
        self.conn
            .query_row("SELECT current_setting(?)::VARCHAR", [name], |row| {
                row.get(0)
            })
            .unwrap()
    }
}

fn non_negative(url: &str, value: i64) -> Result<u64, DataError> {
    u64::try_from(value).map_err(|_| DataError::Other(format!("{url}: a negative size or offset")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_testkit::catalog::fixtures;

    /// The provider connection, or `None` where httpfs is not installed
    /// ([`for_test`]: a failure with `CARTO_REQUIRE_HTTPFS=1`).
    fn open() -> Option<ProviderConnection> {
        for_test("provider_connection", Arc::new(AtomicBool::new(false)))
    }

    #[test]
    fn seam_deduplication_stabilizes_refresh_order_and_rejects_conflicting_ids() {
        let dir = tempfile::tempdir().unwrap();
        let provider =
            ProviderConnection::open(Arc::new(AtomicBool::new(false)), dir.path()).unwrap();
        provider
            .conn
            .execute_batch(
                "CREATE TABLE parts AS SELECT i % 4096 AS id, 'road' AS kind FROM range(4097) t(i)",
            )
            .unwrap();
        assert_eq!(provider.deduplicate_seams("parts").unwrap(), 4096);
        let displaced: i64 = provider
            .conn
            .query_row("SELECT count(*) FROM parts WHERE rowid <> id", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(displaced, 0);
        provider
            .conn
            .execute_batch("INSERT INTO parts VALUES (1, 'trail')")
            .unwrap();
        assert!(provider.deduplicate_seams("parts").is_err());
    }

    #[test]
    fn only_the_isolated_extension_probe_loads_httpfs() {
        let Some(provider) = open() else { return };
        assert!(provider.has_httpfs());
        // No stored secret can attach headers to a provider request.
        assert_eq!(provider.setting("allow_persistent_secrets"), "false");
        let db = crate::Database::open_in_memory().unwrap();
        assert!(!httpfs_loaded(db.conn()), "a project connection has httpfs");
        for sql in [
            "SELECT * FROM read_parquet('http://127.0.0.1:1/x.parquet')",
            "SELECT * FROM 'https://example.com/x.parquet'",
            "LOAD httpfs",
            "INSTALL httpfs",
        ] {
            assert!(db.query_json(sql).is_err(), "{sql} was not refused");
        }
        assert!(!httpfs_loaded(db.conn()));
        // A clone of the project database is the same instance: still none.
        assert!(!httpfs_loaded(db.try_clone().unwrap().conn()));
        let dir = tempfile::tempdir().unwrap();
        let provider =
            ProviderConnection::open(Arc::new(AtomicBool::new(false)), dir.path()).unwrap();
        assert!(!provider.has_httpfs());
        assert_eq!(provider.setting("enable_external_access"), "false");
        // The production provider accepts only direct private children.
        let outside = tempfile::tempdir().unwrap();
        let escaped = outside.path().join("other.parquet");
        std::fs::write(&escaped, fixtures::read("vector/overture/part-0.parquet")).unwrap();
        let link = dir.path().join("escape.parquet");
        std::os::unix::fs::symlink(&escaped, &link).unwrap();
        for path in [&link, &escaped] {
            assert!(provider.parquet_footer(path).is_err());
            assert!(provider.describe_file(path).is_err());
        }
        for url in [
            "/etc/passwd",
            "https://example.com/x.parquet",
            "file:///etc/passwd",
            "s3://overturemaps-us-west-2/release/x/*.parquet",
            "https://h/x.parquet?X-Amz-Signature=s",
            "https://h/x'); SELECT 1; --",
        ] {
            assert!(provider.parquet_footer(Path::new(url)).is_err(), "{url}");
            assert!(
                provider
                    .copy_rows_into(Path::new(url), "*", "true", "t")
                    .is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn provider_connection_reads_only_the_row_groups_whose_bbox_statistics_intersect() {
        let dir = tempfile::tempdir().unwrap();
        let provider =
            ProviderConnection::open(Arc::new(AtomicBool::new(false)), dir.path()).unwrap();
        let manifest = fixtures::manifest();
        let entry = &manifest.outputs["vector/overture/part-0.parquet"];
        let groups = entry.expected.other["row_groups"]
            .as_array()
            .unwrap()
            .clone();
        let path = dir.path().join("part-0.parquet");
        let bytes = fixtures::read("vector/overture/part-0.parquet");
        let footer_start =
            bytes.len() - entry.expected.other["footer_bytes"].as_u64().unwrap() as usize - 8;
        let mut staged = vec![0; bytes.len()];
        staged[..4].copy_from_slice(&bytes[..4]);
        staged[footer_start..].copy_from_slice(&bytes[footer_start..]);
        std::fs::write(&path, &staged).unwrap();
        let footer = provider.parquet_footer(&path).unwrap();
        assert_eq!(footer.num_rows, 8);
        assert_eq!(
            footer.columns,
            entry.expected.other["columns"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c.as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(footer.geo.as_ref(), Some(&entry.expected.other["geo"]));
        assert_eq!(footer.row_groups.len(), 2);
        for (got, want) in footer.row_groups.iter().zip(&groups) {
            assert_eq!(got.rows, want["rows"].as_u64().unwrap());
            assert_eq!(got.offset, want["offset"].as_u64().unwrap());
            assert_eq!(got.bytes, want["bytes"].as_u64().unwrap());
            let bbox = got.bbox.unwrap();
            let w: Vec<f64> = want["bbox"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            // FLOAT statistics, read back as f64.
            for (g, w) in [bbox.xmin_min, bbox.ymin_min, bbox.xmax_max, bbox.ymax_max]
                .iter()
                .zip(&w)
            {
                assert!((g - w).abs() < 1e-5, "{bbox:?} vs {w:?}");
            }
        }
        let edge = footer.row_groups[0].bbox.unwrap();
        assert_eq!(edge.xmax_max, f64::from(edge.xmax_max as f32));
        assert_eq!(edge.ymin_min, f64::from(edge.ymin_min as f32));
        let area = [10.0, 50.0, 10.1, 50.08];
        assert!(footer.row_groups[0].bbox.unwrap().intersects(area));
        assert!(!footer.row_groups[1].bbox.unwrap().intersects(area));

        // A sparse hole stands in for the second group. Trying to decode
        // its zero-filled pages would fail.
        let g = &footer.row_groups[0];
        let end = (g.offset + g.bytes) as usize;
        staged[g.offset as usize..end].copy_from_slice(&bytes[g.offset as usize..end]);
        std::fs::write(&path, staged).unwrap();
        let rows = provider
            .copy_rows_into(
                &path,
                "id, names.primary AS \"names.primary\", geometry",
                &bbox_predicate(area).unwrap(),
                "staged",
            )
            .unwrap();
        assert_eq!(rows, 5);
        let columns = provider.describe("staged").unwrap();
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "names.primary", "geometry"]);
        assert!(columns[2].data_type.starts_with("GEOMETRY"), "{columns:?}");
        let out = dir.path().join("places.parquet");
        provider.export_parquet("staged", &out).unwrap();
        let (file_columns, count) = provider.describe_file(&out).unwrap();
        assert_eq!(count, 5);
        assert!(file_columns[2].data_type.starts_with("GEOMETRY"));
        // The working copy imports through the ordinary GeoParquet path.
        let db = crate::Database::open_in_memory().unwrap();
        let summary = db.import_vector(&out, "places").unwrap();
        assert_eq!(summary.rows, 5);
        assert_eq!(summary.crs.as_deref(), Some("OGC:CRS84"));
    }

    #[test]
    fn float_bounds_widen_outwards_and_the_predicate_rejects_bad_areas() {
        let [w, s, e, n] = float_bounds([10.1, 50.08, 10.1, 50.08]);
        assert!(f64::from(w) <= 10.1 && f64::from(e) >= 10.1);
        assert!(f64::from(s) <= 50.08 && f64::from(n) >= 50.08);
        assert!(bbox_predicate([1.0, 0.0, 0.0, 1.0]).is_err());
        assert!(bbox_predicate([f64::NAN, 0.0, 1.0, 1.0]).is_err());
        let p = bbox_predicate([10.0, 50.0, 10.1, 50.08]).unwrap();
        assert!(p.starts_with("bbox.xmin <= CAST(10.1"), "{p}");
    }

    #[test]
    fn cancel_stops_provider_reads() {
        let cancel = Arc::new(AtomicBool::new(false));
        let dir = tempfile::tempdir().unwrap();
        let provider = ProviderConnection::open(cancel.clone(), dir.path()).unwrap();
        cancel.store(true, Ordering::Release);
        let error = provider
            .parquet_footer(&dir.path().join("x.parquet"))
            .unwrap_err();
        assert!(error.to_string().contains("cancelled"));
    }
}
