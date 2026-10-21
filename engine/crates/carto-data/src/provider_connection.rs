//! An isolated DuckDB connection for a catalog provider's reads (#340).
//!
//! Overture publishes GeoParquet on S3; its footers and the row groups an
//! area needs are read with DuckDB's `httpfs`. That extension never reaches
//! a project, user or agent connection: [`ProviderConnection::open`] opens a
//! fresh in-memory database instance (never a [`crate::Database::try_clone`];
//! DuckDB loads extensions per instance, so a separate instance is the
//! isolation), loads spatial and the bundled signed httpfs into it, and
//! takes no SQL from its caller. Its methods take URLs, table names and
//! bounds, check them, and build every statement themselves with
//! [`quote_literal`]/[`quote_ident`]; the selection and predicate texts are
//! engine constants and [`bbox_predicate`]'s output, never a user's SQL.
//!
//! The extension is the bundle's (`Contents/Resources/duckdb/<version>/
//! <platform>/httpfs.duckdb_extension`, loaded by absolute path with
//! unsigned extensions refused) or, in development and CI, DuckDB's per-user
//! install. Opening never installs anything: a development build without
//! the per-user extensions is refused with the remedy (`make
//! duckdb-extensions`), so an acquisition contacts only the host its plan
//! discloses. Tests that need httpfs use [`for_test`], which skips without
//! it unless `CARTO_REQUIRE_HTTPFS=1` (`make test` and CI set it).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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
    match ProviderConnection::open(cancel, Duration::from_secs(10)) {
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
    /// A fresh database instance with spatial and httpfs, HTTP requests
    /// bounded by `timeout`, interrupted whenever `cancel` is set.
    pub fn open(cancel: Arc<AtomicBool>, timeout: Duration) -> Result<Self, DataError> {
        let resources = crate::runtime::resources();
        let config = match &resources {
            Some(resources) => resources.config()?,
            None => crate::runtime::offline_config()?,
        }
        // A user's stored DuckDB secrets (~/.duckdb/stored_secrets) must
        // never reach a provider: an unscoped `http` secret would add its
        // bearer token or headers to every request, against the plan's
        // "credentials: none" disclosure.
        .with("allow_persistent_secrets", "false")?;
        let conn = Connection::open_in_memory_with_flags(config)?;
        match &resources {
            Some(resources) => {
                resources.load_spatial(&conn)?;
                resources.load_httpfs(&conn)?;
            }
            None => {
                // Development and CI: DuckDB's per-user install, loaded but
                // never installed here (no request to extensions.duckdb.org
                // on an acquisition's path).
                for extension in ["spatial", "httpfs"] {
                    conn.execute_batch(&format!("LOAD {extension};"))
                        .map_err(|e| {
                            DataError::Other(format!(
                                "the DuckDB {extension} extension is not installed for this \
                                 development build; run `make duckdb-extensions` once: {e}"
                            ))
                        })?;
                }
            }
        }
        let seconds = timeout.as_secs().max(1);
        conn.execute_batch(&format!(
            "SET parquet_metadata_cache = true; SET http_timeout = {seconds}; \
             SET http_retries = 1; SET http_keep_alive = false; \
             SET autoinstall_known_extensions = false; SET autoload_known_extensions = false;"
        ))?;
        let interrupt = InterruptGuard::new(&conn, cancel.clone(), "carto-provider-cancel")
            .map_err(|e| DataError::Other(format!("could not watch for cancel: {e}")))?;
        Ok(Self {
            _interrupt: interrupt,
            cancel,
            conn,
        })
    }

    fn check(&self) -> Result<(), DataError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(DataError::Other("cancelled".into()));
        }
        Ok(())
    }

    /// `url`'s footer: row groups, byte spans, bbox statistics, leaf
    /// columns and the `geo` metadata.
    pub fn parquet_footer(&self, url: &str) -> Result<ParquetFooter, DataError> {
        self.check()?;
        let u = quote_literal(checked_url(url)?);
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
                .map_err(|_| DataError::Other(format!("{url}: a negative row group id")))?;
            if index == 0 {
                columns.push(path.clone());
            }
            let start = match (dictionary, data) {
                (Some(d), Some(p)) if d > 0 => d.min(p),
                (_, Some(p)) => p,
                (Some(d), None) => d,
                (None, None) => {
                    return Err(DataError::Other(format!(
                        "{url}: row group {index} has a column chunk without an offset"
                    )));
                }
            };
            let (start, size) = (
                non_negative(url, start)?,
                non_negative(url, size.unwrap_or(0))?,
            );
            if row_groups.last().is_none_or(|g| g.index != index) {
                row_groups.push(ParquetRowGroup {
                    index,
                    rows: non_negative(url, num_rows)?,
                    offset: start,
                    bytes: 0,
                    bbox: None,
                });
                extremes.push([None; 4]);
            }
            let current = row_groups.last_mut().expect("pushed above");
            let end = (current.offset + current.bytes).max(start + size);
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
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| v.is_finite());
            }
        }
        for (group, [xmin, xmax, ymin, ymax]) in row_groups.iter_mut().zip(extremes) {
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
                    DataError::Other(format!("{url}: the GeoParquet metadata is not JSON: {e}"))
                })
            })
            .transpose()?;
        Ok(ParquetFooter {
            num_rows: row_groups.iter().map(|g| g.rows).sum(),
            columns,
            geo,
            row_groups,
        })
    }

    /// Append the rows of `url` that satisfy `predicate`, projected by
    /// `select`, to `table` (made by the first call); the rows added.
    /// `select` and `predicate` are engine constants and
    /// [`bbox_predicate`]'s output, never caller SQL. FLOAT statistics
    /// are trusted (`can_have_nan=false`): GeoParquet bboxes are never NaN,
    /// and without it DuckDB cannot prune on the `xmax`/`ymax` maxima.
    pub fn copy_rows_into(
        &self,
        url: &str,
        select: &str,
        predicate: &str,
        table: &str,
    ) -> Result<u64, DataError> {
        self.check()?;
        let u = quote_literal(checked_url(url)?);
        let t = quote_ident(table);
        let source = format!(
            "SELECT {select} FROM read_parquet({u}, can_have_nan = false) WHERE {predicate}"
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
        self.check()?;
        let p = path
            .to_str()
            .ok_or_else(|| DataError::Other(format!("{} is not UTF-8", path.display())))?;
        self.conn.execute_batch(&format!(
            "COPY {} TO {} (FORMAT parquet);",
            quote_ident(table),
            quote_literal(p)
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
        let p = quote_literal(
            path.to_str()
                .ok_or_else(|| DataError::Other(format!("{} is not UTF-8", path.display())))?,
        );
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

    /// Whether this connection's database has httpfs loaded (it always
    /// does; tests compare it with project connections).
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

/// Only `http(s)://` URLs without a query reach `read_parquet`: never a
/// local path, `s3://` or a glob.
fn checked_url(url: &str) -> Result<&str, DataError> {
    let ok = (url.starts_with("https://") || url.starts_with("http://"))
        && !url.contains(['?', '#', '*', '\0', '\'', '\\'])
        && url.len() < 2048;
    if ok {
        Ok(url)
    } else {
        Err(DataError::Other(format!(
            "a provider read takes an http(s) URL without a query or glob, not {url:?}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_testkit::catalog::fixtures;
    use carto_testkit::catalog::server::{FaultServer, Resource};

    /// The provider connection, or `None` where httpfs is not installed
    /// ([`for_test`]: a failure with `CARTO_REQUIRE_HTTPFS=1`).
    fn open() -> Option<ProviderConnection> {
        for_test("provider_connection", Arc::new(AtomicBool::new(false)))
    }

    const ROUTE0: &str = "/release/2026-09-23.1/theme=places/type=place/part-0.parquet";

    #[test]
    fn provider_connection_loads_httpfs_but_project_connections_do_not() {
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
        // The provider connection takes no local paths, globs or queries.
        for url in [
            "/etc/passwd",
            "file:///etc/passwd",
            "s3://overturemaps-us-west-2/release/x/*.parquet",
            "https://h/x.parquet?X-Amz-Signature=s",
            "https://h/x'); SELECT 1; --",
        ] {
            assert!(provider.parquet_footer(url).is_err(), "{url}");
            assert!(
                provider.copy_rows_into(url, "*", "true", "t").is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn provider_connection_reads_only_the_row_groups_whose_bbox_statistics_intersect() {
        let Some(provider) = open() else { return };
        let manifest = fixtures::manifest();
        let entry = &manifest.outputs["vector/overture/part-0.parquet"];
        let groups = entry.expected.other["row_groups"]
            .as_array()
            .unwrap()
            .clone();
        let server = FaultServer::start();
        server.set_resource(
            ROUTE0,
            Resource::new(
                fixtures::read("vector/overture/part-0.parquet"),
                "\"part-0\"",
                "application/vnd.apache.parquet",
            ),
        );
        let url = server.url(ROUTE0);
        let footer = provider.parquet_footer(&url).unwrap();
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
        let area = [10.0, 50.0, 10.1, 50.08];
        assert!(footer.row_groups[0].bbox.unwrap().intersects(area));
        assert!(!footer.row_groups[1].bbox.unwrap().intersects(area));

        let before = server.requests().len();
        let rows = provider
            .copy_rows_into(
                &url,
                "id, names.primary AS \"names.primary\", geometry",
                &bbox_predicate(area).unwrap(),
                "staged",
            )
            .unwrap();
        assert_eq!(rows, 5);
        let skipped = &footer.row_groups[1];
        let (lo, hi) = (skipped.offset, skipped.offset + skipped.bytes - 1);
        for request in &server.requests()[before..] {
            let Some(range) = request.headers.get("range") else {
                continue;
            };
            let (a, b) = range
                .strip_prefix("bytes=")
                .and_then(|r| r.split_once('-'))
                .map(|(a, b)| (a.parse::<u64>().unwrap(), b.parse::<u64>().unwrap()))
                .unwrap();
            assert!(b < lo || a > hi, "{range} reads row group 1 ({lo}-{hi})");
        }
        let columns = provider.describe("staged").unwrap();
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "names.primary", "geometry"]);
        assert!(columns[2].data_type.starts_with("GEOMETRY"), "{columns:?}");
        let dir = tempfile::tempdir().unwrap();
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
        let Some(provider) = for_test("cancel_stops_provider_reads", cancel.clone()) else {
            return;
        };
        cancel.store(true, Ordering::Release);
        assert!(
            provider
                .parquet_footer("http://127.0.0.1:1/x.parquet")
                .is_err()
        );
    }
}
