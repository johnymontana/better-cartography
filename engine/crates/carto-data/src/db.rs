use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};

use carto_core::Bbox;
use duckdb::Connection;

use crate::domain::ProjectionDomain;
use crate::generalization;
use crate::sql_functions::SqlFunctions;
use crate::style_query::{
    ClipRepair, CompiledQuery, Property, RenderParams, SlotValue, StyledRow, TableSource, compile,
    helper_macros_sql, macro_name, probe_rule,
};
use crate::{DataError, check_user_identifier, quote_ident, quote_literal};

mod bounded_query;
mod export_rows;
mod import_diagnostics;
mod local;
pub use bounded_query::{
    BoundedQueryResult, CancellableDatabaseRead, DATABASE_QUERY_LIMITS, QueryResultLimits,
    QueryTruncation,
};
mod read_snapshot;
pub use read_snapshot::{DatabaseReadCapture, DatabaseReadSnapshot};

/// The project database: one DuckDB file inside the `.bcarto` package (or
/// in memory for unsaved projects) with the spatial extension loaded and the
/// style helper macros registered.
///
/// Every method here [recovers](Self::recover) after a failed statement, so
/// one failure never becomes the next caller's. That guarded against #95:
/// in the binaries that linked Skia, DuckDB's own exception handling was
/// broken, a statement that failed left its auto-commit transaction open and
/// the next statement on the connection failed too (a failed `set_crs` or
/// `query_json` made the following render draw its styles with defaults).
/// #95 is fixed by the patched skia-bindings in `vendor/`; the recovery
/// stays as defence in depth and costs nothing after a success.
pub struct Database {
    conn: Connection,
    /// Host-captured identity of the original project catalog, never a later
    /// USE/search_path default or an attached database with a reused alias.
    project_catalog: ProjectCatalog,
    /// Identifies the database (not the connection) among those opened in
    /// this process; [`try_clone`](Self::try_clone) keeps it.
    id: u64,
    /// This connection's own connection to the parse-only database that
    /// checks style queries ([`one_select`]), made by its first
    /// [`query_styled`](Self::query_styled): never shared, so connections
    /// on different threads check their queries in parallel.
    parser: OnceCell<Connection>,
    export_rows: Option<export_rows::ExportRows>,
    // Last field: every connection closes before its backing private directory.
    // try_clone retains the lease for worker reads after the session closes.
    file_owner: Option<Arc<tempfile::TempDir>>,
}

/// A private connection and directory lease. Worker SQL and extension
/// initialization must complete before the connection can be used.
pub struct PendingDatabase(Database);

impl PendingDatabase {
    pub fn initialize(self) -> Result<Database, DataError> {
        Database::initialize_connection(&self.0.conn)?;
        Ok(self.0)
    }
}

#[derive(Clone)]
struct ProjectCatalog {
    name: String,
    oid: i64,
}

impl ProjectCatalog {
    fn capture(conn: &Connection) -> duckdb::Result<Self> {
        // `system` is the pinned DuckDB system catalog, not a search-path
        // lookup. User SQL cannot create macros/functions in that catalog.
        conn.query_row(
            "SELECT database_name, database_oid FROM system.main.duckdb_databases() \
             WHERE database_name = system.main.current_database() \
             AND NOT internal AND type = 'duckdb'",
            [],
            |row| {
                Ok(Self {
                    name: row.get(0)?,
                    oid: row.get(1)?,
                })
            },
        )
    }
}

/// The DuckDB storage format of every database file the engine writes: the
/// first that keeps a geometry column's CRS (`GEOMETRY('EPSG:4326')`).
/// DuckDB's default, `v1.0.0`, stores such a column as plain `GEOMETRY`, so
/// a reopened package forgot its tables' CRS (#186). A file written before
/// keeps its format when opened, and its columns their plain type.
pub const STORAGE_VERSION: &str = "v1.5.0";

/// A guarded JSON query's input refusal, separate from an operational failure.
/// The legacy [`Database::query_json`] API keeps returning the inner [`DataError`].
#[derive(Debug, thiserror::Error)]
pub enum QueryJsonError {
    #[error(transparent)]
    Input(DataError),
    #[error(transparent)]
    Failed(DataError),
}

impl QueryJsonError {
    fn into_inner(self) -> DataError {
        match self {
            Self::Input(error) | Self::Failed(error) => error,
        }
    }

    fn guard(error: DataError) -> Self {
        let refused = match &error {
            DataError::Db(duckdb::Error::MultipleStatement) => true,
            DataError::Db(error) => {
                let message = error.to_string();
                [NOT_A_SELECT, NO_STATEMENT, NO_PARAMETERS].contains(&message.as_str())
                    || message.starts_with(UNINSPECTABLE)
                    || message.starts_with("SQL can only read the layer's own tables: it reads ")
                    || query_input_class(&message)
            }
            _ => false,
        };
        if refused {
            Self::Input(error)
        } else {
            Self::Failed(error)
        }
    }

    fn prepare(error: duckdb::Error) -> Self {
        if query_input_class(&error.to_string()) {
            Self::Input(error.into())
        } else {
            Self::Failed(error.into())
        }
    }
}

/// The pinned duckdb-rs prepare API exposes a generic failure code and message,
/// not DuckDB's error class. Recognize only these trusted top-level classes;
/// unknown/resource/execution errors are never guessed to be malformed SQL.
fn query_input_class(message: &str) -> bool {
    ["Parser Error:", "Binder Error:", "Catalog Error:"]
        .iter()
        .any(|prefix| message.starts_with(prefix))
}

/// The configuration of every project connection: databases it creates are
/// written in [`STORAGE_VERSION`].
fn config() -> Result<duckdb::Config, DataError> {
    let config = match crate::runtime::resources() {
        Some(resources) => resources.config()?,
        None => crate::runtime::unbundled_config()?,
    };
    crate::runtime::work_config(config.with("storage_compatibility_version", STORAGE_VERSION)?)
}

/// Databases opened so far in this process, for [`Database::id`].
static DATABASES_OPENED: AtomicU64 = AtomicU64::new(0);

/// The geometry column of a [generalized copy](Database::generalized_source).
/// Its name starts with `__carto_` so that a style expression's bare `geom`
/// (or any other column of the layer's) still names the layer's own column.
/// The copy's only other column is `rowid`, the `rowid` of the table it
/// copies, which hides the copy's own: the query joins the two `USING
/// (rowid)`, so a bare `rowid` in style SQL is one column, the feature id.
pub const GEN_GEOM: &str = "__carto_geom";

/// What this process knows of the generalized copies of its databases'
/// tables (#11), by [database id](Database::id). Its lock is the one
/// [`Database::generalized_source`] makes a copy under.
#[derive(Default)]
struct GeneralizedState {
    /// Copies known to exist, by database id and name.
    tables: HashSet<(u64, String)>,
    /// Whether a table holds points (and is not generalized), by database
    /// id and table.
    points: HashMap<(u64, String), bool>,
    /// Counts [`forget`](Self::forget)s of each table, by database id and
    /// table, so that what a render learnt of a table outside the lock is
    /// not remembered when that table was imported again meanwhile. Per
    /// table: a forget of another table (or of another database's, as in
    /// tests running in parallel) must not discard it.
    epochs: HashMap<(u64, String), u64>,
}

impl GeneralizedState {
    /// Forget what is known of `table` of database `id` and of its copies.
    fn forget(&mut self, id: u64, table: &str) {
        self.tables
            .retain(|(db, name)| *db != id || !generalization::is_derived_from(name, table));
        self.points.remove(&(id, table.to_string()));
        *self.epochs.entry((id, table.to_string())).or_default() += 1;
    }

    fn epoch(&self, key: &(u64, String)) -> u64 {
        self.epochs.get(key).copied().unwrap_or(0)
    }
}

fn generalized_state() -> std::sync::MutexGuard<'static, GeneralizedState> {
    static STATE: LazyLock<Mutex<GeneralizedState>> = LazyLock::new(Mutex::default);
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableInfo {
    pub name: String,
    pub estimated_rows: i64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportSummary {
    pub table: String,
    pub rows: i64,
    pub geometry_column: Option<String>,
    /// CRS recorded on the geometry column type, e.g. `EPSG:4326`.
    pub crs: Option<String>,
    /// Extent in the source CRS.
    pub extent: Option<Bbox>,
    /// First feature's geometry type, e.g. `POLYGON`, `MULTIPOLYGON`.
    pub geometry_type: Option<String>,
    /// Source CRS resolved from the geometry type or source driver, before any
    /// document fallback. Kept separate from bounded diagnostic presentation.
    pub resolved_source_crs: Option<String>,
    pub diagnostics: crate::ImportDiagnostics,
}

impl Database {
    pub fn open_in_memory() -> Result<Self, DataError> {
        let conn = Connection::open_in_memory_with_flags(config()?)?;
        if crate::runtime::installs_extensions() {
            conn.execute_batch("INSTALL spatial;")
                .map_err(spatial_error)?;
        }
        Self::init(conn, DATABASES_OPENED.fetch_add(1, Ordering::Relaxed) + 1)
    }

    pub fn open(path: &Path) -> Result<Self, DataError> {
        let conn = Connection::open_with_flags(path, config()?)?;
        if crate::runtime::installs_extensions() {
            conn.execute_batch("INSTALL spatial;")
                .map_err(spatial_error)?;
        }
        Self::init(conn, DATABASES_OPENED.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Open an existing database without write capability or a writer's file lock.
    /// Load the already-installed signed spatial extension and TEMP helper macros
    /// through the same initialization as project connections. Never install or
    /// automatically download an extension for an inspection.
    pub fn open_read_only(path: &Path) -> Result<Self, DataError> {
        let conn = Self::read_only_connection(path)?;
        Self::init(conn, DATABASES_OPENED.fetch_add(1, Ordering::Relaxed) + 1)
    }
    fn read_only_connection(path: &Path) -> Result<Connection, DataError> {
        let flags = config()?
            .access_mode(duckdb::AccessMode::ReadOnly)?
            .enable_autoload_extension(false)?;
        Ok(Connection::open_with_flags(path, flags)?)
    }

    /// Another connection to the same database, for another thread.
    ///
    /// A DuckDB connection can move between threads but not be shared by
    /// them, so the render thread (`carto_render::cache`) reads through
    /// connections of its own. They see the same tables (an in-memory
    /// database included), each statement a consistent snapshot of what
    /// other connections committed, and have the helper macros registered:
    /// those are `TEMP`, so they belong to a connection.
    pub fn try_clone(&self) -> Result<Self, DataError> {
        self.pending_clone()?.initialize()
    }

    /// Capture the connection while holding the session lock, leaving spatial
    /// extension loading and macro registration to the worker.
    pub fn pending_clone(&self) -> Result<PendingDatabase, DataError> {
        let conn = self.conn.try_clone()?;
        let mut clone = Self::initialized(conn, self.id, self.project_catalog.clone());
        clone.file_owner = self.file_owner.clone();
        Ok(PendingDatabase(clone))
    }

    /// Retain a private database directory for this connection and every worker
    /// clone, preventing document close/save replacement from unlinking it.
    pub fn retain_directory(&mut self, directory: Arc<tempfile::TempDir>) {
        self.file_owner = Some(directory);
    }

    /// Identifies the database, not the connection: the same for every
    /// [`try_clone`](Self::try_clone) of it, different for every other
    /// database opened in this process. Lets a holder of a clone tell that
    /// the database it was cloned from has been replaced.
    pub fn id(&self) -> u64 {
        self.id
    }

    fn init(conn: Connection, id: u64) -> Result<Self, DataError> {
        let catalog = ProjectCatalog::capture(&conn)?;
        Self::init_with_catalog(conn, id, catalog)
    }

    fn init_with_catalog(
        conn: Connection,
        id: u64,
        project_catalog: ProjectCatalog,
    ) -> Result<Self, DataError> {
        Self::initialize_connection(&conn)?;
        Ok(Self::initialized(conn, id, project_catalog))
    }
    fn initialize_connection(conn: &Connection) -> Result<(), DataError> {
        // Packaged apps load the signed extension by absolute bundle path;
        // development retains DuckDB's normal per-user installation cache. A
        // build with the extension linked into DuckDB (iOS) loads nothing: it
        // checks that DuckDB loaded spatial when the database was created.
        if let Some(resources) = crate::runtime::resources() {
            resources.load_spatial(conn)?;
        } else if crate::runtime::extensions_linked() {
            crate::runtime::require_linked_extension(conn, "spatial")?;
        } else {
            conn.execute_batch("LOAD spatial;").map_err(spatial_error)?;
        }
        for statement in helper_macros_sql() {
            conn.execute_batch(&statement).map_err(|e| {
                let name = macro_name(&statement).unwrap_or_default();
                DataError::Other(format!(
                    "could not register the style SQL macro {name}: {e}"
                ))
            })?;
        }
        Ok(())
    }
    fn initialized(conn: Connection, id: u64, project_catalog: ProjectCatalog) -> Self {
        Database {
            conn,
            project_catalog,
            id,
            parser: OnceCell::new(),
            export_rows: None,
            file_owner: None,
        }
    }

    /// The raw connection. Unlike this type's methods it does not recover
    /// after a failed statement (see [`Database`]).
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// File importers can only use extensions already present on iOS.
    pub(crate) fn load_import_extension(&self, name: &'static str) -> Result<(), DataError> {
        if crate::runtime::extensions_linked() {
            crate::runtime::require_linked_extension(&self.conn, name)
        } else {
            self.execute_batch(&format!("LOAD {name};"))
        }
    }

    /// Run `f` on the connection and [recover](Self::recover) if it fails.
    pub(crate) fn run<T>(
        &self,
        f: impl FnOnce(&Connection) -> duckdb::Result<T>,
    ) -> Result<T, DataError> {
        let result = f(&self.conn);
        if result.is_err() {
            self.recover();
        }
        Ok(result?)
    }

    /// A verified base table in the original project database. The source name
    /// stays a bound value until immutable system metadata proves its identity.
    /// Views, temp tables, replacement scans and attached catalogs cannot supply
    /// constraint geometry. Refuse extra catalogs before enumerating tables:
    /// a foreign catalog's schema enumeration could itself acquire source data.
    pub(crate) fn constraint_base_table(
        &self,
        table: &str,
        geometry: &str,
    ) -> Result<Option<String>, DataError> {
        self.run(|conn| {
            let mut catalogs = conn.prepare(
                "SELECT database_name, database_oid, type \
                 FROM system.main.duckdb_databases() WHERE NOT internal LIMIT 2",
            )?;
            let mut rows = catalogs.query([])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            let name: String = row.get(0)?;
            let oid: i64 = row.get(1)?;
            let kind: String = row.get(2)?;
            if name != self.project_catalog.name
                || oid != self.project_catalog.oid
                || kind != "duckdb"
                || rows.next()?.is_some()
            {
                return Ok(None);
            }
            let mut tables = conn.prepare(
                "SELECT database_name, schema_name, table_name \
                 FROM system.main.duckdb_tables() \
                 WHERE database_name = ? AND database_oid = ? AND schema_name = 'main' \
                 AND table_name = ? AND NOT internal AND NOT temporary LIMIT 2",
            )?;
            let mut rows = tables.query(duckdb::params![name, oid, table])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            let names = [row.get::<_, String>(0)?, row.get(1)?, row.get(2)?];
            if rows.next()?.is_some() {
                return Ok(None);
            }
            let qualified = names
                .iter()
                .map(|name| quote_ident(name))
                .collect::<Vec<_>>()
                .join(".");
            // Do not use duckdb_columns(): it can bind unrelated views while
            // enumerating them. The pinned target-only pragma reads column
            // definitions without evaluating generated/default expressions.
            let mut columns = conn.prepare(
                "SELECT name, dflt_value FROM system.main.pragma_table_info(?) \
                 WHERE name = ? OR system.main.lower(name) = 'rowid' LIMIT 3",
            )?;
            let mut rows = columns.query(duckdb::params![qualified, geometry])?;
            let mut found_geometry = false;
            let mut count = 0;
            while let Some(row) = rows.next()? {
                count += 1;
                let name: String = row.get(0)?;
                let expression: Option<String> = row.get(1)?;
                if expression.is_some() || count > 2 {
                    return Ok(None);
                }
                found_geometry |= name == geometry;
            }
            Ok(found_geometry.then_some(qualified))
        })
    }

    /// The project's tables, without the [generalized
    /// copies](Self::generalized_source) the engine keeps beside them.
    pub fn list_tables(&self) -> Result<Vec<TableInfo>, DataError> {
        self.run(|conn| {
            let mut stmt = conn.prepare(
                "SELECT table_name, estimated_size FROM duckdb_tables() \
                 WHERE NOT internal AND database_name = current_database() ORDER BY table_name",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(TableInfo {
                    name: r.get(0)?,
                    estimated_rows: r.get(1)?,
                })
            })?;
            rows.collect::<duckdb::Result<Vec<_>>>()
        })
        .map(|tables| {
            // Generalized copies (#11) are the engine's, not the project's.
            tables
                .into_iter()
                .filter(|t| {
                    !generalization::is_derived(&t.name)
                        && !t.name.starts_with("__carto_gpx_")
                        && !t.name.starts_with("__carto_refresh_")
                })
                .collect()
        })
    }

    pub fn describe(&self, table: &str) -> Result<Vec<ColumnInfo>, DataError> {
        self.run(|conn| {
            let mut stmt = conn.prepare(
                "SELECT column_name, data_type FROM duckdb_columns() \
                 WHERE table_name = ? AND database_name = current_database() ORDER BY column_index",
            )?;
            let rows = stmt.query_map([table], |r| {
                Ok(ColumnInfo {
                    name: r.get(0)?,
                    data_type: r.get(1)?,
                })
            })?;
            rows.collect()
        })
    }

    pub fn geometry_column(&self, table: &str) -> Result<Option<String>, DataError> {
        Ok(self
            .describe(table)?
            .into_iter()
            .find(|c| is_geometry_type(&c.data_type))
            .map(|c| c.name))
    }

    /// The CRS DuckDB spatial records on a typed geometry column
    /// (`GEOMETRY('EPSG:4326')`), if any.
    pub fn geometry_crs(
        &self,
        table: &str,
        geometry_column: &str,
    ) -> Result<Option<String>, DataError> {
        Ok(self
            .describe(table)?
            .into_iter()
            .find(|c| c.name == geometry_column)
            .and_then(|c| parse_geometry_crs(&c.data_type)))
    }

    pub fn row_count(&self, table: &str) -> Result<i64, DataError> {
        let sql = format!("SELECT count(*) FROM {}", quote_ident(table));
        self.run(|conn| conn.query_row(&sql, [], |r| r.get(0)))
    }

    /// Import any OGR-readable vector file, or a GeoParquet file
    /// (`.parquet`, `.geoparquet`), into `table` (replacing it) and build an
    /// R-tree index on its geometry column.
    ///
    /// The table has the source's columns with the types its reader gives
    /// them (GDAL's `Integer` is `INTEGER`, `Integer64` `BIGINT`, `Real`
    /// `DOUBLE`; a GeoJSON property is `Real` when any feature's value has a
    /// fraction, as one of Natural Earth's `POP_EST` does), and the geometry
    /// column is typed with the source's CRS when it has one,
    /// `GEOMETRY('EPSG:4326')`. `ST_Read` puts a feature id column first: the
    /// format's own (a GeoPackage's `fid`) is kept, and the `OGC_FID` it
    /// makes up for a format without one is
    /// [dropped](Self::drop_row_number_fid) when it only numbers the rows.
    /// The engine's feature id is the `rowid` either way.
    ///
    /// The table's [generalized copies](Self::generalized_source) are
    /// dropped once it is replaced, so a re-import never draws the old
    /// geometry. The file is read without the lock copies are made under,
    /// so renders, of this project or another, go on meanwhile; a copy a
    /// render makes of the old table while the file is read is dropped
    /// with the others.
    pub fn import_vector(&self, path: &Path, table: &str) -> Result<ImportSummary, DataError> {
        self.import_vector_window(path, table, None)
    }

    /// For a verified single-geometry source, skip rows with disjoint
    /// envelopes before building its table and R-tree. The caller still
    /// applies the exact area filter to this superset of candidates.
    pub fn import_vector_window(
        &self,
        path: &Path,
        table: &str,
        bounds: Option<Bbox>,
    ) -> Result<ImportSummary, DataError> {
        crate::vector::guard_kml(path)?;
        check_user_identifier(table)?;
        let t = quote_ident(table);
        let p = quote_literal(&path.to_string_lossy());
        // DuckDB spatial's GDAL has no Parquet driver; DuckDB reads GeoParquet
        // itself, typing the geometry column with the file's CRS.
        let parquet = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            e.eq_ignore_ascii_case("parquet") || e.eq_ignore_ascii_case("geoparquet")
        });
        let reader = if parquet { "read_parquet" } else { "ST_Read" };
        // Check the reader's schema before replacing a table. A rejected
        // source must leave an earlier import and its generalized copies
        // intact. DESCRIBE binds the source without materializing its rows.
        let columns: Vec<String> = self.run(|conn| {
            let mut stmt = conn.prepare(&format!("DESCRIBE SELECT * FROM {reader}({p})"))?;
            stmt.query_map([], |r| r.get(0))?.collect()
        })?;
        for column in columns {
            check_user_identifier(&column)?;
        }
        let window = match bounds {
            Some(b) if b.is_valid() => format!(
                " WHERE ST_Intersects_Extent(geom, ST_MakeEnvelope({}, {}, {}, {}))",
                b.min_x, b.min_y, b.max_x, b.max_y
            ),
            Some(_) => return Err(DataError::Other("Invalid vector window".into())),
            None => String::new(),
        };
        self.execute_batch(&format!(
            "CREATE OR REPLACE TABLE {t} AS SELECT * FROM {reader}({p}){window};"
        ))?;
        {
            // After the table is replaced, under the lock copies are made
            // under: a copy of the old table goes, even one a render thread
            // was making while the file was read, and the next render makes
            // it again from the new table.
            let mut known = generalized_state();
            known.forget(self.id, table);
            self.drop_generalized(table)?;
        }
        if !parquet {
            self.drop_row_number_fid(table)?;
        }
        let rows = self.row_count(table)?;
        let geometry_column = self.geometry_column(table)?;
        let crs = match &geometry_column {
            Some(g) => self.geometry_crs(table, g)?,
            None => None,
        };
        let (extent, geometry_type) = match &geometry_column {
            Some(g) => {
                let gq = quote_ident(g);
                let idx = quote_ident(&format!("{table}_{g}_rtree"));
                self.execute_batch(&format!(
                    "CREATE INDEX IF NOT EXISTS {idx} ON {t} USING RTREE ({gq});"
                ))?;
                (self.extent(table, g)?, self.geometry_type(table, g)?)
            }
            None => (None, None),
        };
        let resolved_source_crs = crs
            .clone()
            .or_else(|| crate::vector_crs(path).map(|crs| crs.to_auth_string()));
        let diagnostics = self.imported_table_diagnostics(
            table,
            geometry_column.as_deref(),
            rows,
            resolved_source_crs.as_deref(),
        )?;
        Ok(ImportSummary {
            table: table.to_string(),
            rows,
            geometry_column,
            crs,
            extent,
            geometry_type,
            resolved_source_crs,
            diagnostics,
        })
    }

    /// Drop every [generalized copy](Self::generalized_source) of `table`.
    fn drop_generalized(&self, table: &str) -> Result<(), DataError> {
        let derived: Vec<String> = self.run(|conn| {
            let mut stmt = conn.prepare(
                "SELECT table_name FROM duckdb_tables() \
                 WHERE NOT internal AND database_name = current_database() \
                 AND starts_with(table_name, ?)",
            )?;
            let rows = stmt.query_map([table], |r| r.get::<_, String>(0))?;
            rows.collect()
        })?;
        for name in derived
            .iter()
            .filter(|n| generalization::is_derived_from(n, table))
        {
            self.execute_batch(&format!("DROP TABLE IF EXISTS {};", quote_ident(name)))?;
        }
        Ok(())
    }

    /// Whether the database has a table called `name`.
    fn has_table(&self, name: &str) -> Result<bool, DataError> {
        self.run(|conn| {
            conn.query_row(
                "SELECT count(*) > 0 FROM duckdb_tables() \
                 WHERE database_name = current_database() AND table_name = ?",
                [name],
                |r| r.get(0),
            )
        })
    }

    /// The table to read `table`'s geometry from for a map at
    /// 1 : `scale_denominator` (#11): its [generalized
    /// copy](Self::generalized_source) for the scale's
    /// [bucket](generalization::bucket), made if need be, or `None` to read
    /// the table itself. That is when the scale is large (zoomed in), when
    /// the unit of `source_crs`, the CRS of the geometry column, is unknown
    /// ([`bucket_tolerance`](generalization::bucket_tolerance)), and for a
    /// table of points (its first feature's type, as
    /// [`geometry_type`](Self::geometry_type) reads it), which simplifying
    /// would leave as they are. What it learns of a table is kept for the
    /// process until the table is imported again, so once the copy is made
    /// a render asks the database nothing more.
    pub fn generalized_for_scale(
        &self,
        table: &str,
        geometry_column: &str,
        source_crs: &str,
        scale_denominator: f64,
    ) -> Result<Option<String>, DataError> {
        let Some(bucket) = generalization::bucket(scale_denominator) else {
            return Ok(None);
        };
        let Some(tolerance) = generalization::bucket_tolerance(bucket, source_crs) else {
            return Ok(None);
        };
        if self.export_rows.is_some() {
            let kind = self.geometry_type(table, geometry_column)?;
            if matches!(kind.as_deref(), Some("POINT" | "MULTIPOINT")) {
                return Ok(None);
            }
            // A private view uses the exact same simplification equation from
            // this read transaction. Never call generalized_source here: its
            // BEGIN/COMMIT/cache publication would end or contaminate the
            // coherent export snapshot and the live document's cache registry.
            use std::hash::{Hash, Hasher};
            let mut hash = std::hash::DefaultHasher::new();
            (table, geometry_column, bucket, tolerance.to_bits()).hash(&mut hash);
            let name = format!("__carto_export_generalized_{:016x}", hash.finish());
            self.conn.execute_batch(&format!("CREATE TEMP VIEW IF NOT EXISTS {} AS SELECT rowid AS rowid, ST_SimplifyPreserveTopology({},CAST({tolerance:e} AS DOUBLE)) AS {GEN_GEOM} FROM {}",quote_ident(&name),quote_ident(geometry_column),quote_ident(table)))?;
            return Ok(Some(name));
        }
        let key = (self.id, table.to_string());
        let (known, epoch) = {
            let state = generalized_state();
            (state.points.get(&key).copied(), state.epoch(&key))
        };
        let points = match known {
            Some(points) => points,
            None => {
                // Read without the lock, as it reads the table.
                let kind = self.geometry_type(table, geometry_column)?;
                let points = matches!(kind.as_deref(), Some("POINT" | "MULTIPOINT"));
                let mut state = generalized_state();
                if state.epoch(&key) == epoch {
                    state.points.insert(key, points);
                }
                points
            }
        };
        if points {
            return Ok(None);
        }
        self.generalized_source(table, geometry_column, bucket, tolerance)
            .map(Some)
    }

    /// The name of `table`'s copy generalized at `bucket`,
    /// `<table>__gen<bucket>` ([`derived_table_name`](generalization::derived_table_name)),
    /// made if it does not exist yet: the table's `rowid` as a column
    /// `rowid` and its geometry simplified to `tolerance` (in the units of the
    /// geometry column's CRS, [`bucket_tolerance`](generalization::bucket_tolerance))
    /// by `ST_SimplifyPreserveTopology`, which never collapses a feature to
    /// nothing, as [`GEN_GEOM`], with an R-tree index on it. Only those two
    /// columns are kept, so a wide table is not copied per bucket; a render
    /// joins the copy to the table by feature id
    /// ([`TableSource::generalized`]).
    ///
    /// Render threads, each with a connection of its own, may want the same
    /// copy at once: a lock held across the process makes it once, and
    /// copies known to exist are remembered, so asking again runs nothing.
    /// The copies live in the project database and are saved with it. They
    /// are disposable: deleting one costs one rebuild.
    /// [`import_vector`](Self::import_vector) drops a table's copies when
    /// it replaces the table.
    pub fn generalized_source(
        &self,
        table: &str,
        geometry_column: &str,
        bucket: u8,
        tolerance: f64,
    ) -> Result<String, DataError> {
        let name = generalization::derived_table_name(table, bucket);
        let key = (self.id, name.clone());
        let mut known = generalized_state();
        if known.tables.contains(&key) {
            return Ok(name);
        }
        let (t, g, n) = (
            quote_ident(table),
            quote_ident(geometry_column),
            quote_ident(&name),
        );
        let mut exists = self.has_table(&name)?;
        if exists {
            // COPY FROM DATABASE compacts implicit rowids after an area filter.
            // The cached geometry has *explicit* ids and keeps the old gaps.
            // Trust a persisted copy only for equal, dense domains. This check
            // runs once per opened database and bucket, never per frame.
            let sql = format!(
                "SELECT a.len = b.len AND (a.len = 0 OR \
                 (a.lo = 0 AND b.lo = 0 AND a.hi = a.len - 1 AND b.hi = b.len - 1)) \
                 FROM (SELECT count(*) AS len, min(rowid) AS lo, max(rowid) AS hi FROM {t}) a, \
                      (SELECT count(*) AS len, min(rowid) AS lo, max(rowid) AS hi FROM {n}) b"
            );
            let reusable: bool = self.run(|conn| conn.query_row(&sql, [], |row| row.get(0)))?;
            if !reusable {
                let columns = self.describe(&name)?;
                if !columns
                    .iter()
                    .map(|c| c.name.as_str())
                    .eq(["rowid", GEN_GEOM])
                {
                    return Err(DataError::Other(
                        "Unexpected generalized geometry columns".into(),
                    ));
                }
                // Remove only the disposable copy. A failed rebuild must
                // never leave the stale geometry available to the fallback.
                self.execute_batch(&format!("DROP TABLE {n}"))?;
                exists = false;
            }
        }
        if !exists {
            let idx = quote_ident(&format!("{name}_rtree"));
            let create = format!(
                "BEGIN TRANSACTION;\n\
                 CREATE TABLE {n} AS SELECT rowid AS rowid, \
                 ST_SimplifyPreserveTopology({g}, CAST({tolerance:e} AS DOUBLE)) AS {GEN_GEOM} \
                 FROM {t};\n\
                 CREATE INDEX {idx} ON {n} USING RTREE ({GEN_GEOM});\n\
                 COMMIT;"
            );
            if let Err(e) = self.execute_batch(&create) {
                // Leave no transaction open behind the failure.
                let _ = self.conn.execute_batch("ROLLBACK;");
                self.recover();
                if !self.has_table(&name).unwrap_or(false) {
                    return Err(e);
                }
            }
        }
        known.tables.insert(key);
        Ok(name)
    }

    /// Drop the `OGC_FID` column `ST_Read` adds for a format with no feature
    /// id of its own (GeoJSON, Shapefile, FlatGeobuf, CSV) when all it holds
    /// is the row number, from 0 or 1 as the driver counts: it says nothing
    /// the `rowid` does not. It is kept when it holds ids from the source,
    /// GeoJSON features' integer `id`s. Returns whether it was dropped.
    fn drop_row_number_fid(&self, table: &str) -> Result<bool, DataError> {
        const FID: &str = "OGC_FID";
        if !self.describe(table)?.iter().any(|c| c.name == FID) {
            return Ok(false);
        }
        let (t, f) = (quote_ident(table), quote_ident(FID));
        let sql = format!(
            "SELECT count(*) = 0 OR (count(DISTINCT {f} - rowid) = 1 AND min({f}) IN (0, 1)) \
             FROM {t}"
        );
        let row_number: bool = self.run(|conn| conn.query_row(&sql, [], |r| r.get(0)))?;
        if row_number {
            self.execute_batch(&format!("ALTER TABLE {t} DROP COLUMN {f};"))?;
        }
        Ok(row_number)
    }

    /// Extent of a geometry column in its own CRS.
    pub fn extent(&self, table: &str, geometry_column: &str) -> Result<Option<Bbox>, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let sql = format!(
            "SELECT min(ST_XMin({g})), min(ST_YMin({g})), max(ST_XMax({g})), max(ST_YMax({g})) FROM {t}"
        );
        let r: (Option<f64>, Option<f64>, Option<f64>, Option<f64>) = self.run(|conn| {
            conn.query_row(&sql, [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
        })?;
        Ok(match r {
            (Some(a), Some(b), Some(c), Some(d)) => Some(Bbox::new(a, b, c, d)),
            _ => None,
        })
    }

    /// Delete the rows of `table` whose geometry does not intersect the
    /// lon/lat rectangle `bounds` (`[west, south, east, north]`, EPSG:4326),
    /// tested in the column's CRS `crs` (the rectangle is transformed when
    /// that is not EPSG:4326, by its four corners, which is approximate for
    /// a projected CRS); returns the rows left. This selects rows; it does
    /// not cut geometry, so a feature crossing the boundary is kept whole.
    /// An acquisition filters its private working copy with it (#336); a
    /// row with no geometry is outside every area.
    pub fn clip_to_lonlat(
        &self,
        table: &str,
        geometry_column: &str,
        crs: &str,
        bounds: [f64; 4],
    ) -> Result<i64, DataError> {
        if bounds.iter().any(|v| !v.is_finite()) || bounds[0] >= bounds[2] || bounds[1] >= bounds[3]
        {
            return Err(DataError::Other(
                "the clip area is not a lon/lat rectangle".into(),
            ));
        }
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let envelope = format!(
            "ST_MakeEnvelope({}, {}, {}, {})",
            bounds[0], bounds[1], bounds[2], bounds[3]
        );
        let envelope = transform_sql(&envelope, "EPSG:4326", crs);
        self.execute_batch(&format!(
            "DELETE FROM {t} WHERE {g} IS NULL OR NOT ST_Intersects({g}::GEOMETRY, {envelope});"
        ))?;
        self.row_count(table)
    }

    /// Native coordinates including Z and M, without a display transformation.
    pub fn measurement_feature(
        &self,
        table: &str,
        geometry_column: &str,
        rowid: i64,
    ) -> Result<Option<Vec<u8>>, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let sql = format!(
            "SELECT CASE WHEN octet_length(wkb)>4194304 THEN error('measurement geometry exceeds 4 MiB') ELSE wkb END FROM (SELECT ST_AsWKB({g}::GEOMETRY) AS wkb FROM {t} WHERE rowid=? AND {g} IS NOT NULL)"
        );
        self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(duckdb::params![rowid])?;
            Ok(match rows.next()? {
                Some(r) => Some(r.get(0)?),
                None => None,
            })
        })
    }

    /// The geometry of the row `rowid` of `table` in lon/lat (#778): its
    /// `ST_GeometryType` (`LINESTRING`, `MULTIPOLYGON`, …) and its
    /// well-known text in EPSG:4326, longitude first, transformed from the
    /// column's CRS `source_crs`. `None` when there is no such row or it has
    /// no geometry. The row id is a bound parameter.
    pub fn feature_geometry_lonlat(
        &self,
        table: &str,
        geometry_column: &str,
        rowid: i64,
        source_crs: &str,
    ) -> Result<Option<(String, String)>, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let lonlat = transform_sql(&format!("{g}::GEOMETRY"), source_crs, "EPSG:4326");
        let sql = format!(
            "SELECT ST_GeometryType(g)::VARCHAR, ST_AsText(g) FROM \
             (SELECT {lonlat} AS g FROM {t} WHERE rowid = ? AND {g} IS NOT NULL) \
             WHERE NOT ST_IsEmpty(g)"
        );
        self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(duckdb::params![rowid])?;
            Ok(match rows.next()? {
                Some(r) => Some((r.get(0)?, r.get(1)?)),
                None => None,
            })
        })
    }

    /// The buffer of the lon/lat line `line_wkt` by `distance_m` metres
    /// (#778): its well-known text in lon/lat, its area in square metres and
    /// its envelope `[west, south, east, north]`. The line is buffered in an
    /// azimuthal equidistant projection centred on its envelope
    /// ([`aeqd_at`]), where distances from the centre are true and nearby
    /// ones nearly so, eight segments to a quarter circle; the area is
    /// measured there. `None` when the buffer is empty or does not map back.
    pub fn lonlat_corridor(
        &self,
        line_wkt: &str,
        distance_m: f64,
    ) -> Result<Option<(String, f64, [f64; 4])>, DataError> {
        if !distance_m.is_finite() || distance_m <= 0.0 {
            return Err(DataError::Other(
                "the corridor distance must be a positive number of metres".into(),
            ));
        }
        let Some(aeqd) = self.aeqd_for(line_wkt)? else {
            return Ok(None);
        };
        let shape = format!("ST_GeomFromText({})", quote_literal(line_wkt));
        let local = transform_sql(&shape, "EPSG:4326", &aeqd);
        let sql = format!(
            "SELECT ST_AsText(w), ST_Area(b), ST_XMin(w), ST_YMin(w), ST_XMax(w), ST_YMax(w) \
             FROM (SELECT b, {} AS w FROM (SELECT ST_Buffer({local}, {distance_m}, 8) AS b)) \
             WHERE NOT ST_IsEmpty(w)",
            transform_sql("b", &aeqd, "EPSG:4326")
        );
        let row: Option<(String, f64, f64, f64, f64, f64)> = self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            Ok(match rows.next()? {
                Some(r) => Some((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                )),
                None => None,
            })
        })?;
        Ok(row
            .map(|(wkt, m2, w, s, e, n)| (wkt, m2, [w, s, e, n]))
            .filter(|(_, m2, b)| m2.is_finite() && b.iter().all(|v| v.is_finite())))
    }

    /// The area in square metres and the envelope `[west, south, east,
    /// north]` of the lon/lat shape `wkt` (#778), measured in an azimuthal
    /// equidistant projection centred on its envelope ([`aeqd_at`]). `None`
    /// for an empty shape.
    pub fn lonlat_shape_measure(&self, wkt: &str) -> Result<Option<(f64, [f64; 4])>, DataError> {
        let Some(aeqd) = self.aeqd_for(wkt)? else {
            return Ok(None);
        };
        let shape = format!("ST_GeomFromText({})", quote_literal(wkt));
        let sql = format!(
            "SELECT ST_Area({}), ST_XMin(g), ST_YMin(g), ST_XMax(g), ST_YMax(g) \
             FROM (SELECT {shape} AS g) WHERE NOT ST_IsEmpty(g)",
            transform_sql("g", "EPSG:4326", &aeqd)
        );
        let row: Option<(f64, f64, f64, f64, f64)> = self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            Ok(match rows.next()? {
                Some(r) => Some((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                None => None,
            })
        })?;
        Ok(row
            .map(|(m2, w, s, e, n)| (m2, [w, s, e, n]))
            .filter(|(m2, b)| m2.is_finite() && b.iter().all(|v| v.is_finite())))
    }

    /// The lon/lat shape `wkt` in `crs` (#778): its envelope there and
    /// every ring (outer and inner, of every part) as `[x, y]` points, what
    /// the app outlines over its coverage preview. `None` for an empty shape
    /// or one that does not map into `crs`.
    pub fn lonlat_shape_in_crs(
        &self,
        wkt: &str,
        crs: &str,
    ) -> Result<Option<(Bbox, Vec<Ring>)>, DataError> {
        let shape = format!("ST_GeomFromText({})", quote_literal(wkt));
        let sql = format!(
            "SELECT ST_AsGeoJSON(g), ST_XMin(g), ST_YMin(g), ST_XMax(g), ST_YMax(g) \
             FROM (SELECT {} AS g) WHERE NOT ST_IsEmpty(g)",
            transform_sql(&shape, "EPSG:4326", crs)
        );
        let row: Option<(String, f64, f64, f64, f64)> = self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            Ok(match rows.next()? {
                Some(r) => Some((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                None => None,
            })
        })?;
        let Some((json, min_x, min_y, max_x, max_y)) = row else {
            return Ok(None);
        };
        let extent = Bbox::new(min_x, min_y, max_x, max_y);
        let value: serde_json::Value = serde_json::from_str(&json)
            .map_err(|e| DataError::Other(format!("the shape's GeoJSON: {e}")))?;
        let mut rings = Vec::new();
        collect_rings(&value["coordinates"], &mut rings);
        let finite = rings
            .iter()
            .flatten()
            .all(|p| p.iter().all(|v| v.is_finite()));
        Ok((finite && extent.is_valid() && !rings.is_empty()).then_some((extent, rings)))
    }

    /// Delete the rows of `table` whose geometry does not intersect the
    /// lon/lat shape `wkt` (a `POLYGON` or `MULTIPOLYGON`, EPSG:4326),
    /// tested in the column's CRS `crs` (the shape is transformed vertex by
    /// vertex); returns the rows left (#778). With `cut`, each remaining
    /// geometry is then cut to the shape (`ST_Intersection`), keeping its
    /// dimension (a collection the cut leaves is reduced to the original's
    /// points, lines or polygons), and rows the cut leaves empty or of a
    /// lower dimension (a line that only touches the shape) are deleted. Without it a feature crossing the boundary is kept whole, as
    /// [`Self::clip_to_lonlat`] keeps it. A row with no geometry is outside
    /// every area.
    pub fn clip_to_lonlat_shape(
        &self,
        table: &str,
        geometry_column: &str,
        crs: &str,
        wkt: &str,
        cut: bool,
    ) -> Result<i64, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let shape = format!("ST_GeomFromText({})", quote_literal(wkt));
        let shape = transform_sql(&shape, "EPSG:4326", crs);
        let valid: bool = self.run(|conn| {
            conn.query_row(
                &format!(
                    "SELECT ST_Dimension(s) = 2 AND NOT ST_IsEmpty(s) FROM (SELECT {shape} AS s)"
                ),
                [],
                |r| r.get(0),
            )
        })?;
        if !valid {
            return Err(DataError::Other(
                "the clip area is not a lon/lat polygon".into(),
            ));
        }
        self.execute_batch(&format!(
            "DELETE FROM {t} WHERE {g} IS NULL OR NOT ST_Intersects({g}::GEOMETRY, {shape});"
        ))?;
        if cut {
            // The shape is transformed once and each crossing row's
            // intersection computed once, in the subquery; the CASE only
            // reads its columns.
            self.execute_batch(&format!(
                "UPDATE {t} SET {g} = CASE \
                 WHEN ST_GeometryType(x.c)::VARCHAR = 'GEOMETRYCOLLECTION' \
                 THEN ST_CollectionExtract(x.c, x.d + 1) \
                 WHEN ST_Dimension(x.c) = x.d THEN x.c \
                 ELSE NULL END \
                 FROM (\
                   WITH s AS MATERIALIZED (SELECT {shape} AS shape) \
                   SELECT r.rowid AS id, ST_Intersection(r.{g}::GEOMETRY, s.shape) AS c, \
                          ST_Dimension(r.{g}::GEOMETRY) AS d \
                   FROM {t} AS r, s WHERE NOT ST_Within(r.{g}::GEOMETRY, s.shape)\
                 ) AS x \
                 WHERE {t}.rowid = x.id;\
                 DELETE FROM {t} WHERE {g} IS NULL OR ST_IsEmpty({g}::GEOMETRY);"
            ))?;
        }
        self.row_count(table)
    }

    /// [`aeqd_at`] the centre of the envelope of the lon/lat shape `wkt`;
    /// `None` for an empty shape.
    fn aeqd_for(&self, wkt: &str) -> Result<Option<String>, DataError> {
        let sql = format!(
            "SELECT (ST_XMin(g) + ST_XMax(g)) / 2, (ST_YMin(g) + ST_YMax(g)) / 2 \
             FROM (SELECT ST_GeomFromText({}) AS g) WHERE NOT ST_IsEmpty(g)",
            quote_literal(wkt)
        );
        let centre: Option<(f64, f64)> = self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            Ok(match rows.next()? {
                Some(r) => Some((r.get(0)?, r.get(1)?)),
                None => None,
            })
        })?;
        Ok(centre
            .filter(|(lon, lat)| lon.is_finite() && lat.is_finite())
            .map(|(lon, lat)| aeqd_at(lon, lat)))
    }

    /// Check that `ST_Transform`, which uses DuckDB's own PROJ, can project
    /// into `crs`. GDAL accepts spellings that PROJ does not (`EPSGA:4326`,
    /// `CRS:84`, `osgb:BNG`), so a CRS that passes
    /// [`validate_crs`](crate::validate_crs) can still fail here. Transforming
    /// an empty point builds the transformation without depending on where
    /// any coordinate falls.
    pub fn check_crs(&self, crs: &str) -> Result<(), DataError> {
        // A literal, like `transform_expr`, rather than a bound parameter or a
        // `'POINT EMPTY'::GEOMETRY` cast: before #95 was fixed DuckDB failed
        // either of those inside `ST_Transform` in the binaries that link
        // Skia, even for a valid CRS. Both work now (`carto-session` tests
        // them); the literal stays, as it needs neither.
        let sql = format!(
            "SELECT ST_Transform(ST_GeomFromText('POINT EMPTY'), 'EPSG:4326', {}, true) IS NULL",
            quote_literal(crs)
        );
        self.run(|conn| conn.query_row(&sql, [], |_| Ok(())))
            .map_err(|_| DataError::invalid_crs(crs, "DuckDB spatial cannot project into it"))
    }

    /// The extent of the whole globe in `target_crs`, as far as the map can
    /// show it: a WGS 84 polygon of the world, its edges a degree apart,
    /// [clipped](clip_expr) to the projection's domain and reprojected.
    /// `None` when nothing of it survives. What a map with no data shows.
    pub fn world_extent(&self, target_crs: &str) -> Result<Option<Bbox>, DataError> {
        let mut ring = Vec::with_capacity(4 * 360 + 1);
        let step = |from: f64, to: f64| {
            let n = (to - from).abs().round() as i32;
            (0..n).map(move |i| from + f64::from(i) * (to - from).signum())
        };
        ring.extend(step(-180.0, 180.0).map(|x| (x, -90.0)));
        ring.extend(step(-90.0, 90.0).map(|y| (180.0, y)));
        ring.extend(step(180.0, -180.0).map(|x| (x, 90.0)));
        ring.extend(step(90.0, -90.0).map(|y| (-180.0, y)));
        ring.push((-180.0, -90.0));
        let wkt = format!(
            "POLYGON (({}))",
            ring.iter()
                .map(|(x, y)| format!("{x} {y}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let geom = format!("ST_GeomFromText({})", quote_literal(&wkt));
        let expr = transform_expr(&geom, "EPSG:4326", target_crs);
        let sql = format!(
            "SELECT ST_XMin(g), ST_YMin(g), ST_XMax(g), ST_YMax(g) \
             FROM (SELECT {expr} AS g) WHERE NOT ST_IsEmpty(g)"
        );
        let r: Option<(f64, f64, f64, f64)> = self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            Ok(match rows.next()? {
                Some(r) => Some((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                None => None,
            })
        })?;
        Ok(r.map(|(a, b, c, d)| Bbox::new(a, b, c, d))
            .filter(|b| {
                [b.min_x, b.min_y, b.max_x, b.max_y]
                    .iter()
                    .all(|v| v.is_finite())
            })
            .filter(Bbox::is_valid))
    }

    /// Extent of a geometry column after reprojection to `target_crs`: of
    /// what the map shows, so a geographic layer is [clipped](clip_expr)
    /// to the projection's domain first and features outside it count for
    /// nothing.
    pub fn extent_transformed(
        &self,
        table: &str,
        geometry_column: &str,
        source_crs: &str,
        target_crs: &str,
    ) -> Result<Option<Bbox>, DataError> {
        if source_crs == target_crs {
            return self.extent(table, geometry_column);
        }
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let expr = transform_expr(&g, source_crs, target_crs);
        let sql = format!(
            "SELECT min(ST_XMin(g)), min(ST_YMin(g)), max(ST_XMax(g)), max(ST_YMax(g)) \
             FROM (SELECT {expr} AS g FROM {t}) WHERE NOT ST_IsEmpty(g)"
        );
        let r: (Option<f64>, Option<f64>, Option<f64>, Option<f64>) = self.run(|conn| {
            conn.query_row(&sql, [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
        })?;
        Ok(match r {
            (Some(a), Some(b), Some(c), Some(d)) if a.is_finite() && d.is_finite() => {
                Some(Bbox::new(a, b, c, d))
            }
            _ => None,
        })
    }

    pub fn geometry_type(
        &self,
        table: &str,
        geometry_column: &str,
    ) -> Result<Option<String>, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let sql = format!(
            "SELECT CAST(ST_GeometryType({g}) AS VARCHAR) FROM {t} WHERE {g} IS NOT NULL LIMIT 1"
        );
        self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            Ok(match rows.next()? {
                Some(r) => Some(r.get::<_, String>(0)?),
                None => None,
            })
        })
    }

    /// Every geometry type in a geometry column, e.g. `["MULTIPOLYGON",
    /// "POINT", "POLYGON"]`, sorted; empty when it holds no geometry. One
    /// scan of the table: what an import runs to pick a default style.
    pub fn geometry_types(
        &self,
        table: &str,
        geometry_column: &str,
    ) -> Result<Vec<String>, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let sql = format!(
            "SELECT DISTINCT CAST(ST_GeometryType({g}) AS VARCHAR) AS t FROM {t} \
             WHERE {g} IS NOT NULL ORDER BY t"
        );
        self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect()
        })
    }

    /// Run one read-only `SELECT` over the project's tables
    /// and return one JSON object per row (column names as keys).
    ///
    /// The CLI (`carto sql`) and #505's `data.database.query` expose this
    /// query, so it passes the one SQL guard ([`one_select`]): an injected
    /// second statement must not create tables or columns behind the
    /// mutation APIs' checks, and a read of a file (`read_csv('/etc/passwd')`,
    /// `FROM '/etc/passwd'`), a URL or another database is refused before
    /// anything runs (#322).
    pub fn query_json(&self, sql: &str) -> Result<Vec<String>, DataError> {
        self.query_json_classified(sql)
            .map_err(QueryJsonError::into_inner)
    }

    /// The same guarded query as [`Self::query_json`], retaining the distinction
    /// between guard/parse/bind refusals and database/execution failures (#615).
    pub fn query_json_classified(&self, sql: &str) -> Result<Vec<String>, QueryJsonError> {
        let inner = sql.trim().trim_end_matches(';');
        let wrapped = format!("SELECT to_json(q) FROM ({inner}) q");
        // The project's tables and the engine's generalized copies of them
        // (#11): rows of the document, never a file or another database.
        let tables: Vec<String> = self
            .run(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT table_name FROM duckdb_tables() \
                 WHERE NOT internal AND database_name = current_database()",
                )?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                rows.collect()
            })
            .map_err(QueryJsonError::Failed)?;
        let names: Vec<&str> = tables.iter().map(String::as_str).collect();
        one_select(
            self.parser().map_err(QueryJsonError::Failed)?,
            &wrapped,
            0,
            &names,
        )
        .map_err(QueryJsonError::guard)?;
        // Keep preparation distinct from execution: user data returned by error()
        // may contain parser-looking words, but cannot turn an execution failure
        // into an input refusal. Drop the statement before connection recovery.
        let result = (|| {
            let mut stmt = self
                .conn
                .prepare(&wrapped)
                .map_err(QueryJsonError::prepare)?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|error| QueryJsonError::Failed(error.into()))?;
            rows.collect::<duckdb::Result<Vec<_>>>()
                .map_err(|error| QueryJsonError::Failed(error.into()))
        })();
        if result.is_err() {
            self.recover();
        }
        result
    }

    /// Validate one read-only query of `tables` before preparing user SQL
    /// ([`one_select`]).
    pub(crate) fn check_select(&self, sql: &str, tables: &[&str]) -> Result<(), DataError> {
        one_select(self.parser()?, sql, 0, tables)
    }

    /// Execute statements that return nothing (DDL, inserts).
    pub fn execute_batch(&self, sql: &str) -> Result<(), DataError> {
        self.run(|conn| conn.execute_batch(sql))
    }

    /// Run a [style-compiled query](crate::style_query::compile): one row per
    /// feature with its geometry and a value for every SQL property.
    ///
    /// Style SQL is user input pasted into the query, so the query runs only
    /// once DuckDB's parser has found it to be exactly one `SELECT`
    /// ([`one_select`]): a filter such as `true) ; DROP TABLE t; SELECT (1`
    /// is an error and nothing of it runs. Preparing the query cannot be the
    /// check, because `Connection::prepare` runs every statement but the
    /// last of a string that holds several. The query is then prepared as
    /// one statement and run with its render parameters bound
    /// ([`CompiledQuery::params`]); it used to run inside DuckDB's `query()`
    /// table function, which allowed one statement only but cannot see
    /// bound parameters. A syntax error comes back as DuckDB's parser words
    /// it, and errors raised while the query is bound (an unknown column) or
    /// runs (a failed cast, `error()`) come back as errors too. Like every
    /// method here it recovers after a failure, so the next query is
    /// unaffected.
    ///
    /// The rows come in table order (by `rowid`, the
    /// [`feature_id`](StyledRow::feature_id)), the order features are drawn
    /// in, later ones on top. A query with a
    /// [window](crate::style_query::RenderParams::window) is answered from
    /// the R-tree index, which yields its rows in the order of the tree, so
    /// they are sorted here: otherwise overlapping features would stack
    /// differently in a view with a window than in one without.
    pub fn query_styled(&self, query: &CompiledQuery) -> Result<Vec<StyledRow>, DataError> {
        let tables: Vec<&str> = query.tables.iter().map(String::as_str).collect();
        one_select(self.parser()?, &query.sql, query.params.len(), &tables)?;
        if self.export_rows.is_some() {
            return self.query_styled_export(query);
        }
        let mut rows: Vec<StyledRow> = self.run(|conn| {
            let mut stmt = prepare_style(conn, query)?;
            let params = duckdb::params_from_iter(&query.params);
            let rows = stmt.query_map(params, |r| {
                let mut values = Vec::with_capacity(query.slots.len());
                for (i, slot) in query.slots.iter().enumerate() {
                    let column = i + 2;
                    values.push(if slot.property.is_text() {
                        r.get::<_, Option<String>>(column)?.map(SlotValue::Text)
                    } else {
                        r.get::<_, Option<f64>>(column)?.map(SlotValue::Number)
                    });
                }
                // Without a geometry where the clip failed (#178); repaired
                // below if it can be.
                let geojson: Option<String> = r.get(1)?;
                Ok(StyledRow {
                    feature_id: r.get(0)?,
                    repair: if geojson.is_none() && query.repair_sql.is_some() {
                        ClipRepair::Skipped
                    } else {
                        ClipRepair::None
                    },
                    geojson: geojson.unwrap_or_default(),
                    values,
                })
            })?;
            rows.collect()
        })?;
        self.repair_clipped(query, &mut rows)?;
        // A table scan gives them in order already.
        if !rows.is_sorted_by_key(|r| r.feature_id) {
            rows.sort_unstable_by_key(|r| r.feature_id);
        }
        Ok(rows)
    }

    /// Give the rows of [`query_styled`](Self::query_styled) whose clip
    /// failed (an invalid geometry GEOS cannot overlay, #178) their geometry
    /// clipped once made valid, by one more query for just those features
    /// ([`CompiledQuery::repair_sql`]), and mark them
    /// [`Repaired`](ClipRepair::Repaired); those that fail even then stay
    /// [`Skipped`](ClipRepair::Skipped). Usually there are none, and no
    /// query runs.
    fn repair_clipped(
        &self,
        query: &CompiledQuery,
        rows: &mut [StyledRow],
    ) -> Result<(), DataError> {
        if self.export_rows.is_some() {
            return self.repair_clipped_export(query, rows);
        }
        let failed: Vec<String> = rows
            .iter()
            .filter(|r| r.repair == ClipRepair::Skipped)
            .map(|r| r.feature_id.to_string())
            .collect();
        let Some(repair_sql) = query.repair_sql.as_deref().filter(|_| !failed.is_empty()) else {
            return Ok(());
        };
        let sql = format!("{repair_sql}({})", failed.join(", "));
        let repaired: std::collections::HashMap<i64, String> = self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            let mut repaired = std::collections::HashMap::new();
            for row in rows {
                if let (id, Some(geojson)) = row? {
                    repaired.insert(id, geojson);
                }
            }
            Ok(repaired)
        })?;
        for row in rows.iter_mut().filter(|r| r.repair == ClipRepair::Skipped) {
            if let Some(geojson) = repaired.get(&row.feature_id) {
                row.geojson = geojson.clone();
                row.repair = ClipRepair::Repaired;
            }
        }
        Ok(())
    }

    /// Check style SQL against `source` without running it: a rule's
    /// `filter`, or one expression for `property` (a colour, a length, a
    /// label's text…), or both. The SQL is compiled into the query a render
    /// with `params` would run ([`probe_rule`], [`compile`]), which is then
    /// checked as [`query_styled`](Self::query_styled) checks it: DuckDB's
    /// parser must find it one `SELECT` ([`one_select`]), and preparing it
    /// binds it (unknown columns, functions and types) without executing
    /// it. A refusal is the [`DataError::Db`] the render would have met,
    /// worded the same: `Binder Error: Referenced column "POP" not found…`,
    /// `Parser Error: …`, `Multiple statements provided`. Errors that only
    /// running the query finds (a cast that fails for some row, `error()`)
    /// pass: nothing runs.
    pub fn check_style_sql(
        &self,
        source: &TableSource,
        params: &RenderParams,
        filter: Option<&str>,
        property: Option<(Property, &str)>,
    ) -> Result<(), DataError> {
        let query = compile(&probe_rule(filter, property), source, params);
        let tables: Vec<&str> = query.tables.iter().map(String::as_str).collect();
        one_select(self.parser()?, &query.sql, query.params.len(), &tables)?;
        self.run(|conn| prepare_style(conn, &query).map(drop))
    }

    /// Check an expression for a new or recomputed column of `table`, the
    /// field calculator's, without running it, and return the DuckDB type
    /// of its value: `DOUBLE` for `POP_EST / ST_Area(geom)` (and `INTEGER`
    /// for a bare `NULL`, as DuckDB types it). With `cast_to`, the value is
    /// cast to that type, which is checked as well, and the type returned is
    /// that one as DuckDB writes it (`DECIMAL(10,2)`). `cast_to` is pasted
    /// into SQL as it is: a type DuckDB named ([`describe`](Self::describe)),
    /// or one [`check_type_name`] has passed.
    ///
    /// The expression is user input pasted into SQL, so it is checked as
    /// style SQL is ([`one_select`]): `SELECT (<expr>\n) AS c FROM <table>`
    /// must be exactly one `SELECT`, so that `1); DROP TABLE t; SELECT (1`
    /// is `Multiple statements provided` and nothing of it runs; the line
    /// break keeps a trailing `--` comment from swallowing the parenthesis.
    /// The statement is then bound (`DESCRIBE`, which plans the query and
    /// runs none of it), which reports unknown columns, functions and
    /// types, and must give one value (`1), (2` gives two). A refusal is a
    /// [`DataError::Db`] worded as DuckDB words its errors. Errors only
    /// running finds (a cast that fails for one row) pass.
    pub fn check_column_expr(
        &self,
        table: &str,
        expr: &str,
        cast_to: Option<&str>,
    ) -> Result<String, DataError> {
        let value = match cast_to {
            Some(data_type) => format!("CAST(({expr}\n) AS {data_type})"),
            None => format!("({expr}\n)"),
        };
        let sql = format!("SELECT {value} AS c FROM {}", quote_ident(table));
        one_select(self.parser()?, &sql, 0, &[table])?;
        let types: Vec<String> = self.run(|conn| {
            let mut stmt = conn.prepare(&format!("DESCRIBE {sql}"))?;
            let rows = stmt.query_map([], |r| r.get::<_, String>("column_type"))?;
            rows.collect()
        })?;
        match <[String; 1]>::try_from(types) {
            Ok([data_type]) => Ok(data_type),
            Err(_) => Err(refusal(ONE_VALUE)),
        }
    }

    /// Materialize values in a private candidate, before ALTER can change
    /// expression semantics. The approved values are retained for Redo.
    pub fn snapshot_column_values(
        &self,
        table: &str,
        expr: &str,
        data_type: &str,
        snapshot: &str,
    ) -> Result<(i64, i64, i64), DataError> {
        if !snapshot.starts_with("__carto_undo_")
            || self
                .describe(table)?
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case("rowid"))
        {
            return Err(refusal(
                "The table must expose its original feature identifiers.",
            ));
        }
        self.check_column_expr(table, expr, Some(data_type))?;
        let query = format!(
            "SELECT rowid AS fid, ({expr}\n) AS v FROM {}",
            quote_ident(table)
        );
        one_select(self.parser()?, &query, 0, &[table])?;
        let snapshot = quote_ident(snapshot);
        self.execute_batch(&format!("CREATE TABLE {snapshot} AS {query}"))?;
        let counts=format!("SELECT count(*),count(*) FILTER(WHERE v IS NULL),
            count(*) FILTER(WHERE v IS NOT NULL AND TRY_CAST(v AS {data_type}) IS NULL),count(DISTINCT fid)
            FROM {snapshot}");
        let (rows, nulls, failed, distinct): (i64, i64, i64, i64) = self.run(|conn| {
            conn.query_row(&counts, [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
        })?;
        if rows != distinct || self.row_count(table)? != rows {
            return Err(refusal(
                "Use an expression with one result for each feature.",
            ));
        }
        Ok((rows, nulls, failed))
    }

    /// Refuse attribute types whose UPDATE can replace rows and change the
    /// feature IDs used by selections and label overrides. Shared by joins
    /// and field-calculator commands, including undo of a deleted column.
    /// Binding a NULL cast resolves aliases without running an expression.
    pub fn check_column_update_type(&self, name: &str, data_type: &str) -> Result<(), DataError> {
        use duckdb::core::LogicalTypeId;
        let sql = format!("SELECT CAST(NULL AS {data_type})");
        one_select(self.parser()?, &sql, 0, &[])?;
        let logical_type = self.run(|conn| Ok(conn.prepare(&sql)?.column_logical_type(0).id()))?;
        if matches!(
            logical_type,
            LogicalTypeId::List
                | LogicalTypeId::Array
                | LogicalTypeId::Struct
                | LogicalTypeId::Map
                | LogicalTypeId::Union
                | LogicalTypeId::Variant
                | LogicalTypeId::Geometry
                | LogicalTypeId::Unsupported
                | LogicalTypeId::Invalid
        ) {
            return Err(DataError::Other(format!(
                "column “{name}” has type {data_type}, which cannot be updated while preserving feature IDs; choose scalar columns instead"
            )));
        }
        Ok(())
    }

    /// Run `sql`, statements that change `table` (`ALTER TABLE`, `UPDATE`),
    /// as one transaction: all of it or, when a statement fails, none.
    ///
    /// DuckDB refuses some `ALTER TABLE`s on a table with an index, and
    /// every imported table has an R-tree index on its geometry: DuckDB 1.5
    /// adds a column to such a table, but dropping one is a `Dependency
    /// Error`, or, for a column before the indexed one, `Cannot drop this
    /// column: an index depends on a column after it!`. When that happens,
    /// the table's indexes are dropped before `sql` and created again after
    /// it, so the table keeps them either way: in the same transaction, or,
    /// where DuckDB refuses that too (the column before the indexed one), in
    /// a transaction of their own just before, and created again when `sql`
    /// then fails.
    pub fn alter_table(&self, table: &str, sql: &str) -> Result<(), DataError> {
        let blocked_by_index = |e: &duckdb::Error| {
            let message = e.to_string();
            message.contains("Dependency Error") || message.contains("an index depends on")
        };
        match self.in_transaction(sql) {
            Err(DataError::Db(e)) if blocked_by_index(&e) => {
                let indexes: Vec<(String, String)> = self.run(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT index_name, sql FROM duckdb_indexes() \
                         WHERE table_name = ? AND database_name = current_database() \
                         AND sql IS NOT NULL ORDER BY index_name",
                    )?;
                    let rows = stmt.query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    rows.collect()
                })?;
                if indexes.is_empty() {
                    return Err(DataError::Db(e));
                }
                let drops: String = indexes
                    .iter()
                    .map(|(name, _)| format!("DROP INDEX {};\n", quote_ident(name)))
                    .collect();
                let creates: String = indexes
                    .iter()
                    .map(|(_, create)| format!("\n{};", create.trim().trim_end_matches(';')))
                    .collect();
                match self.in_transaction(&format!("{drops}{sql}{creates}")) {
                    // DuckDB still sees an index dropped in the same
                    // transaction when a column before the indexed one is
                    // dropped, so the indexes go first, on their own: when
                    // the change then fails, they are created again.
                    Err(DataError::Db(e)) if blocked_by_index(&e) => {
                        self.execute_batch(&drops)?;
                        let result = self.in_transaction(&format!("{sql}{creates}"));
                        if result.is_err() {
                            self.execute_batch(&creates)?;
                        }
                        result
                    }
                    result => result,
                }
            }
            result => result,
        }
    }

    /// Run `sql` in a transaction of its own, rolled back when any of it
    /// fails.
    fn in_transaction(&self, sql: &str) -> Result<(), DataError> {
        let result = self
            .conn
            .execute_batch(&format!("BEGIN TRANSACTION;\n{sql}\nCOMMIT;"));
        if result.is_err() {
            // The transaction is still open when a statement inside it
            // failed (and gone when `COMMIT` itself did).
            let _ = self.conn.execute_batch("ROLLBACK;");
            self.recover();
        }
        Ok(result?)
    }

    /// This connection's own connection to the parse-only database (the
    /// `parser` field), made on first use.
    pub(crate) fn parser(&self) -> Result<&Connection, DataError> {
        if let Some(parser) = self.parser.get() {
            return Ok(parser);
        }
        let parser = parser_connection()?;
        Ok(self.parser.get_or_init(|| parser))
    }

    /// Bring the connection back to a clean state after a failed statement.
    ///
    /// Until #95 was fixed, DuckDB's `catch (std::exception &)` blocks missed
    /// in the binaries that link Skia, so a statement that failed left its
    /// auto-commit transaction open and the next statement failed while
    /// DuckDB cleaned that up. A no-op statement absorbs such a failure;
    /// where exceptions work, as they now do in every engine binary, it
    /// simply succeeds. Kept as defence in depth. Public for callers of
    /// [`conn`](Self::conn).
    pub fn recover(&self) {
        for _ in 0..2 {
            if self.conn.query_row("SELECT 1", [], |_| Ok(())).is_ok() {
                return;
            }
        }
    }

    /// Run `f` with DuckDB's query log on, and return its result with the
    /// SQL of every statement DuckDB ran meanwhile, in order: what DuckDB
    /// executed, whichever method or caller issued it. For tests and
    /// diagnostics, e.g. checking that a render makes one query per layer.
    /// The log is cleared before and after, and the logging statements
    /// themselves are left out.
    pub fn statements_run_by<T>(
        &self,
        f: impl FnOnce() -> T,
    ) -> Result<(T, Vec<String>), DataError> {
        const ON: &str = "CALL enable_logging('QueryLog')";
        const OFF: &str = "CALL disable_logging()";
        self.execute_batch(&format!("CALL truncate_duckdb_logs(); {ON};"))?;
        let out = f();
        self.execute_batch(&format!("{OFF};"))?;
        let statements = self.run(|conn| {
            let mut stmt = conn.prepare(
                "SELECT message FROM duckdb_logs WHERE type = 'QueryLog' ORDER BY timestamp",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<duckdb::Result<Vec<_>>>()
        })?;
        self.execute_batch("CALL truncate_duckdb_logs();")?;
        let logging = |s: &String| [ON, OFF].contains(&s.trim().trim_end_matches(';'));
        Ok((
            out,
            statements.into_iter().filter(|s| !logging(s)).collect(),
        ))
    }

    /// Copy every table into a new database file (used when an in-memory
    /// project is saved into a package for the first time, or on Save As).
    pub fn copy_to_file(&self, path: &Path) -> Result<(), DataError> {
        self.copy_to_file_with_control(path, None)
    }
    fn copy_to_file_with_control(
        &self,
        path: &Path,
        control: Option<&carto_terrain::TerrainReadControl>,
    ) -> Result<(), DataError> {
        let guard = control
            .map(|control| {
                crate::interrupt_guard::InterruptGuard::new(
                    &self.conn,
                    std::sync::Arc::clone(control.cancellation_token()),
                    "database-copy",
                )
            })
            .transpose()
            .map_err(|error| DataError::Other(error.to_string()))?;
        // A tile insert is one transaction already; holding the tile write
        // lock as well makes every Save, Save As and export_database copy
        // whole tiles only and wait for at most one insert (never for a
        // network request), whichever connection the insert is on (#272).
        #[cfg(test)]
        crate::tiles::test_hooks::fire(self.id, "copy:before_tile_lock");
        let _tiles = crate::tiles::tile_writes();
        #[cfg(test)]
        crate::tiles::test_hooks::fire(self.id, "copy:tile_lock");
        let current: String =
            self.run(|conn| conn.query_row("SELECT current_database()", [], |r| r.get(0)))?;
        let p = quote_literal(&path.to_string_lossy());
        let cur = quote_ident(&current);
        // ATTACH names are database-wide; independent save/export connections
        // must not contend on one fixed alias.
        static NEXT_COPY: AtomicU64 = AtomicU64::new(1);
        let target = quote_ident(&format!(
            "__carto_copy_{}",
            NEXT_COPY.fetch_add(1, Ordering::Relaxed)
        ));
        let result = self.execute_batch(&format!(
            "ATTACH {p} AS {target} (STORAGE_VERSION '{STORAGE_VERSION}'); \
             COPY FROM DATABASE {cur} TO {target}; DETACH {target};"
        ));
        drop(guard);
        if result.is_err() {
            let _ = self.execute_batch(&format!("DETACH IF EXISTS {target}"));
        }
        result
    }
}

/// A DuckDB database of its own for [`one_select`]: in memory, empty, on one
/// thread, without access to files, and running nothing but
/// `json_serialize_sql`. Parsing there rather than on a project connection
/// keeps the check out of the project database's query log (one statement
/// per rule, [`Database::statements_run_by`]); the parser is the same.
///
/// It is opened once per process, and each [`Database`] checks its queries
/// on a [connection of its own](parser_connection) to it, so the lock here
/// is taken once per `Database`, to make that connection, and never per
/// query: the layers the render thread builds in parallel, each on its own
/// `Database` (`carto_render::cache`), check their queries in parallel too.
static PARSER: OnceLock<Result<Mutex<Connection>, String>> = OnceLock::new();

/// A new connection to the parse-only database ([`PARSER`]), which is
/// opened on first use.
fn parser_connection() -> Result<Connection, DataError> {
    let parser = PARSER.get_or_init(|| {
        crate::runtime::unbundled_config()
            .map_err(|e| e.to_string())?
            .threads(1)
            .and_then(|c| c.enable_external_access(false))
            .and_then(Connection::open_in_memory_with_flags)
            .map(Mutex::new)
            .map_err(|e| e.to_string())
    });
    let not_started = |e: &dyn std::fmt::Display| {
        DataError::Other(format!("could not start DuckDB's SQL parser: {e}"))
    };
    let parser = parser.as_ref().map_err(|e| not_started(e))?;
    let conn = parser.lock().unwrap_or_else(PoisonError::into_inner);
    let parser = conn.try_clone().map_err(|e| not_started(&e))?;
    drop(conn);
    if crate::runtime::extensions_linked() {
        crate::runtime::require_linked_extension(&parser, "spatial")?;
    }
    Ok(parser)
}

/// Check, with DuckDB's own parser on `parser` (a connection to the
/// parse-only database, [`PARSER`]), that `sql` is exactly one `SELECT`
/// statement that reads only `tables`, without running any of it:
/// `json_serialize_sql` parses its argument and serializes `SELECT`
/// statements only, and the serialized statement is read here as a tree
/// (#322). This is the one SQL guard every caller that pastes user SQL
/// goes through (`query_json`, `query_styled`, `check_style_sql`,
/// `check_column_expr`, `query_table`, `check_filter`, `check_select`, and
/// #273's `query_tile_rows` and `check_tile_filter`). A
/// refusal is a [`DataError::Db`] of one line, like any other error in
/// style SQL, worded after its cause:
///
/// - a syntax error as DuckDB words it (`Parser Error: …`);
/// - more than one statement: [`duckdb::Error::MultipleStatement`]
///   (`Multiple statements provided`), such as a filter that ends the
///   compiled query and starts another;
/// - one statement that is not a `SELECT`: [`NOT_A_SELECT`] (so `INSTALL`,
///   `LOAD`, `ATTACH`, `COPY … TO`, `SET`, `PRAGMA`, DDL and DML never run);
/// - no statement at all: [`NO_STATEMENT`];
/// - a `SELECT` that reads anything but `tables`, the statement's own CTEs
///   and the table functions of [`READ_TABLE_FUNCTIONS`]: [`not_readable`].
///   In the serialized tree every table a statement reads is a node of
///   `"type":"BASE_TABLE"` (with `table_name`, `schema_name`,
///   `catalog_name`) or `"type":"TABLE_FUNCTION"` (with
///   `function.function_name`), wherever it is (a join, a subquery in a
///   filter, a CTE), and a CTE's name is a key of the `cte_map` of the node
///   it is visible in (`ast_nodes_are_pinned` pins these names). A file
///   read by replacement scan (`FROM '/etc/passwd'`, `FROM 'https://…'`,
///   which would autoload `httpfs`) is a `BASE_TABLE` named by its path, so
///   it is refused like a table that is not the caller's, and `read_csv`,
///   `read_text`, `read_parquet`, `glob`, `ST_Read` and `query` are table
///   functions outside the list. This is what keeps the project
///   connection's external access from reaching user SQL: that connection
///   must keep it, since `import_vector`'s `ST_Read` and saving's `COPY FROM
///   DATABASE` need it, and DuckDB's `enable_external_access` is a
///   database-wide setting that cannot be turned back on once off, so it is
///   off only on the parse-only and statement-counting databases
///   ([`PARSER`], [`StatementCounter`]).
///
/// The serializer stops at the first statement that is not a `SELECT`, with
/// the same error however many statements surround it, so a lone `CREATE
/// TABLE` and a `DROP TABLE` smuggled between two `SELECT`s look alike in
/// its answer: then the statements are [counted](count_statements) without
/// it. One statement that the serializer refuses for another reason (a
/// `PIVOT` whose `IN` list holds an expression, a `serialization` error) is
/// a `SELECT` whose tree cannot be read, so what it reads is unknown: it is
/// refused ([`UNINSPECTABLE`]), as is any other error class ([`verdict`]).
///
/// The compiled query binds its render parameters through `params`
/// placeholders of its own (`?`, [`CompiledQuery::params`]), and style SQL
/// may add none (#187): a `?`, `$1` or `$name` of its own would bind a
/// render value, shift the others, or be left without a value. DuckDB
/// cannot type a parameter it has no value for, so preparing the query
/// alone ([`Database::check_style_sql`]) would postpone binding it and pass
/// what the render then rejects. A statement that holds any other number of
/// parameters than `params` is therefore [`NO_PARAMETERS`]. They are
/// counted in DuckDB's own parse: each placeholder is a node of class
/// `PARAMETER` in the serialized statement, one per occurrence (`$1` twice
/// is two), while a `'?'` in a string literal is a constant. A `$name`
/// beside the compiled query's `?`s does not parse at all, and is
/// [`NO_PARAMETERS`] too.
///
/// One query runs on the parser per check, as before #322 (and only one
/// even when it refuses): its JSON is parsed once here and every rule
/// reads the same tree.
pub(crate) fn one_select(
    parser: &Connection,
    sql: &str,
    params: usize,
    tables: &[&str],
) -> Result<(), DataError> {
    let text: String = parser
        .prepare_cached("SELECT json_serialize_sql(CAST(? AS VARCHAR))")?
        .query_row([sql], |r| r.get(0))?;
    let tree: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| refusal(format!("{UNINSPECTABLE}: the parse is not JSON: {e}")))?;
    // `statements` lists what was parsed, and is missing when the parse
    // failed or found a statement other than a `SELECT`.
    let statements = tree.get("statements").and_then(serde_json::Value::as_array);
    if let Some([statement]) = statements.map(Vec::as_slice) {
        if count_parameters(statement) != params {
            return Err(refusal(NO_PARAMETERS));
        }
        return check_reads(statement, tables, &mut Vec::new());
    }
    let field = |name: &str| tree.get(name).and_then(serde_json::Value::as_str);
    let kind = field("error_type");
    let message = field("error_message").unwrap_or_default();
    let count = match (statements, kind) {
        // Every statement parsed and was serialized: the count is in hand.
        (Some(list), _) => list.len() as u64,
        // Where the statements end is unknown when the syntax is wrong.
        (None, Some("parser")) => {
            return Err(refusal(format!("Parser Error: {}", first_line(message))));
        }
        // DuckDB's statement counter fails the same way, so this is
        // answered before it is asked.
        (None, Some("not implemented")) if message.starts_with(MIXED_PARAMETERS) => {
            return Err(refusal(NO_PARAMETERS));
        }
        (None, _) => count_statements(sql)?,
    };
    verdict(count, kind, message)
}

/// The table functions `sql` calls, by name, as DuckDB's parser finds
/// them on `parser` (#273): for a caller narrower than [`one_select`]'s
/// [`READ_TABLE_FUNCTIONS`]. Call it after `one_select` passed `sql`; a
/// statement that does not serialize has none.
pub(crate) fn table_functions(parser: &Connection, sql: &str) -> Result<Vec<String>, DataError> {
    fn walk(value: &serde_json::Value, out: &mut Vec<String>) {
        use serde_json::Value;
        match value {
            Value::Object(map) => {
                if map.get("type").and_then(Value::as_str) == Some("TABLE_FUNCTION") {
                    let name = map
                        .get("function")
                        .and_then(|f| f.get("function_name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    out.push(name.to_string());
                }
                map.values().for_each(|v| walk(v, out));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let text: String = parser
        .prepare_cached("SELECT json_serialize_sql(CAST(? AS VARCHAR))")?
        .query_row([sql], |r| r.get(0))?;
    let tree: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| refusal(format!("{UNINSPECTABLE}: the parse is not JSON: {e}")))?;
    let mut out = Vec::new();
    walk(&tree, &mut out);
    Ok(out)
}

/// The table functions user SQL may read through (#322): each generates
/// rows from its arguments or reads the in-process catalog, and none opens
/// a file, a URL or another database. Anything else (`read_csv`,
/// `read_text`, `read_parquet`, `read_json`, `glob`, `ST_Read`, `query`,
/// `query_table`, `duckdb_settings`, …) is refused by [`one_select`].
pub const READ_TABLE_FUNCTIONS: &[&str] = &[
    // Integer sequences: `terrain::vector_masks` splits WKB into parts with
    // `LATERAL range(…)`; `generate_series` is its inclusive twin.
    "range",
    "generate_series",
    // The rows of a list value.
    "unnest",
    // The in-process catalog (names, columns and indexes of tables), read
    // through `query_json` by the generalization and R-tree index tests and
    // by a `carto sql` user looking at what the engine keeps; none reads
    // rows, files or settings.
    "duckdb_tables",
    "duckdb_columns",
    "duckdb_indexes",
];

/// How a `SELECT` whose serialized tree cannot be read is refused.
const UNINSPECTABLE: &str = "SQL must stay one SELECT the engine can inspect";

/// How many query parameters `value` holds: its nodes of class
/// `PARAMETER`, one per occurrence.
fn count_parameters(value: &serde_json::Value) -> usize {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let own = usize::from(map.get("class").and_then(Value::as_str) == Some("PARAMETER"));
            own + map.values().map(count_parameters).sum::<usize>()
        }
        Value::Array(items) => items.iter().map(count_parameters).sum(),
        _ => 0,
    }
}

/// How [`one_select`] refuses a `SELECT` that reads `what`.
fn not_readable(what: &str) -> DataError {
    refusal(format!(
        "SQL can only read the layer's own tables: it reads {what}"
    ))
}

/// Refuse a statement that reads a table outside `tables` and the CTEs in
/// scope (`ctes`), or through a table function outside
/// [`READ_TABLE_FUNCTIONS`] ([`one_select`]). Names compare as DuckDB
/// compares identifiers, without regard to ASCII case; a table is the
/// caller's only unqualified or in schema `main` of the current database.
fn check_reads(
    value: &serde_json::Value,
    tables: &[&str],
    ctes: &mut Vec<String>,
) -> Result<(), DataError> {
    use serde_json::Value;
    let map = match value {
        Value::Object(map) => map,
        Value::Array(items) => {
            return items.iter().try_for_each(|v| check_reads(v, tables, ctes));
        }
        _ => return Ok(()),
    };
    let text = |v: &Value, key: &str| -> String {
        v.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let scope = ctes.len();
    let entries = map
        .get("cte_map")
        .and_then(|m| m.get("map"))
        .and_then(Value::as_array);
    let table_read = |ctes: &[String]| {
        let (name, schema) = (text(value, "table_name"), text(value, "schema_name"));
        let ours = text(value, "catalog_name").is_empty()
            && (schema.is_empty() || schema.eq_ignore_ascii_case("main"))
            && (tables.iter().any(|t| t.eq_ignore_ascii_case(&name))
                || (schema.is_empty() && ctes.iter().any(|c| c.eq_ignore_ascii_case(&name))));
        if ours {
            Ok(())
        } else {
            Err(not_readable(&format!("“{name}”")))
        }
    };
    let result = (|| {
        // DuckDB serializes definitions in declaration order. A body's own
        // name and later siblings do not shadow a replacement scan there.
        if let Some(entries) = entries {
            for entry in entries {
                let name = entry
                    .get("key")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| refusal(format!("{UNINSPECTABLE}: unknown CTE name")))?;
                let body = entry
                    .get("value")
                    .filter(|body| body.is_object())
                    .ok_or_else(|| refusal(format!("{UNINSPECTABLE}: unknown CTE body")))?;
                check_reads(body, tables, ctes)?;
                ctes.push(name.to_string());
            }
        }
        match map.get("type").and_then(Value::as_str) {
            Some("TABLE_FUNCTION") => {
                let name = map
                    .get("function")
                    .map(|f| text(f, "function_name"))
                    .unwrap_or_default();
                if !READ_TABLE_FUNCTIONS
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&name))
                {
                    return Err(not_readable(&format!("the table function {name}()")));
                }
            }
            Some("BASE_TABLE") => table_read(ctes)?,
            Some("SHOW_REF") if !text(value, "table_name").is_empty() => table_read(ctes)?,
            _ => {}
        }
        for (key, child) in map {
            // Definitions were checked above with their actual scope; walking
            // them again after publishing every name would reopen the hole.
            if key == "cte_map" && entries.is_some() {
                continue;
            }
            let child_scope = ctes.len();
            // A recursive CTE sees itself only in its recursive term. Its
            // anchor must not authorize a file with the same quoted name.
            if key == "right" && text(value, "type") == "RECURSIVE_CTE_NODE" {
                ctes.push(text(value, "cte_name"));
            }
            let result = check_reads(child, tables, ctes);
            ctes.truncate(child_scope);
            result?;
        }
        Ok(())
    })();
    ctes.truncate(scope);
    result
}

/// [`one_select`]'s verdict on SQL that holds `statements` statements, whose
/// serialization failed with `error_type` and `message` (no `error_type`
/// when it did not fail). One statement is let through only when the
/// serializer wrote it (and then only after its tree is checked); the type
/// check's `not implemented` is [`NOT_A_SELECT`], a `SELECT` the serializer
/// cannot write (`serialization`) is [`UNINSPECTABLE`], and any other class
/// is refused as DuckDB reports its errors, `<Class> Error: <first line>`,
/// so that a class a later DuckDB's serializer reports is not let through
/// unexamined.
fn verdict(statements: u64, error_type: Option<&str>, message: &str) -> Result<(), DataError> {
    match (statements, error_type) {
        (0, _) => Err(refusal(NO_STATEMENT)),
        (1, None) => Ok(()),
        (1, Some("not implemented"))
            if message.starts_with("Only SELECT statements can be serialized") =>
        {
            Err(refusal(NOT_A_SELECT))
        }
        (1, Some("serialization")) => Err(refusal(format!(
            "{UNINSPECTABLE}: Serialization Error: {}",
            first_line(message)
        ))),
        (1, Some(class)) => Err(refusal(format!(
            "{} Error: {}",
            error_class(class),
            first_line(message)
        ))),
        _ => Err(DataError::Db(duckdb::Error::MultipleStatement)),
    }
}

/// A `json_serialize_sql` `error_type`, which is lower case (`not
/// implemented`), as DuckDB names the class in its messages (`Not
/// implemented Error: …`).
fn error_class(error_type: &str) -> String {
    let mut chars = error_type.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// How [`Database::check_column_expr`] refuses an expression that gives
/// more than one value.
const ONE_VALUE: &str = "a column expression must give one value";

/// Refuse a type name a user typed when it holds anything but letters,
/// digits, `_`, spaces, parentheses, commas and brackets (`DOUBLE`,
/// `DECIMAL(10, 2)`, `VARCHAR[]` pass): no quote, comment or `;` that could
/// change the statement it is written into. Whether DuckDB knows the type is
/// [`Database::check_column_expr`]'s to find out.
pub fn check_type_name(data_type: &str) -> Result<(), DataError> {
    let allowed = |c: char| c.is_alphanumeric() || " _(),[]".contains(c);
    if data_type.trim().is_empty() || !data_type.chars().all(allowed) {
        return Err(refusal(format!("“{data_type}” is not a type name")));
    }
    Ok(())
}

/// How [`one_select`] refuses a single statement that is not a `SELECT`.
const NOT_A_SELECT: &str = "SQL must stay one SELECT statement: the query is not a SELECT";

/// How [`one_select`] refuses SQL that holds no statement (only comments).
const NO_STATEMENT: &str = "SQL must stay one SELECT statement: the query holds none";

/// How [`one_select`] and [`prepare_style`] refuse style SQL that holds a
/// query parameter of its own (#187).
pub(crate) const NO_PARAMETERS: &str = "SQL can't use query parameters (?, $1, $name)";

/// How DuckDB's parser refuses a `$name` beside a `?`, which every compiled
/// query holds.
const MIXED_PARAMETERS: &str = "Mixing named and positional parameters";

/// A refusal by [`one_select`] with `message`, as DuckDB reports errors.
fn refusal(message: impl Into<String>) -> DataError {
    DataError::Db(failure(message))
}

/// A DuckDB error with `message`, as DuckDB reports errors.
pub(crate) fn failure(message: impl Into<String>) -> duckdb::Error {
    duckdb::Error::DuckDBFailure(
        duckdb::ffi::Error::new(duckdb::ffi::DuckDBError),
        Some(message.into()),
    )
}

/// Prepare `query`, which [`one_select`] has passed, on `conn`: for
/// [`Database::query_styled`] and [`Database::check_style_sql`] alike, so
/// that they agree. A `SELECT` the serializer cannot write (a `PIVOT` with
/// an expression in its `IN` list) passes `one_select` without its
/// parameters counted, so the prepared statement's count is compared too: a
/// `?` of the style's own there is [`NO_PARAMETERS`] before anything runs.
fn prepare_style<'c>(
    conn: &'c Connection,
    query: &CompiledQuery,
) -> duckdb::Result<duckdb::Statement<'c>> {
    let stmt = conn.prepare(&query.sql)?;
    if stmt.parameter_count() != query.params.len() {
        return Err(failure(NO_PARAMETERS));
    }
    Ok(stmt)
}

/// The first line of a DuckDB error message, without the `LINE 1:` excerpt
/// of the query that may follow it: warnings are one line.
fn first_line(message: &str) -> &str {
    message.lines().next().unwrap_or_default().trim_end()
}

/// How many statements DuckDB finds in `sql`, without binding or running
/// any of them, or, when it cannot tell, its error (first line only). This
/// is `duckdb_extract_statements`, which `duckdb::Connection::prepare` calls
/// before it runs every statement but the last, and which the duckdb crate
/// does not offer on its own: it is called through DuckDB's C API, on a
/// [`StatementCounter`] the process opens on first use. The statements are
/// counted as DuckDB would run them: a `PRAGMA` is bound and stands for the
/// statements it expands to, and a `PIVOT` that reads its `IN` list from the
/// data adds the statement DuckDB runs to read it. Only [`one_select`]'s
/// refusals ask, so a render whose style SQL is sound never opens the
/// counter.
fn count_statements(sql: &str) -> Result<u64, DataError> {
    static COUNTER: OnceLock<Result<Mutex<StatementCounter>, String>> = OnceLock::new();
    let counter = COUNTER
        .get_or_init(|| StatementCounter::open().map(Mutex::new))
        .as_ref()
        .map_err(|e| DataError::Other(format!("could not start DuckDB's SQL parser: {e}")))?;
    let sql = std::ffi::CString::new(sql).map_err(duckdb::Error::NulError)?;
    let mut counter = counter.lock().unwrap_or_else(PoisonError::into_inner);
    counter.count(&sql).map_err(|e| refusal(first_line(&e)))
}

/// A connection, through DuckDB's C API, to an empty in-memory database of
/// its own that only ever splits SQL into statements
/// ([`count_statements`]). It is set up like [`PARSER`]: one thread, no
/// access to files.
struct StatementCounter {
    db: duckdb::ffi::duckdb_database,
    conn: duckdb::ffi::duckdb_connection,
}

// SAFETY: a DuckDB database and its connections may be used from any
// thread, a connection by one thread at a time, which the `Mutex` that
// `count_statements` keeps the counter in ensures.
unsafe impl Send for StatementCounter {}

impl StatementCounter {
    fn open() -> Result<Self, String> {
        use duckdb::ffi;
        use std::ffi::CStr;
        use std::ptr::null_mut;

        let mut counter = Self {
            db: null_mut(),
            conn: null_mut(),
        };
        // SAFETY: the out-pointers are fields and locals that outlive the
        // calls; the configuration is destroyed once the database is open
        // (DuckDB copies it), the error string is freed with `duckdb_free`,
        // and on any failure `Drop` closes what was opened.
        unsafe {
            let mut config: ffi::duckdb_config = null_mut();
            if ffi::duckdb_create_config(&mut config) != ffi::DuckDBSuccess {
                return Err("could not configure a database".into());
            }
            let mut settings = vec![(c"threads", c"1"), (c"enable_external_access", c"false")];
            if crate::runtime::extensions_linked() {
                settings.extend([
                    (c"autoinstall_known_extensions", c"false"),
                    (c"autoload_known_extensions", c"false"),
                ]);
            }
            let configured = settings.into_iter().all(|(name, value)| {
                ffi::duckdb_set_config(config, name.as_ptr(), value.as_ptr()) == ffi::DuckDBSuccess
            });
            let mut error = null_mut();
            let opened = configured
                && ffi::duckdb_open_ext(c":memory:".as_ptr(), &mut counter.db, config, &mut error)
                    == ffi::DuckDBSuccess;
            ffi::duckdb_destroy_config(&mut config);
            if !configured {
                return Err("could not configure a database".into());
            }
            if !opened {
                let message = if error.is_null() {
                    "could not open a database".to_string()
                } else {
                    CStr::from_ptr(error).to_string_lossy().into_owned()
                };
                ffi::duckdb_free(error.cast());
                return Err(message);
            }
            if crate::runtime::extensions_linked() {
                // This temporary connection borrows the live database. The
                // counter still owns it and closes it in Drop.
                let probe = Connection::open_from_raw(counter.db).map_err(|e| e.to_string())?;
                crate::runtime::require_linked_extension(&probe, "spatial")
                    .map_err(|e| e.to_string())?;
            }
            if ffi::duckdb_connect(counter.db, &mut counter.conn) != ffi::DuckDBSuccess {
                return Err("could not connect to its database".into());
            }
        }
        Ok(counter)
    }

    /// The statements in `sql`, or DuckDB's error when it cannot tell.
    fn count(&mut self, sql: &std::ffi::CStr) -> Result<u64, String> {
        use duckdb::ffi;
        use std::ffi::CStr;
        use std::ptr::null_mut;

        // SAFETY: `self.conn` is open, and the extracted statements, which
        // `duckdb_extract_statements` makes even when it fails, are read
        // before they are destroyed.
        unsafe {
            let mut extracted: ffi::duckdb_extracted_statements = null_mut();
            let count = ffi::duckdb_extract_statements(self.conn, sql.as_ptr(), &mut extracted);
            let error = ffi::duckdb_extract_statements_error(extracted);
            let error =
                (!error.is_null()).then(|| CStr::from_ptr(error).to_string_lossy().into_owned());
            ffi::duckdb_destroy_extracted(&mut extracted);
            match error {
                Some(error) => Err(error),
                None => Ok(count),
            }
        }
    }
}

impl Drop for StatementCounter {
    fn drop(&mut self) {
        // SAFETY: both take null handles in their stride, and null them.
        unsafe {
            duckdb::ffi::duckdb_disconnect(&mut self.conn);
            duckdb::ffi::duckdb_close(&mut self.db);
        }
    }
}

fn spatial_error(e: duckdb::Error) -> DataError {
    DataError::Other(format!("could not load the DuckDB spatial extension: {e}"))
}

/// SQL for `geom_sql` clipped to the domain of the projection `target_crs`
/// (see [`crate::domain`]) and split where that projection cuts the globe,
/// or `None` when nothing is clipped: the same CRS, a source that is not
/// geographic, or a projection without a known domain. The result is
/// empty for a geometry wholly outside the domain.
///
/// The clip works on the stored coordinates, so a source on another prime
/// meridian than Greenwich (NTF (Paris), Batavia (Jakarta), Madrid 1870),
/// whose longitudes are east of that meridian, is clipped to the domain
/// shifted by the meridian's offset, which GDAL gives ([`is_geographic`]
/// reads it with the rest; #121): it is cut where the map cuts the globe,
/// as the same data in WGS 84 is. A source in another angular unit than the
/// degree (NTF (Paris) as EPSG:4807 counts in grads, 400 to the circle) is
/// clipped to the domain scaled into that unit, which is drawn in degrees
/// and then has every coordinate divided by the unit's size in degrees
/// (#132). That costs nothing per feature, where transforming the layer to
/// a Greenwich-based CRS in degrees first would add an `ST_Transform` and
/// change the coordinates PROJ starts from. `ST_Transform`, whose PROJ
/// applies the source's prime meridian and unit itself, then needs no CRS
/// in between.
///
/// A geometry GEOS cannot overlay as it is (an invalid polygon it throws a
/// `TopologyException` for) is clipped once made valid, or else is `NULL`
/// and left out, rather than failing the query (#178).
///
/// A source on another datum than the map's (NAD27, NTF with `+towgs84`)
/// is clipped in its own coordinates as well, but then PROJ moves them by
/// the datum shift on its way to the map, tens to hundreds of metres, far
/// more than the 1e-7° slit along a cut, and a piece cut on one side of the
/// seam would land on the other and streak across the map (#177). Its slits
/// are therefore widened to the size of the shift ([`datum_slit`]), and
/// more towards the poles, and its sheet stops short of the poles, where
/// the shift moves points around the pole (`domain::sheet_clip`). That was
/// chosen over clipping after a datum-only `ST_Transform` to the map's
/// geographic CRS: PROJ wraps the longitudes such a transform writes into
/// −180..180, which breaks polygons that cross ±180° (Fiji, Russia, data
/// stored 0..360°) before the clip can split them, and moves the vertices
/// along a pole edge onto one point, which leaves polygons GEOS's overlay
/// can refuse (a `TopologyException` fails the whole query); it would also
/// cost a second `ST_Transform` per feature. The wider slit drops a strip
/// a few hundred metres wide along the map's cut, and the sheet the last
/// few hundredths of a degree around the poles, neither visible unless the
/// map is zoomed into that corner. A layer that PROJ does not shift is
/// clipped as before. A shifted layer is made valid before its clip
/// (`ProjectionDomain::clip_sql`), so it needs no repair.
pub(crate) fn clip_expr(geom_sql: &str, source_crs: &str, target_crs: &str) -> Option<String> {
    clip_expr_with_functions(geom_sql, source_crs, target_crs, SqlFunctions::Default)
}

pub(crate) fn clip_expr_with_functions(
    geom_sql: &str,
    source_crs: &str,
    target_crs: &str,
    functions: SqlFunctions,
) -> Option<String> {
    clip_domain(source_crs, target_crs)
        .map(|domain| domain.clip_sql_with_functions(geom_sql, true, functions))
}

/// [`clip_expr`] without the repair: a geometry GEOS cannot overlay as it
/// is clips to `NULL`. A render clips with this, which keeps one copy of
/// the domain's SQL in its query, and repairs those features in a second
/// query (`CompiledQuery::repair_sql`; #178).
pub(crate) fn try_clip_expr(geom_sql: &str, source_crs: &str, target_crs: &str) -> Option<String> {
    clip_domain(source_crs, target_crs).map(|domain| domain.clip_sql(geom_sql, false))
}

/// The domain [`clip_expr`] clips a layer in `source_crs` to for a map in
/// `target_crs`, if any.
fn clip_domain(source_crs: &str, target_crs: &str) -> Option<std::sync::Arc<ProjectionDomain>> {
    if source_crs == target_crs {
        return None;
    }
    let source = geographic_info(source_crs);
    if !source.geographic {
        return None;
    }
    ProjectionDomain::for_crs(
        target_crs,
        source.prime_meridian,
        source.degrees_per_unit,
        datum_slit(source_crs, target_crs),
    )
}

/// Half the width of the slit a layer in the geographic `source_crs` needs
/// along the cuts of the projection `target_crs`, in degrees at the
/// equator: 0 when PROJ does not shift the layer's datum on the way to the
/// map (the same datum, or one PROJ only relabels, as WGS 84 and a PROJ
/// string's unnamed datum, or NTF (Paris) without `+towgs84`), else twice
/// the largest shift, and at least [`MIN_DATUM_SLIT`]. See [`clip_expr`]
/// (#177).
///
/// The shift is PROJ's: GDAL's transformation from the source to the map's
/// geographic CRS is applied to a grid of points over the globe (PROJ picks
/// a transformation by area, so NAD27 moves in North America only) and
/// compared with the change of prime meridian and unit alone. The margin
/// covers where GDAL's PROJ and DuckDB's pick different transformations.
/// When GDAL cannot build or apply the transformation the slit is the
/// least one: clipping with a wider slit is right either way. Answers are
/// kept per thread and pair of CRS strings.
pub(crate) fn datum_slit(source_crs: &str, target_crs: &str) -> f64 {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static SLIT: RefCell<HashMap<(String, String), f64>> = RefCell::new(HashMap::new());
    }
    /// Most answers kept per thread: a map's CRS and its layers' few more.
    const MAX_KEPT: usize = 64;
    let key = (source_crs.to_string(), target_crs.to_string());
    if let Some(slit) = SLIT.with(|kept| kept.borrow().get(&key).copied()) {
        return slit;
    }
    let slit = match largest_datum_shift(source_crs, target_crs) {
        Some(shift) if shift <= DATUM_TOLERANCE => 0.0,
        Some(shift) => (2.0 * shift).max(MIN_DATUM_SLIT),
        None => MIN_DATUM_SLIT,
    };
    if slit > 0.0 {
        tracing::debug!(source_crs, target_crs, slit, "datum shift: wider slits");
    }
    SLIT.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.len() >= MAX_KEPT {
            kept.clear();
        }
        kept.insert(key, slit);
    });
    slit
}

/// How far, in degrees, a point may move between a geographic source and
/// the map's geographic CRS and still count as not shifted: about a
/// millimetre, a tenth of the slit along a cut, above the rounding of a
/// change of prime meridian or unit (NTF (Paris) without `+towgs84` comes
/// back 3e-9° off) and far below any datum shift.
const DATUM_TOLERANCE: f64 = 1e-8;

/// The least half slit for a layer on another datum, in degrees: about
/// 550 m at the equator, above most datum shifts.
const MIN_DATUM_SLIT: f64 = 0.005;

/// The largest distance, in degrees of arc, GDAL's PROJ moves a point of
/// the geographic `source_crs` going to the geographic CRS of the
/// projection `target_crs`, over a 15° grid up to 75° north and south;
/// `Some(0.0)` when `target_crs` is not projected or either CRS is not
/// geographic (nothing to clip), `None` when the transformation fails.
fn largest_datum_shift(source_crs: &str, target_crs: &str) -> Option<f64> {
    use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};
    let Some(target) = crate::vector::quiet_spatial_ref(target_crs) else {
        return Some(0.0);
    };
    if !target.is_projected() {
        return Some(0.0);
    }
    // SAFETY: `target` owns a valid handle. OSRCloneGeogCS returns a new
    // reference, which `from_c_obj` copies and which is then released.
    let mut base = unsafe {
        let raw = gdal_sys::OSRCloneGeogCS(target.to_c_hsrs());
        if raw.is_null() {
            return None;
        }
        let base = SpatialRef::from_c_obj(raw);
        gdal_sys::OSRRelease(raw);
        base.ok()?
    };
    let Some(mut source) = crate::vector::quiet_spatial_ref(source_crs) else {
        return Some(0.0);
    };
    if !base.is_geographic() || !is_geographic(source_crs) {
        return Some(0.0);
    }
    let from = geographic_info(source_crs);
    let to = GeographicInfo {
        geographic: true,
        prime_meridian: crate::domain::prime_meridian_of(&base)?,
        degrees_per_unit: {
            let unit = base.angular_units().to_degrees();
            if (unit - 1.0).abs() < 1e-9 { 1.0 } else { unit }
        },
    };
    source.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    base.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let transform = CoordTransform::new(&source, &base).ok()?;
    // Degrees east of Greenwich and north.
    let probes: Vec<(f64, f64)> = (-12..12)
        .flat_map(|i| (-5..=5).map(move |j| (f64::from(i) * 15.0, f64::from(j) * 15.0)))
        .collect();
    let mut x: Vec<f64> = probes
        .iter()
        .map(|p| (p.0 - from.prime_meridian) / from.degrees_per_unit)
        .collect();
    let mut y: Vec<f64> = probes.iter().map(|p| p.1 / from.degrees_per_unit).collect();
    // SAFETY: CPLQuietErrorHandler is a valid handler, and the push is
    // popped on this thread right after the call (handlers are per thread).
    // A point PROJ cannot transform is an answer here, not a message.
    unsafe { gdal_sys::CPLPushErrorHandler(Some(gdal_sys::CPLQuietErrorHandler)) };
    let result = transform.transform_coords(&mut x, &mut y, &mut []);
    unsafe { gdal_sys::CPLPopErrorHandler() };
    result.ok()?;
    probes
        .iter()
        .zip(x.iter().zip(&y))
        .map(|(p, (x, y))| {
            let lon = x * to.degrees_per_unit + to.prime_meridian;
            let lat = y * to.degrees_per_unit;
            let d_lon = (lon - p.0 + 180.0).rem_euclid(360.0) - 180.0;
            let shift = (d_lon * p.1.to_radians().cos()).hypot(lat - p.1);
            shift.is_finite().then_some(shift)
        })
        .try_fold(0.0, |max: f64, shift| Some(max.max(shift?)))
}

/// Whether `crs` is geographic: longitude and latitude, in degrees or another
/// angular unit (grads), as GDAL's PROJ reads the definition, whatever its spelling (an authority code such
/// as `EPSG:4283`, WKT, PROJJSON or a PROJ string). A derived geographic CRS
/// (a rotated pole) is not: its degrees are those of another graticule,
/// which the world's bounds and the projection domains (`crate::domain`) do
/// not describe. Only a definition GDAL cannot parse is matched against the
/// common geographic CRSs by name: WGS 84, NAD83, ETRS89 and OGC:CRS84.
///
/// A geographic CRS may count its longitudes from another prime meridian
/// than Greenwich: [`clip_expr`] shifts the projection domain by it (#121),
/// and the query window and `view_bbox`, which GDAL and DuckDB map into the
/// layer's CRS with its prime meridian applied, are clamped to a world
/// widened by its offset on both sides (#136; [`world_lon_reach`]). It may
/// also count in another unit than the degree: NTF (Paris) as EPSG:4807
/// counts in grads (200 to 180°). The domain [`clip_expr`] clips to, and the
/// world the query window and `view_bbox` are clamped to, are then scaled
/// into that unit (#132), so the layer is clipped, split and windowed where
/// the same data in WGS 84 is.
///
/// Answers are kept per thread and CRS string: the scene builder asks for
/// every rule of every layer it builds.
pub fn is_geographic(crs: &str) -> bool {
    geographic_info(crs).geographic
}

/// The size of a geographic CRS's angular unit in degrees (1 for degrees,
/// 0.9 for grads), or `None` when the CRS is not [geographic](is_geographic).
/// The map scale reads it to turn a geographic map's units into ground
/// distance (#179).
pub fn geographic_degrees_per_unit(crs: &str) -> Option<f64> {
    let info = geographic_info(crs);
    info.geographic.then_some(info.degrees_per_unit)
}

/// What clipping and the query windows need to know of a layer's CRS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GeographicInfo {
    /// See [`is_geographic`].
    pub(crate) geographic: bool,
    /// The prime meridian of a geographic CRS, in degrees east of
    /// Greenwich (`crate::domain::prime_meridian_of`); 0 for any other CRS,
    /// or when GDAL does not give it.
    pub(crate) prime_meridian: f64,
    /// The size of a geographic CRS's angular unit, in degrees: 1 for
    /// degrees, 0.9 for grads (#132); 1 for any other CRS.
    pub(crate) degrees_per_unit: f64,
}

impl GeographicInfo {
    /// The world of a geographic layer in its own units: how far east and
    /// west of its prime meridian its data may lie ([`world_lon_reach`])
    /// and the latitude of its poles.
    pub(crate) fn world(&self) -> (f64, f64) {
        (
            world_lon_reach(self.prime_meridian) / self.degrees_per_unit,
            90.0 / self.degrees_per_unit,
        )
    }
}

/// How far east and west of a geographic layer's prime meridian its data
/// may lie, in degrees: 180°, widened by the meridian's offset from
/// Greenwich (#136). Data on another prime meridian may be stored in its
/// own −180..180 or, as PROJ writes Greenwich's −180..180 for it, in
/// −180..180 shifted by the offset (−182.34..177.66 for Paris), so the
/// query window and `view_bbox`, which a geographic layer's world bounds,
/// cover both. A Greenwich-based layer reaches ±180°, as before; one
/// stored 0..360° still lies partly outside a window clamped there.
pub(crate) fn world_lon_reach(prime_meridian: f64) -> f64 {
    180.0 + prime_meridian.abs()
}

/// [`is_geographic`], the prime meridian and the unit, read from one parse of the
/// definition and kept per thread and CRS string.
pub(crate) fn geographic_info(crs: &str) -> GeographicInfo {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static GEOGRAPHIC: RefCell<HashMap<String, GeographicInfo>> = RefCell::new(HashMap::new());
    }
    /// Most answers kept per thread: a map's CRS and its layers' few more.
    const MAX_KEPT: usize = 64;
    GEOGRAPHIC.with(|kept| {
        if let Some(&info) = kept.borrow().get(crs) {
            return info;
        }
        let info = match crate::vector::quiet_spatial_ref(crs) {
            Some(srs) => {
                let degree = std::f64::consts::PI / 180.0;
                // Exactly 1 for degrees, so their domains and windows are
                // those drawn in degrees, unscaled.
                let unit = srs.angular_units() / degree;
                let unit = if (unit - 1.0).abs() < 1e-9 { 1.0 } else { unit };
                let geographic = srs.is_geographic()
                    && !srs.is_derived_geographic()
                    && unit.is_finite()
                    && unit > 0.0;
                let prime_meridian = if geographic {
                    crate::domain::prime_meridian_of(&srs).unwrap_or(0.0)
                } else {
                    0.0
                };
                GeographicInfo {
                    geographic,
                    prime_meridian,
                    degrees_per_unit: if geographic { unit } else { 1.0 },
                }
            }
            None => GeographicInfo {
                geographic: matches!(
                    crs.trim().to_ascii_uppercase().as_str(),
                    "EPSG:4326" | "EPSG:4269" | "EPSG:4258" | "OGC:CRS84"
                ),
                prime_meridian: 0.0,
                degrees_per_unit: 1.0,
            },
        };
        let mut kept = kept.borrow_mut();
        if kept.len() >= MAX_KEPT {
            kept.clear();
        }
        kept.insert(crs.to_string(), info);
        info
    })
}

/// SQL that reprojects `geom_sql` from `source_crs` to `target_crs`, first
/// [clipping](clip_expr) it to the projection's domain when it is
/// geographic.
pub(crate) fn transform_expr(geom_sql: &str, source_crs: &str, target_crs: &str) -> String {
    if source_crs == target_crs {
        return geom_sql.to_string();
    }
    let clipped = clip_expr(geom_sql, source_crs, target_crs).unwrap_or_else(|| geom_sql.into());
    transform_sql(&clipped, source_crs, target_crs)
}

/// SQL that reprojects `geom_sql`, already clipped if need be, from
/// `source_crs` to `target_crs`: unchanged in the same CRS.
pub(crate) fn transform_sql(geom_sql: &str, source_crs: &str, target_crs: &str) -> String {
    transform_sql_with_functions(geom_sql, source_crs, target_crs, SqlFunctions::Default)
}

pub(crate) fn transform_sql_with_functions(
    geom_sql: &str,
    source_crs: &str,
    target_crs: &str,
    functions: SqlFunctions,
) -> String {
    if source_crs == target_crs {
        return geom_sql.to_string();
    }
    format!(
        "{}({geom_sql}, {}, {}, true)",
        functions.name("ST_Transform"),
        quote_literal(source_crs),
        quote_literal(target_crs)
    )
}

/// A ring (or a line) of `[x, y]` points.
pub type Ring = Vec<[f64; 2]>;

/// An azimuthal equidistant projection on WGS 84 centred on `lon`, `lat`,
/// in metres, longitude first: where a corridor is buffered and a shape is
/// measured (#778). DuckDB's PROJ takes the string as it takes a code.
pub fn aeqd_at(lon: f64, lat: f64) -> String {
    format!("+proj=aeqd +lat_0={lat} +lon_0={lon} +datum=WGS84 +units=m +no_defs")
}

/// Every ring of a GeoJSON `Polygon` or `MultiPolygon` (or a line's
/// points) in `coordinates`, appended to `out`.
fn collect_rings(coordinates: &serde_json::Value, out: &mut Vec<Ring>) {
    let Some(items) = coordinates.as_array() else {
        return;
    };
    let point = |v: &serde_json::Value| -> Option<[f64; 2]> {
        let xy = v.as_array()?;
        Some([xy.first()?.as_f64()?, xy.get(1)?.as_f64()?])
    };
    if items.first().is_some_and(|first| point(first).is_some()) {
        out.push(items.iter().filter_map(point).collect());
        return;
    }
    for item in items {
        collect_rings(item, out);
    }
}

fn is_geometry_type(data_type: &str) -> bool {
    data_type
        .trim()
        .to_ascii_uppercase()
        .starts_with("GEOMETRY")
}

/// `GEOMETRY('EPSG:4326')` → `Some("EPSG:4326")`; plain `GEOMETRY` → `None`.
fn parse_geometry_crs(data_type: &str) -> Option<String> {
    let inner = data_type.trim().strip_prefix("GEOMETRY")?.trim();
    let inner = inner.strip_prefix('(')?.strip_suffix(')')?.trim();
    let inner = inner.trim_matches('\'').trim();
    (!inner.is_empty()).then(|| inner.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style_query::{GEN_ALIAS, RenderParams, TableSource, compile};
    use carto_core::{
        Color, Expr, FillSymbol, Rule, StrokeSymbol, Symbol, SymbolLayer, VectorStyle,
    };
    use std::io::Write;

    /// The serialized tree [`one_select`] reads (#322), pinned with the
    /// DuckDB the engine links rather than assumed: a table function is a
    /// node of `"type":"TABLE_FUNCTION"` naming `function.function_name`, a
    /// table and a replacement scan of a path alike are `"type":"BASE_TABLE"`
    /// with `table_name`, `schema_name` and `catalog_name`, and a CTE is a
    /// key of its node's `cte_map.map`.
    #[test]
    fn one_select_ast_nodes_are_pinned() {
        let parser = parser_connection().unwrap();
        let tree = |sql: &str| -> serde_json::Value {
            let text: String = parser
                .query_row(
                    "SELECT json_serialize_sql(CAST(? AS VARCHAR))",
                    [sql],
                    |r| r.get(0),
                )
                .unwrap();
            println!("{sql}\n{text}\n");
            serde_json::from_str(&text).unwrap()
        };
        let node = |sql: &str| tree(sql)["statements"][0]["node"].clone();
        let from = node("SELECT * FROM read_csv('/x')")["from_table"].clone();
        assert_eq!(from["type"], "TABLE_FUNCTION");
        assert_eq!(from["function"]["function_name"], "read_csv");
        let from = node("SELECT * FROM '/etc/passwd'")["from_table"].clone();
        assert_eq!(from["type"], "BASE_TABLE");
        assert_eq!(from["table_name"], "/etc/passwd");
        let from = node("SELECT * FROM db2.main.t")["from_table"].clone();
        assert_eq!(
            (
                &from["catalog_name"],
                &from["schema_name"],
                &from["table_name"]
            ),
            (&"db2".into(), &"main".into(), &"t".into())
        );
        let with = node("WITH c AS (SELECT 1) SELECT * FROM c");
        assert_eq!(with["cte_map"]["map"][0]["key"], "c");
        assert_eq!(with["from_table"]["type"], "BASE_TABLE");
        assert_eq!(with["from_table"]["table_name"], "c");
        let nested = node("SELECT (SELECT 1 FROM read_text('/x'))");
        assert_eq!(
            nested["select_list"][0]["subquery"]["node"]["from_table"]["function"]["function_name"],
            "read_text"
        );
    }

    #[test]
    fn one_select_cte_forward_and_self_names_cannot_authorize_replacement_scans() {
        let parser = parser_connection().unwrap();
        let database = Connection::open_in_memory().unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private.csv");
        std::fs::write(&path, "secret\n8675309\n").unwrap();
        let path = path.to_str().unwrap();
        let version: String = database
            .query_row("SELECT version()", [], |r| r.get(0))
            .unwrap();
        for (shape, sql, expected) in [
            (
                "forward",
                format!(
                    "WITH a AS (SELECT * FROM '{path}'), \"{path}\" AS (SELECT -1 AS secret) SELECT secret FROM a"
                ),
                8675309,
            ),
            (
                "self",
                format!(
                    "WITH \"{path}\" AS (SELECT * FROM '{path}') SELECT secret FROM \"{path}\""
                ),
                8675309,
            ),
            (
                "recursive anchor",
                format!(
                    "WITH RECURSIVE \"{path}\"(secret) AS (SELECT secret FROM '{path}' UNION ALL SELECT secret+1 FROM \"{path}\" WHERE secret<8675310) SELECT max(secret) FROM \"{path}\""
                ),
                8675310,
            ),
        ] {
            // Actual execution is confined to this owned temporary CSV. It pins
            // the linked DuckDB binder behavior independently of our guard.
            let actual: i64 = database.query_row(&sql, [], |r| r.get(0)).unwrap();
            println!("DuckDB {version}: {shape} CTE read temporary CSV sentinel {actual}");
            assert_eq!(
                actual, expected,
                "the later/self CTE is not in this body's scope"
            );
            assert!(one_select(&parser, &sql, 0, &[]).is_err(), "{shape}: {sql}");
        }
    }

    #[test]
    fn one_select_cte_declaration_order_and_recursive_scope_are_pinned() {
        let parser = parser_connection().unwrap();
        let tree = |sql: &str| -> serde_json::Value {
            let text: String = parser
                .query_row(
                    "SELECT json_serialize_sql(CAST(? AS VARCHAR))",
                    [sql],
                    |r| r.get(0),
                )
                .unwrap();
            println!("{sql}\n{text}");
            serde_json::from_str(&text).unwrap()
        };
        let chained_sql = "WITH z AS (SELECT 1 AS n), a AS (SELECT n FROM z) SELECT n FROM a";
        let chained = tree(chained_sql);
        let entries = chained["statements"][0]["node"]["cte_map"]["map"]
            .as_array()
            .unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|e| e["key"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["z", "a"]
        );
        let recursive_sql = "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM r WHERE n<3) SELECT max(n) FROM r";
        let recursive = tree(recursive_sql);
        let node =
            &recursive["statements"][0]["node"]["cte_map"]["map"][0]["value"]["query"]["node"];
        assert_eq!(node["type"], "RECURSIVE_CTE_NODE");
        assert_eq!(node["cte_name"], "r");
        assert_eq!(node["right"]["from_table"]["table_name"], "r");
        let database = Connection::open_in_memory().unwrap();
        for (sql, expected) in [(chained_sql, 1_i64), (recursive_sql, 3)] {
            assert!(one_select(&parser, sql, 0, &[]).is_ok());
            assert_eq!(
                database.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(),
                expected
            );
        }
    }

    /// What [`one_select`] lets user SQL read (#322): the caller's tables,
    /// the statement's own CTEs and [`READ_TABLE_FUNCTIONS`]; never a file, a
    /// URL, another database or a statement other than one `SELECT`,
    /// however it is nested or quoted.
    #[test]
    fn one_select_refuses_external_reads_and_other_tables() {
        let parser = parser_connection().unwrap();
        let reads = |r: Result<(), DataError>| match r {
            Err(DataError::Db(e)) => {
                let e = e.to_string();
                assert!(
                    e.starts_with("SQL can only read the layer's own tables"),
                    "{e}"
                );
            }
            other => panic!("{other:?}"),
        };
        let tables = &["squares", "Places"];
        for sql in [
            "SELECT * FROM read_csv('/etc/passwd')",
            "SELECT * FROM read_csv_auto('/etc/passwd')",
            "SELECT * FROM read_text('/etc/passwd')",
            "SELECT * FROM read_blob('/etc/passwd')",
            "SELECT * FROM read_parquet('/tmp/x.parquet')",
            "SELECT * FROM read_json('https://example.com/x.json')",
            "SELECT * FROM ST_Read('/etc/passwd')",
            "SELECT * FROM glob('/etc/*')",
            "SELECT * FROM query('SELECT 1')",
            "SELECT * FROM duckdb_settings()",
            "SELECT * FROM '/etc/passwd'",
            "SELECT * FROM 'https://example.com/x.parquet'",
            "SELECT * FROM \"/etc/passwd\"",
            "SELECT * FROM other",
            "SELECT * FROM information_schema.tables",
            "SELECT * FROM db2.main.squares",
            "SELECT * FROM system.main.squares",
            "SELECT * FROM squares JOIN read_text('/etc/passwd') ON true",
            "SELECT * FROM squares WHERE name IN (SELECT content FROM read_text('/etc/passwd'))",
            "SELECT (SELECT content FROM read_text('/etc/passwd')) FROM squares",
            "SELECT * FROM squares, LATERAL (SELECT * FROM glob('/x'))",
            "WITH x AS (SELECT * FROM read_csv('/etc/passwd')) SELECT * FROM x",
            // A CTE is in scope where it is defined only: one in a subquery
            // does not make an outer replacement scan of its name a CTE.
            "SELECT * FROM '/etc/passwd', (WITH \"/etc/passwd\" AS (SELECT 1) SELECT 1)",
            // A CTE never shadows a schema-qualified name.
            "WITH t AS (SELECT 1) SELECT * FROM other.t",
            "DESCRIBE '/etc/passwd'",
            "SUMMARIZE '/etc/passwd'",
        ] {
            println!("{sql}");
            reads(one_select(&parser, sql, 0, tables));
        }
        for sql in [
            "SELECT * FROM squares",
            "SELECT * FROM SQUARES",
            "SELECT * FROM places",
            "SELECT * FROM main.squares",
            "SELECT * FROM squares, range(3), generate_series(1, 2), unnest([1, 2])",
            "WITH c AS (SELECT * FROM squares) SELECT * FROM c, (WITH d AS (SELECT 1) SELECT * FROM d)",
            "WITH RECURSIVE r (n) AS (SELECT 1 UNION SELECT n + 1 FROM r WHERE n < 3) SELECT * FROM r",
            "SELECT 'read_csv(''/etc/passwd'')', '/etc/passwd' FROM squares",
            "SELECT 1",
            "SUMMARIZE squares",
        ] {
            assert!(
                one_select(&parser, sql, 0, tables).is_ok(),
                "{sql}: {:?}",
                one_select(&parser, sql, 0, tables)
            );
        }
        // Statements that are not one SELECT stay refused by the
        // single-statement rule, whatever they would read or change.
        for (sql, expected) in [
            ("INSTALL httpfs", NOT_A_SELECT),
            ("LOAD httpfs", NOT_A_SELECT),
            ("COPY (SELECT 1) TO '/tmp/x.csv'", NOT_A_SELECT),
            ("COPY squares FROM '/etc/passwd'", NOT_A_SELECT),
            ("ATTACH '/tmp/x.duckdb' AS x", NOT_A_SELECT),
            (
                "ATTACH '/tmp/x.duckdb' AS x (ENCRYPTION_KEY '0123456789abcdef')",
                NOT_A_SELECT,
            ),
            (
                "PRAGMA add_parquet_key('test', '0123456789abcdef')",
                NOT_A_SELECT,
            ),
            ("SET enable_external_access = true", NOT_A_SELECT),
            ("PRAGMA enable_profiling", NOT_A_SELECT),
            ("UPDATE squares SET name = 'x'", NOT_A_SELECT),
            ("DELETE FROM squares", NOT_A_SELECT),
            ("CREATE TABLE x AS SELECT 1", NOT_A_SELECT),
            (
                "SELECT 1; DROP TABLE squares",
                "Multiple statements provided",
            ),
            ("SELECT 1; INSTALL httpfs", "Multiple statements provided"),
        ] {
            match one_select(&parser, sql, 0, tables) {
                Err(DataError::Db(e)) => assert_eq!(e.to_string(), expected, "{sql}"),
                other => panic!("{sql}: {other:?}"),
            }
        }
    }

    /// Through each caller that pastes user SQL, a read of a file is
    /// refused before anything runs, in the guard's words (#322).
    #[test]
    fn one_select_guards_every_user_sql_caller() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let refused = |r: Result<(), DataError>, what: &str| match r {
            Err(DataError::Db(e)) => assert!(
                e.to_string()
                    .starts_with("SQL can only read the layer's own tables")
                    || e.to_string().starts_with("SQL must stay one SELECT")
                    || e.to_string().starts_with("Parser Error")
                    || e.to_string() == "Multiple statements provided",
                "{what}: {e}"
            ),
            other => panic!("{what}: {other:?}"),
        };
        let escape = "(SELECT count(*) FROM read_text('/etc/passwd')) > 0";
        let p = params("EPSG:3857");
        for (sql, what) in [
            ("SELECT * FROM read_csv('/etc/passwd')", "read_csv"),
            ("SELECT * FROM read_text('/etc/passwd')", "read_text"),
            (
                "SELECT * FROM read_parquet('/tmp/x.parquet')",
                "read_parquet",
            ),
            ("SELECT * FROM ST_Read('/etc/passwd')", "ST_Read"),
            ("SELECT * FROM glob('/etc/*')", "glob"),
            ("SELECT * FROM '/etc/passwd'", "replacement scan"),
            ("INSTALL httpfs", "install"),
            ("LOAD httpfs", "load"),
            ("COPY (SELECT 1) TO '/tmp/p322.csv'", "copy to"),
            ("ATTACH '/tmp/p322.duckdb' AS x", "attach"),
            (
                "ATTACH '/tmp/p322.duckdb' AS x (ENCRYPTION_KEY '0123456789abcdef')",
                "encrypted attach",
            ),
            (
                "PRAGMA add_parquet_key('test', '0123456789abcdef')",
                "parquet key",
            ),
            ("SET enable_external_access = true", "set"),
            ("SELECT 1; DROP TABLE squares", "multiple"),
            ("UPDATE squares SET name = 'x'", "update"),
        ] {
            refused(db.query_json(sql).map(drop), what);
        }
        refused(
            db.check_style_sql(&SQUARES, &p, Some(escape), None),
            "style filter",
        );
        refused(
            db.check_style_sql(&SQUARES, &p, None, Some((Property::FillColor, escape))),
            "style property",
        );
        let q = compile(
            &fill_rule(Color::WHITE.into(), 1.0.into(), Some(escape)),
            &SQUARES,
            &p,
        );
        refused(db.query_styled(&q).map(drop), "render");
        refused(
            db.check_column_expr("squares", escape, None).map(drop),
            "column expression",
        );
        refused(
            db.check_column_expr("squares", "(SELECT count(*) FROM other)", None)
                .map(drop),
            "another table",
        );
        let page = crate::TableQuery {
            filter: Some(escape.into()),
            ..crate::TableQuery::default()
        };
        refused(
            db.query_table("squares", "geom", &page).map(drop),
            "table filter",
        );
        refused(db.check_filter("squares", escape), "table filter check");
        // The tables are still there and read as before.
        assert_eq!(db.row_count("squares").unwrap(), 2);
        assert!(db.query_json("SELECT name FROM squares").is_ok());
        assert!(
            db.check_style_sql(&SQUARES, &p, Some("pop > 0"), None)
                .is_ok()
        );
    }
    #[test]
    fn geographic_sources_are_clipped() {
        for target in [
            "EPSG:3857",
            "EPSG:8857",
            "EPSG:3035",
            "+proj=robin +lon_0=150",
        ] {
            let clipped = clip_expr("\"geom\"", "EPSG:4326", target).unwrap();
            assert!(
                clipped.contains("ST_Difference(\"geom\", "),
                "{target}: {clipped}"
            );
            assert_eq!(
                transform_expr("\"geom\"", "EPSG:4326", target),
                format!(
                    "ST_Transform({clipped}, 'EPSG:4326', {}, true)",
                    quote_literal(target)
                )
            );
        }
        // The same CRS, a projected source, a geographic target, or a
        // projection without a known domain: no clip.
        for (source, target) in [
            ("EPSG:4326", "EPSG:4326"),
            ("EPSG:2056", "EPSG:3857"),
            ("EPSG:3857", "EPSG:4326"),
            ("EPSG:4326", "EPSG:4269"),
            ("EPSG:4326", "+proj=cass +lat_0=50"),
        ] {
            assert_eq!(
                clip_expr("\"geom\"", source, target),
                None,
                "{source} → {target}"
            );
        }
        assert_eq!(
            transform_expr("\"geom\"", "EPSG:4326", "EPSG:4326"),
            "\"geom\""
        );
        assert_eq!(
            transform_expr("\"geom\"", "EPSG:2056", "EPSG:3857"),
            "ST_Transform(\"geom\", 'EPSG:2056', 'EPSG:3857', true)"
        );
    }

    #[test]
    fn geometry_type_parsing() {
        assert!(is_geometry_type("GEOMETRY"));
        assert!(is_geometry_type("GEOMETRY('EPSG:4326')"));
        assert!(!is_geometry_type("VARCHAR"));
        assert_eq!(
            parse_geometry_crs("GEOMETRY('EPSG:4326')").as_deref(),
            Some("EPSG:4326")
        );
        assert_eq!(parse_geometry_crs("GEOMETRY"), None);
    }

    fn spatial_available() -> Option<Database> {
        match Database::open_in_memory() {
            Ok(db) => Some(db),
            Err(e) => {
                eprintln!("skipping: spatial extension unavailable ({e})");
                None
            }
        }
    }

    const GEOJSON: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"A","pop":10},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}},
      {"type":"Feature","properties":{"name":"B","pop":20},"geometry":{"type":"Polygon","coordinates":[[[20,20],[30,20],[30,30],[20,30],[20,20]]]}}
    ]}"#;

    #[test]
    fn import_geojson_and_query() {
        let Some(db) = spatial_available() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("squares.geojson");
        std::fs::File::create(&path)
            .unwrap()
            .write_all(GEOJSON.as_bytes())
            .unwrap();

        let s = db.import_vector(&path, "squares").unwrap();
        assert_eq!(s.rows, 2);
        assert_eq!(s.geometry_column.as_deref(), Some("geom"));
        assert_eq!(s.crs.as_deref(), Some("EPSG:4326"));
        assert_eq!(s.extent, Some(Bbox::new(0.0, 0.0, 30.0, 30.0)));
        assert_eq!(s.geometry_type.as_deref(), Some("POLYGON"));

        let tables = db.list_tables().unwrap();
        assert_eq!(tables[0].name, "squares");
        let json = db
            .query_json("SELECT name, pop FROM squares ORDER BY pop")
            .unwrap();
        assert_eq!(json[0], r#"{"name":"A","pop":10}"#);

        let style = VectorStyle::default_polygon();
        let (feats, statements) = db
            .statements_run_by(|| {
                db.query_styled(&compile(&style.rules[0], &SQUARES, &params("EPSG:3857")))
            })
            .unwrap();
        let feats = feats.unwrap();
        assert_eq!(feats.len(), 2);
        assert!(feats[0].geojson.starts_with(r#"{"type":"Polygon""#));
        assert!(feats[0].values.is_empty());
        assert_eq!(statements.len(), 1, "{statements:?}");
        assert!(statements[0].starts_with("SELECT \"squares\".rowid"));

        let ext = db
            .extent_transformed("squares", "geom", "EPSG:4326", "EPSG:3857")
            .unwrap()
            .unwrap();
        assert!(ext.min_x.abs() < 1.0 && ext.max_x > 3_000_000.0);
    }

    const SQUARES: TableSource = TableSource {
        table: "squares",
        geometry_column: "geom",
        crs: "EPSG:4326",
        generalized: None,
        extra_where: None,
        feature_id_column: None,
        tile_geometry: false,
    };

    /// Web Mercator coordinates of a longitude and latitude.
    fn mercator(lon: f64, lat: f64) -> (f64, f64) {
        const R: f64 = 6_378_137.0;
        let y = (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0)
            .tan()
            .ln();
        (lon.to_radians() * R, y * R)
    }

    /// A view of 0..30 E, 0..30 N in `target_crs` (EPSG:4326 or EPSG:3857).
    fn params(target_crs: &str) -> RenderParams<'_> {
        view_of(target_crs, Bbox::new(0.0, 0.0, 30.0, 30.0))
    }

    /// A view of `degrees` (lon/lat) in `target_crs`, EPSG:4326 or EPSG:3857.
    fn view_of(target_crs: &str, degrees: Bbox) -> RenderParams<'_> {
        let view_bbox = match target_crs {
            "EPSG:4326" => degrees,
            "EPSG:3857" => {
                let (x0, y0) = mercator(degrees.min_x, degrees.min_y);
                let (x1, y1) = mercator(degrees.max_x, degrees.max_y);
                Bbox::new(x0, y0, x1, y1)
            }
            other => panic!("no view for {other}"),
        };
        RenderParams {
            target_crs,
            scale_denominator: 2e7,
            view_bbox,
            window: None,
        }
    }

    /// The squares table, imported into a fresh database.
    fn squares() -> Option<(Database, tempfile::TempDir)> {
        let db = spatial_available()?;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("squares.geojson");
        std::fs::write(&path, GEOJSON).unwrap();
        db.import_vector(&path, "squares").unwrap();
        Some((db, tmp))
    }

    fn sql<T>(s: &str) -> Expr<T> {
        Expr::Sql { sql: s.into() }
    }

    /// A rule filling with `fill` and stroking `width` wide.
    fn fill_rule(fill: Expr<Color>, width: Expr<f64>, filter: Option<&str>) -> Rule {
        Rule {
            name: "r".into(),
            filter: filter.map(str::to_string),
            min_scale: None,
            max_scale: None,
            symbol: Symbol {
                layers: vec![
                    SymbolLayer::Fill(FillSymbol {
                        color: fill,
                        gradient: None,
                    }),
                    SymbolLayer::Stroke(StrokeSymbol {
                        color: Color::BLACK.into(),
                        width,
                        ..Default::default()
                    }),
                ],
            },
        }
    }

    fn one(db: &Database, sql: &str) -> String {
        let rows = db.query_json(sql).unwrap();
        assert_eq!(rows.len(), 1, "{sql}");
        rows[0].clone()
    }

    #[test]
    fn style_macros_evaluate() {
        let Some(db) = spatial_available() else {
            return;
        };
        assert_eq!(
            one(
                &db,
                "SELECT color_ramp('viridis', 0) AS a, color_ramp('Viridis', 0.5) AS b, \
                 color_ramp('viridis', 1) AS c, color_ramp('viridis', -3) AS lo, \
                 color_ramp('viridis', 7.5) AS hi, color_ramp('viridis', 1 / 16) AS mid"
            ),
            r##"{"a":"#440154","b":"#21908c","c":"#fde725","lo":"#440154","hi":"#fde725","mid":"#461768"}"##
        );
        assert_eq!(
            one(
                &db,
                "SELECT color_ramp('magma', 0) AS m, color_ramp('blues', 1) AS b, \
                 color_ramp('greens', 0.5) AS g, color_ramp('nope', 0.5) AS unknown, \
                 color_ramp('viridis', NULL) AS null_t, color_ramp('viridis', 1::BIGINT) AS int_t"
            ),
            r##"{"m":"#000004","b":"#08306b","g":"#74c476","unknown":null,"null_t":null,"int_t":"#fde725"}"##
        );
        assert_eq!(
            one(
                &db,
                "SELECT interpolate_linear(5, 0, 0, 10, 100) AS mid, \
                 interpolate_linear(-5, 0, 10, 10, 20) AS below, \
                 interpolate_linear(50, 0, 10, 10, 20) AS above, \
                 interpolate_linear(1, 1, 3, 1, 9) AS flat, \
                 interpolate_linear(NULL, 1, 3, 2, 9) AS null_t, \
                 size_by_scale(2, 5e6, 1e7) AS zoomed_in, size_by_scale(2, 0, 1e7) AS zero"
            ),
            r#"{"mid":50.0,"below":10.0,"above":20.0,"flat":3.0,"null_t":null,"zoomed_in":4.0,"zero":2.0}"#
        );
        assert_eq!(
            one(
                &db,
                "SELECT step(4, '#ff0000', 5, '#0000ff') AS s1, step(5, 'a', 5, 'b') AS s2, \
                 step(NULL, 'a', 5, 'b') AS s3, step(4, 1, 5, 2.5) AS n1, \
                 step(6::BIGINT, 1, 5, 2.5) * 2 AS n2, step(NULL, 1, 5, 2) AS n3"
            ),
            r##"{"s1":"#ff0000","s2":"b","s3":null,"n1":1.0,"n2":5.0,"n3":null}"##
        );
    }

    #[test]
    fn styled_queries_evaluate_properties_per_feature() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let rule = fill_rule(
            sql("color_ramp('viridis', pop / 20)"),
            sql("pop / 10 * scale_denominator / 2e7 -- points"),
            None,
        );
        let mut rows = db
            .query_styled(&compile(&rule, &SQUARES, &params("EPSG:3857")))
            .unwrap();
        rows.sort_by_key(|r| r.feature_id);
        let values: Vec<_> = rows.iter().map(|r| r.values.clone()).collect();
        let text = |s: &str| Some(SlotValue::Text(s.into()));
        assert_eq!(
            values,
            [
                vec![text("#21908c"), Some(SlotValue::Number(1.0))],
                vec![text("#fde725"), Some(SlotValue::Number(2.0))],
            ]
        );

        // The filter selects features; NULLs and non-numbers come back as None.
        let rule = fill_rule(
            sql("CASE WHEN pop > 100 THEN '#ff0000' END"),
            sql("name"),
            Some("pop > 15 AND ST_Intersects(geom, view_bbox)"),
        );
        let rows = db
            .query_styled(&compile(&rule, &SQUARES, &params("EPSG:3857")))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].values, [None, None]);
    }

    /// A label's text is read as text, whatever the expression's type, and
    /// its size and priority as numbers.
    #[test]
    fn label_slots_read_text_and_numbers() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let mut label = carto_core::LabelSymbol::new(sql("name || ' ' || pop"));
        label.priority = sql("pop");
        label.size = sql("pop / 2");
        let rule = Rule {
            name: "r".into(),
            filter: None,
            min_scale: None,
            max_scale: None,
            symbol: Symbol {
                layers: vec![SymbolLayer::Label(label.clone())],
            },
        };
        let mut rows = db
            .query_styled(&compile(&rule, &SQUARES, &params("EPSG:3857")))
            .unwrap();
        rows.sort_by_key(|r| r.feature_id);
        let values: Vec<_> = rows.iter().map(|r| r.values.clone()).collect();
        let (text, n) = (
            |s: &str| Some(SlotValue::Text(s.into())),
            |v: f64| Some(SlotValue::Number(v)),
        );
        assert_eq!(
            values,
            [
                vec![text("A 10"), n(5.0), n(10.0)],
                vec![text("B 20"), n(10.0), n(20.0)],
            ]
        );
        // A number as text is text.
        label.text = sql("pop");
        let rule = Rule {
            symbol: Symbol {
                layers: vec![SymbolLayer::Label(label)],
            },
            ..rule
        };
        let rows = db
            .query_styled(&compile(&rule, &SQUARES, &params("EPSG:3857")))
            .unwrap();
        assert!(
            rows.iter().all(
                |r| matches!(&r.values[0], Some(SlotValue::Text(t)) if t == "10" || t == "20")
            ),
            "{rows:?}"
        );
    }

    /// `view_bbox` as the style sees it, read back through a colour slot:
    /// the features for which `ST_Intersects(geom, view_bbox)` holds (by
    /// `name`), and the rectangle.
    fn view_bbox_in(
        db: &Database,
        source: &TableSource,
        params: &RenderParams,
    ) -> (Vec<String>, Bbox) {
        let rule = fill_rule(
            sql(
                "printf('%.17g %.17g %.17g %.17g %s %s', ST_XMin(view_bbox), ST_YMin(view_bbox), \
                 ST_XMax(view_bbox), ST_YMax(view_bbox), name, ST_Intersects(geom, view_bbox))",
            ),
            1.0.into(),
            None,
        );
        let q = compile(&rule, source, params);
        let rows = db
            .query_styled(&q)
            .unwrap_or_else(|e| panic!("{e}: {}", q.sql));
        let mut names = Vec::new();
        let mut bbox = None;
        for row in rows {
            let Some(SlotValue::Text(t)) = &row.values[0] else {
                panic!("{:?}", row.values);
            };
            let parts: Vec<&str> = t.split(' ').collect();
            let n: Vec<f64> = parts[..4].iter().map(|v| v.parse().unwrap()).collect();
            bbox = Some(Bbox::new(n[0], n[1], n[2], n[3]));
            if parts[5] == "true" {
                names.push(parts[4].to_string());
            }
        }
        names.sort();
        (names, bbox.expect("the table has features"))
    }

    fn assert_near(actual: Bbox, expected: [f64; 4], tolerance: f64) {
        let a = [actual.min_x, actual.min_y, actual.max_x, actual.max_y];
        for (a, e) in a.iter().zip(expected) {
            assert!((a - e).abs() <= tolerance, "{actual:?} vs {expected:?}");
        }
    }

    /// `view_bbox` is in the layer's CRS, like `geom`, whatever the map
    /// CRS, so `ST_Intersects(geom, view_bbox)` selects what is in view.
    #[test]
    fn view_bbox_is_in_the_layers_crs() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        // A (0..10) is in a view of 0..12 E/N, B (20..30) is not.
        let near_a = Bbox::new(0.0, 0.0, 12.0, 12.0);

        // One CRS: the view itself.
        let (names, bbox) = view_bbox_in(&db, &SQUARES, &view_of("EPSG:4326", near_a));
        assert_eq!(names, ["A"]);
        assert_eq!(bbox, near_a);

        // A Web Mercator map: the view in degrees, padded by 1/32 per side.
        // (In map units, metres, the same filter compared degrees with
        // metres and kept nothing.)
        let (names, bbox) = view_bbox_in(&db, &SQUARES, &view_of("EPSG:3857", near_a));
        assert_eq!(names, ["A"]);
        assert_near(bbox, [-0.375, -0.375, 12.375, 12.375], 1e-6);

        // A whole-world Equal Earth view reaches beyond the edge of the
        // world, where inverse projection gives wrong coordinates: the
        // whole world.
        let world_ee = RenderParams {
            target_crs: "EPSG:8857",
            scale_denominator: 1e8,
            view_bbox: Bbox::new(-2e7, -1e7, 2e7, 1e7),
            window: None,
        };
        let (names, bbox) = view_bbox_in(&db, &SQUARES, &world_ee);
        assert_eq!(names, ["A", "B"]);
        assert_eq!(bbox, Bbox::new(-180.0, -90.0, 180.0, 90.0));

        // A polar stereographic view with the north pole off the sample
        // grid still reaches the pole, at every longitude.
        let polar = RenderParams {
            target_crs: "EPSG:3413",
            scale_denominator: 1e8,
            view_bbox: Bbox::new(-2.9e6, -3.1e6, 3.3e6, 2.7e6),
            window: None,
        };
        let (names, bbox) = view_bbox_in(&db, &SQUARES, &polar);
        assert!(names.is_empty(), "{names:?}");
        assert_eq!(
            (bbox.min_x, bbox.max_x, bbox.max_y),
            (-180.0, 180.0, 90.0),
            "{bbox:?}"
        );
        assert!(bbox.min_y > 40.0 && bbox.min_y < 60.0, "{bbox:?}");

        // A projected layer (Web Mercator) on a geographic map: metres.
        db.execute_batch(
            "CREATE TABLE merc AS SELECT name, pop, \
             ST_Transform(geom, 'EPSG:4326', 'EPSG:3857', true) AS geom FROM squares",
        )
        .unwrap();
        let merc = TableSource {
            table: "merc",
            geometry_column: "geom",
            crs: "EPSG:3857",
            generalized: None,
            extra_where: None,
            feature_id_column: None,
            tile_geometry: false,
        };
        let (names, bbox) = view_bbox_in(&db, &merc, &view_of("EPSG:4326", near_a));
        assert_eq!(names, ["A"]);
        let (x1, y1) = mercator(12.0, 12.0);
        assert_near(
            bbox,
            [-x1 / 32.0, -y1 / 32.0, x1 + x1 / 32.0, y1 + y1 / 32.0],
            1e-3,
        );
        // ... and beyond the edge of an Equal Earth world: everything.
        let (names, bbox) = view_bbox_in(&db, &merc, &world_ee);
        assert_eq!(names, ["A", "B"]);
        assert_eq!(bbox, Bbox::new(-1e12, -1e12, 1e12, 1e12));
    }

    /// WGS 84 as WKT, without an authority code.
    const WGS84_WKT: &str = r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]]"#;

    /// Geographic is what GDAL reads in the definition, not a list of names.
    #[test]
    fn geographic_crss_are_known_by_their_definition() {
        for crs in [
            "EPSG:4326",
            "epsg:4269",
            "OGC:CRS84",
            // GDA94, and WGS 84 in 3D.
            "EPSG:4283",
            "EPSG:4979",
            WGS84_WKT,
            "+proj=longlat +ellps=GRS80 +no_defs",
            // NTF (Paris), which counts in grads (#132).
            "EPSG:4807",
        ] {
            assert!(is_geographic(crs), "{crs}");
            assert!(is_geographic(crs), "{crs}, answered again");
        }
        for crs in [
            "EPSG:3857",
            "EPSG:8857",
            "ESRI:54030",
            // A rotated pole.
            "+proj=ob_tran +o_proj=longlat +o_lon_p=0 +o_lat_p=40 +lon_0=10 +datum=WGS84 +no_defs",
            "not a crs",
        ] {
            assert!(!is_geographic(crs), "{crs}");
        }
    }

    /// A geographic layer reads the same features through its window as
    /// without one, and `view_bbox` holds them alike, whatever its CRS is
    /// called (#115). In a polar stereographic view P lies nearer the pole
    /// than any sample of the view, which only the geographic rules reach;
    /// S is out of view.
    #[test]
    fn geographic_layers_read_alike_whatever_their_crs_string() {
        let Some(db) = spatial_available() else {
            return;
        };
        db.execute_batch(
            "CREATE TABLE polar AS SELECT * FROM (VALUES ('P', ST_Point(100, 89.9)), \
             ('Q', ST_Point(0, 70)), ('R', ST_Point(135, 75)), ('S', ST_Point(10, 10))) \
             t(name, geom)",
        )
        .unwrap();
        let view = Bbox::new(-2.9e6, -3.1e6, 3.3e6, 2.7e6);
        let params = |window| RenderParams {
            target_crs: "EPSG:3413",
            scale_denominator: 1e8,
            view_bbox: view,
            window,
        };
        for crs in ["EPSG:4326", "EPSG:4283", WGS84_WKT] {
            let source = TableSource {
                table: "polar",
                geometry_column: "geom",
                crs,
                generalized: None,
                extra_where: None,
                feature_id_column: None,
                tile_geometry: false,
            };
            let (names, bbox) = view_bbox_in(&db, &source, &params(None));
            assert_eq!(names, ["P", "Q", "R"], "{crs}");
            assert_eq!((bbox.min_x, bbox.max_x, bbox.max_y), (-180.0, 180.0, 90.0));
            let window = crate::layer_window(view, crs, "EPSG:3413");
            assert!(window.is_some_and(|w| w.max_y == 90.0), "{crs}: {window:?}");
            let (through, _) = view_bbox_in(&db, &source, &params(window));
            assert_eq!(through, names, "{crs}: through the window");
        }
    }

    /// A layer imported from `params.geojson` (table `params`, the
    /// parameters' alias before `__carto_params`) renders, with and without
    /// SQL that reads the parameters and the table's columns by table name.
    #[test]
    fn a_table_named_params_renders() {
        let Some(db) = spatial_available() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("params.geojson");
        std::fs::write(&path, GEOJSON).unwrap();
        let table = crate::sanitize_table_name("params");
        db.import_vector(&path, &table).unwrap();
        let source = TableSource {
            table: &table,
            ..SQUARES
        };
        for rule in [
            VectorStyle::default_polygon().rules.remove(0),
            fill_rule(
                sql("step(scale_denominator, '#ff0000', 1e9, '#0000ff')"),
                1.0.into(),
                Some("ST_Intersects(geom, view_bbox) AND params.pop > 0"),
            ),
        ] {
            let q = compile(&rule, &source, &params("EPSG:3857"));
            let rows = db
                .query_styled(&q)
                .unwrap_or_else(|e| panic!("{e}: {}", q.sql));
            assert_eq!(rows.len(), 2);
        }

        // A column named like a parameter makes the bare name ambiguous (an
        // error, as the module docs say); qualified, both can be read.
        db.execute_batch("CREATE TABLE amb AS SELECT 5.0 AS scale_denominator, geom FROM params")
            .unwrap();
        let amb = TableSource {
            table: "amb",
            ..SQUARES
        };
        let width = |expr: &str| {
            let rule = fill_rule(Color::WHITE.into(), sql(expr), None);
            db.query_styled(&compile(&rule, &amb, &params("EPSG:3857")))
                .map(|rows| rows[0].values.clone())
        };
        assert!(matches!(width("scale_denominator"), Err(DataError::Db(_))));
        assert_eq!(
            width("amb.scale_denominator").unwrap(),
            [Some(SlotValue::Number(5.0))]
        );
        assert_eq!(
            width("__carto_params.scale_denominator").unwrap(),
            [Some(SlotValue::Number(2e7))]
        );
    }

    /// The style inspector's check (#161): a filter or one expression is
    /// compiled as a render would and refused with the render's words, but
    /// only prepared, never run, so a smuggled statement does nothing.
    #[test]
    fn check_style_sql_binds_without_running() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let p = params("EPSG:3857");
        let check = |filter: Option<&str>, property: Option<(Property, &str)>| {
            let (result, statements) = db
                .statements_run_by(|| db.check_style_sql(&SQUARES, &p, filter, property))
                .unwrap();
            // At most the prepared query (DuckDB logs what it prepares) and
            // the no-op that recovers the connection after a failure.
            assert!(
                statements
                    .iter()
                    .all(|s| s.starts_with("SELECT \"squares\".rowid") || s == "SELECT 1"),
                "{statements:?}"
            );
            assert_eq!(db.row_count("squares").unwrap(), 2);
            result.map_err(|e| match e {
                DataError::Db(e) => e.to_string(),
                other => panic!("not a database error: {other}"),
            })
        };
        assert_eq!(check(Some("pop > 5"), None), Ok(()));
        assert_eq!(check(None, None), Ok(()));
        for (property, sql) in [
            (Property::FillColor, "color_ramp('viridis', pop / 20)"),
            (
                Property::StrokeWidth,
                "size_by_scale(1, scale_denominator, 1e7)",
            ),
            (Property::LabelText, "name || ' ' || pop"),
            (
                Property::LabelHaloWidth,
                "interpolate_linear(pop, 0, 1, 20, 3)",
            ),
            (
                Property::MarkerStrokeColor,
                "step(pop, '#000000', 15, '#ffffff')",
            ),
            (Property::LabelPriority, "pop"),
        ] {
            assert_eq!(check(None, Some((property, sql))), Ok(()), "{sql}");
        }
        // A filter may use the view as well.
        assert_eq!(check(Some("ST_Intersects(geom, view_bbox)"), None), Ok(()));
        // Only running finds a failed cast: nothing runs, so it passes.
        assert_eq!(check(Some("CAST(name AS INTEGER) > 0"), None), Ok(()));

        let refused = |filter, property| check(filter, property).unwrap_err();
        let unknown = refused(
            None,
            Some((Property::FillColor, "color_ramp('viridis', population)")),
        );
        assert!(
            unknown.starts_with("Binder Error: Referenced column \"population\" not found"),
            "{unknown}"
        );
        let syntax = refused(Some("pop >"), None);
        assert!(syntax.starts_with("Parser Error: syntax error"), "{syntax}");
        let smuggled = refused(Some("true) ; DROP TABLE squares; SELECT (1"), None);
        assert_eq!(smuggled, "Multiple statements provided");
        let smuggled = refused(
            None,
            Some((
                Property::LabelColor,
                "'#fff') AS VARCHAR) AS p0 FROM squares; DROP TABLE squares; SELECT CAST(('#fff'",
            )),
        );
        assert_eq!(smuggled, "Multiple statements provided");
        // An unknown function, as the binder finds it.
        let unknown = refused(None, Some((Property::StrokeWidth, "nope(pop)")));
        assert!(
            unknown.starts_with("Catalog Error: Scalar Function with name nope does not exist"),
            "{unknown}"
        );
        // A query parameter of the style's own, which preparing alone could
        // not bind, is refused as the render refuses it (#187), but a `?`
        // in a string literal is text.
        for filter in ["pop > ?", "pop > $1", "pop > $1 AND pop < $1", "pop > $p"] {
            assert_eq!(refused(Some(filter), None), NO_PARAMETERS, "{filter}");
        }
        assert_eq!(
            refused(None, Some((Property::LabelText, "name || ?"))),
            NO_PARAMETERS
        );
        assert_eq!(check(Some("name <> '?' AND name <> '$1'"), None), Ok(()));
        assert_eq!(
            check(None, Some((Property::LabelText, "name || ' ?'"))),
            Ok(())
        );

        // Whatever the map CRS: preparing binds the whole query only when
        // DuckDB can type every render parameter without its value, and
        // `view_bbox` is written differently for one CRS, another, and a
        // view past the edge of the projection.
        for target_crs in ["EPSG:4326", "EPSG:3857", "EPSG:8857"] {
            for view_bbox in [
                Bbox::new(0.0, 0.0, 30.0, 30.0),
                Bbox::new(-2e7, -9e6, 2e7, 9e6),
            ] {
                let p = RenderParams {
                    target_crs,
                    scale_denominator: 1e7,
                    view_bbox,
                    window: None,
                };
                let property = Some((Property::FillColor, "population"));
                let result = db.check_style_sql(&SQUARES, &p, None, property);
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("Referenced column \"population\" not found"),
                    "{target_crs} {view_bbox:?}"
                );
                assert!(
                    db.check_style_sql(&SQUARES, &p, Some("pop > 5"), None)
                        .is_ok()
                );
            }
        }
    }

    #[test]
    fn bad_style_sql_is_a_database_error_and_runs_one_statement() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        for rule in [
            fill_rule(sql("no_such_column"), 1.0.into(), None),
            fill_rule(sql("color_ramp('viridis')"), 1.0.into(), None),
            fill_rule(Color::WHITE.into(), sql("1 +"), None),
            fill_rule(sql("color_ramp('viridis', name)"), 1.0.into(), None),
            fill_rule(Color::WHITE.into(), 1.0.into(), Some("pop >")),
            // Escaping the expression to run a second statement is an error.
            fill_rule(
                Color::WHITE.into(),
                1.0.into(),
                Some("true) ; DROP TABLE squares; SELECT (1"),
            ),
            fill_rule(
                sql("'#fff') AS p0 FROM squares; DROP TABLE squares; SELECT ('#fff'"),
                1.0.into(),
                None,
            ),
            // Errors raised while the query runs, not while it is prepared.
            fill_rule(
                sql("CASE WHEN CAST(name AS INTEGER) > 0 THEN '#ff0000' END"),
                1.0.into(),
                None,
            ),
            fill_rule(
                Color::WHITE.into(),
                1.0.into(),
                Some("CAST(name AS INTEGER) > 0"),
            ),
            fill_rule(sql("error('boom')"), 1.0.into(), None),
        ] {
            let q = compile(&rule, &SQUARES, &params("EPSG:3857"));
            let (result, statements) = db.statements_run_by(|| db.query_styled(&q)).unwrap();
            assert!(matches!(result, Err(DataError::Db(_))), "{}", q.sql);
            // At most the style's query, then the no-op that recovers the
            // connection (defence against #95): no statement smuggled in by
            // the style.
            assert!(
                statements
                    .iter()
                    .all(|s| s.starts_with("SELECT \"squares\".rowid") || s == "SELECT 1"),
                "{statements:?}"
            );
            assert_eq!(db.row_count("squares").unwrap(), 2);
        }
    }

    /// A render refuses style SQL with a query parameter of its own, as the
    /// check does (#187), and runs nothing; a `'?'` in a string literal
    /// draws.
    #[test]
    fn style_sql_query_parameters_are_refused_by_the_render() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let render = |rule: &Rule| {
            let q = compile(rule, &SQUARES, &params("EPSG:3857"));
            let (result, statements) = db.statements_run_by(|| db.query_styled(&q)).unwrap();
            (result, statements)
        };
        for rule in [
            fill_rule(Color::WHITE.into(), 1.0.into(), Some("pop > ?")),
            fill_rule(Color::WHITE.into(), 1.0.into(), Some("pop > $1")),
            fill_rule(Color::WHITE.into(), 1.0.into(), Some("pop > $p")),
            fill_rule(sql("step(pop, '#000000', ?, '#ffffff')"), 1.0.into(), None),
        ] {
            let (result, statements) = render(&rule);
            match result {
                Err(DataError::Db(e)) => assert_eq!(e.to_string(), NO_PARAMETERS),
                other => panic!("{rule:?}: {other:?}"),
            }
            assert!(statements.is_empty(), "{statements:?}");
        }
        let rule = fill_rule(
            sql("CASE WHEN name <> '?' THEN '#ff0000' END"),
            1.0.into(),
            Some("name <> '$1'"),
        );
        let (rows, _) = render(&rule);
        assert_eq!(rows.unwrap().len(), 2);
    }

    /// A `SELECT` the serializer cannot write is refused by [`one_select`]
    /// (#322), with or without a `?` of the style's own, for the check and
    /// the render alike; the prepared statement's parameter count stays as
    /// a second guard.
    /// How [`one_select`] refuses the `PIVOT` with an expression in its `IN`
    /// list that the tests use, which the serializer cannot write.
    const UNSERIALIZABLE_PIVOT: &str = "SQL must stay one SELECT the engine can inspect: \
        Serialization Error: Cannot serialize non-constant expression \
        'CAST((1 + 1) AS INTEGER)' in pivot list when targeting database storage version \
        'v0.10.2'";

    #[test]
    fn unserializable_style_sql_with_a_parameter_is_refused() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let pivot = "(SELECT CASE WHEN \"2\" = ? THEN '#ff0000' END \
                     FROM (SELECT 1 AS x, 2 AS y) PIVOT (sum(x) FOR y IN (CAST(1 + 1 AS INTEGER))))";
        let p = params("EPSG:3857");
        let q = compile(&fill_rule(sql(pivot), 1.0.into(), None), &SQUARES, &p);
        let refused = |r: Result<_, DataError>| match r {
            Err(DataError::Db(e)) => e.to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(refused(db.query_styled(&q).map(drop)), UNSERIALIZABLE_PIVOT);
        assert_eq!(
            refused(db.check_style_sql(&SQUARES, &p, None, Some((Property::FillColor, pivot)))),
            UNSERIALIZABLE_PIVOT
        );
    }

    /// Style SQL that would make the query more than one statement is
    /// refused before anything runs, whichever part of the style ends the
    /// statement: DuckDB's parser counts the statements of the whole query.
    #[test]
    fn smuggled_statements_are_refused_before_anything_runs() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let filter = |f: &str| fill_rule(Color::WHITE.into(), 1.0.into(), Some(f));
        for rule in [
            filter("true) ; DROP TABLE squares; SELECT (1"),
            fill_rule(
                sql(
                    "'#fff') AS VARCHAR) AS p0 FROM squares; DROP TABLE squares; \
                     SELECT CAST(('#fff'",
                ),
                1.0.into(),
                None,
            ),
            // Two `SELECT`s are two statements too.
            filter("true) ; SELECT (1"),
            // The fill opens a comment that the filter closes: neither part
            // ends the statement on its own, the whole query does.
            fill_rule(
                sql("/*"),
                1.0.into(),
                Some("*/ '#fff') AS VARCHAR) AS p0 FROM squares; DROP TABLE squares; SELECT (1"),
            ),
        ] {
            let q = compile(&rule, &SQUARES, &params("EPSG:3857"));
            let (result, statements) = db.statements_run_by(|| db.query_styled(&q)).unwrap();
            let Err(DataError::Db(e)) = result else {
                panic!("{result:?}: {}", q.sql);
            };
            assert!(
                matches!(e, duckdb::Error::MultipleStatement),
                "{e:?}: {}",
                q.sql
            );
            assert!(e.to_string().contains("Multiple statements"), "{e}");
            assert!(statements.is_empty(), "{statements:?}");
            assert_eq!(db.row_count("squares").unwrap(), 2);
        }

        // A syntax error anywhere is the parser's error, and nothing runs.
        let q = compile(&filter("pop >"), &SQUARES, &params("EPSG:3857"));
        let (result, statements) = db.statements_run_by(|| db.query_styled(&q)).unwrap();
        let message = result.unwrap_err().to_string();
        assert!(message.contains("Parser Error: syntax error"), "{message}");
        assert!(!message.contains('\n'), "{message}");
        assert!(statements.is_empty(), "{statements:?}");

        // A `?` in style SQL is not a render parameter: the count is wrong.
        let q = compile(&filter("pop > ?"), &SQUARES, &params("EPSG:3857"));
        assert!(matches!(db.query_styled(&q), Err(DataError::Db(_))));

        // Why preparing the query is not the check: the duckdb crate runs
        // every statement but the last of a string that holds several. If
        // this fails, it no longer does, and the check could go.
        db.execute_batch("CREATE TABLE victim AS SELECT 1 AS x")
            .unwrap();
        drop(db.conn().prepare("SELECT 1; DROP TABLE victim; SELECT 2"));
        assert!(
            db.row_count("victim").is_err(),
            "duckdb::Connection::prepare no longer runs earlier statements"
        );
        assert_eq!(db.row_count("squares").unwrap(), 2);
    }

    /// Every refusal of a style query ([`one_select`]) names its cause, and
    /// "Multiple statements provided" means more than one statement. What
    /// DuckDB's serializer answers, recorded with the DuckDB the engine links
    /// (`SELECT version()` is v1.5.6, from the duckdb crate 1.10506.0); each
    /// row asserts the `error_type`:
    ///
    /// - It parses the whole string first. A syntax error, or a construct
    ///   the parser refuses (`SELECT … INTO`), is `parser`, with the
    ///   parser's message ("syntax error at end of input", "SELECT INTO not
    ///   supported!"); nothing says how many statements there were.
    /// - It then serializes the statements in order, and stops at the first
    ///   that is not a `SELECT` (`CREATE`, `INSERT`, `EXPLAIN`, `SET`,
    ///   `PRAGMA`, `BEGIN`, or the statements DuckDB adds for a `PIVOT`
    ///   without an `IN` list) with `not implemented`, "Only SELECT
    ///   statements can be serialized to json!": the same answer whether
    ///   that statement is alone or smuggled between two `SELECT`s, so the
    ///   statements are counted without it ([`count_statements`]).
    /// - A `SELECT` it cannot write is `serialization`: a `PIVOT` whose `IN`
    ///   list holds an expression, "Cannot serialize non-constant expression
    ///   'CAST((1 + 1) AS INTEGER)' in pivot list when targeting database
    ///   storage version 'v0.10.2'". DuckDB would run it, but its tree
    ///   cannot be read, so since #322 it is refused ([`UNINSPECTABLE`]).
    /// - Every other `SELECT` tried serializes, DuckDB's own syntax
    ///   included, with no `error_type`. So does SQL that holds no
    ///   statement, with none listed.
    #[test]
    fn style_query_refusals_name_their_cause() {
        const MULTIPLE: &str = "Multiple statements provided";
        let parser = parser_connection().unwrap();
        let tables = Connection::open_in_memory().unwrap();
        tables
            .execute_batch(
                "CREATE TABLE t (x INTEGER, y INTEGER); INSERT INTO t VALUES (1, 1), (2, 2); \
                 CREATE TABLE u (z INTEGER); INSERT INTO u VALUES (1);",
            )
            .unwrap();
        let not_implemented = Some("not implemented");
        for (sql, error_type, refusal) in [
            // One statement that is not a `SELECT`.
            (
                "CREATE TABLE v (x INTEGER)",
                not_implemented,
                Some(NOT_A_SELECT),
            ),
            (
                "INSERT INTO t VALUES (3, 3)",
                not_implemented,
                Some(NOT_A_SELECT),
            ),
            ("EXPLAIN SELECT 1", not_implemented, Some(NOT_A_SELECT)),
            ("SET threads = 1", not_implemented, Some(NOT_A_SELECT)),
            ("PRAGMA show_tables", not_implemented, Some(NOT_A_SELECT)),
            // More than one, whatever the serializer made of them.
            (
                "SELECT 1; DROP TABLE t; SELECT 2",
                not_implemented,
                Some(MULTIPLE),
            ),
            ("SELECT 1; BEGIN; SELECT 2", not_implemented, Some(MULTIPLE)),
            ("SELECT 1; SELECT 2", None, Some(MULTIPLE)),
            (
                "SELECT 1; SELECT * FROM t PIVOT (sum(x) FOR y IN (CAST(1 + 1 AS INTEGER)))",
                Some("serialization"),
                Some(MULTIPLE),
            ),
            // Counted as DuckDB runs them: a `PIVOT` that reads its `IN`
            // list from the data runs a statement of its own first.
            (
                "SELECT * FROM (PIVOT t ON y USING sum(x))",
                not_implemented,
                Some(MULTIPLE),
            ),
            // DuckDB binds a `PRAGMA` as it counts: one it cannot bind is
            // its error, and no count.
            (
                "SELECT 1; PRAGMA nope; SELECT 2",
                not_implemented,
                Some("Catalog Error: Pragma Function with name nope does not exist!"),
            ),
            // The parser's errors, in its words.
            (
                "SELECT 1 FROM",
                Some("parser"),
                Some("Parser Error: syntax error at end of input"),
            ),
            (
                "SELECT 1 INTO v",
                Some("parser"),
                Some("Parser Error: SELECT INTO not supported!"),
            ),
            ("-- nothing", None, Some(NO_STATEMENT)),
            // Query parameters, where the caller binds none (#187); a `$name`
            // beside a `?` does not even parse into a statement.
            ("SELECT ? FROM t", None, Some(NO_PARAMETERS)),
            ("SELECT x FROM t WHERE x > $1", None, Some(NO_PARAMETERS)),
            (
                "SELECT x FROM t WHERE x > $a AND y > ?",
                not_implemented,
                Some(NO_PARAMETERS),
            ),
            (
                "SELECT '?', '$1', '\"class\":\"PARAMETER\"' FROM t",
                None,
                None,
            ),
            // `SELECT`s, in DuckDB's own syntax too.
            ("FROM t SELECT x", None, None),
            ("SELECT * FROM t PIVOT (sum(x) FOR y IN (1, 2))", None, None),
            ("SELECT * FROM t POSITIONAL JOIN u", None, None),
            ("SELECT * FROM t ASOF JOIN u ON x >= z", None, None),
            (
                "WITH RECURSIVE r (n) USING KEY (n) AS \
                 (SELECT 1 UNION SELECT n + 1 FROM r WHERE n < 3) SELECT * FROM r",
                None,
                None,
            ),
            (
                "WITH c AS MATERIALIZED (SELECT 1 AS a) SELECT * FROM c",
                None,
                None,
            ),
            ("SELECT 1 AS a UNION ALL BY NAME SELECT 2 AS a", None, None),
            ("SELECT list_transform([x], v -> v + 1) FROM t", None, None),
            ("SELECT COLUMNS('x') FROM t", None, None),
            ("SUMMARIZE t", None, None),
            // `SELECT`s that the serializer cannot write: DuckDB would run
            // them, but what they read cannot be checked (#322).
            (
                "SELECT * FROM t PIVOT (sum(x) FOR y IN (CAST(1 + 1 AS INTEGER), 1))",
                Some("serialization"),
                Some(UNSERIALIZABLE_PIVOT),
            ),
            (
                "SELECT (SELECT \"2\" FROM t PIVOT (sum(x) FOR y IN (CAST(1 + 1 AS INTEGER))))",
                Some("serialization"),
                Some(UNSERIALIZABLE_PIVOT),
            ),
        ] {
            let kind: Option<String> = parser
                .query_row(
                    "SELECT json_extract_string(json_serialize_sql(CAST(? AS VARCHAR)), \
                     '$.error_type')",
                    [sql],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(kind.as_deref(), error_type, "{sql}");
            match (one_select(&parser, sql, 0, &["t", "u"]), refusal) {
                (Ok(()), None) => {
                    let mut stmt = tables.prepare(sql).unwrap();
                    assert!(stmt.query([]).unwrap().next().unwrap().is_some(), "{sql}");
                }
                (Err(DataError::Db(e)), Some(refusal)) => {
                    assert_eq!(e.to_string(), refusal, "{sql}");
                    assert_eq!(
                        matches!(e, duckdb::Error::MultipleStatement),
                        refusal == MULTIPLE,
                        "{sql}"
                    );
                }
                (result, _) => panic!("{sql}: {result:?}"),
            }
        }
        // Style SQL with such a `SELECT` is refused before anything runs
        // (#322): what it reads cannot be seen, and it could read a file.
        let Some((db, _tmp)) = squares() else {
            return;
        };
        for from in ["(SELECT 1 AS x, 2 AS y)", "read_csv('/etc/passwd')"] {
            let pivot = format!(
                "(SELECT CASE WHEN \"2\" = 1 THEN '#ff0000' END \
                 FROM {from} PIVOT (sum(x) FOR y IN (CAST(1 + 1 AS INTEGER))))"
            );
            let q = compile(
                &fill_rule(sql(&pivot), 1.0.into(), None),
                &SQUARES,
                &params("EPSG:3857"),
            );
            let (result, statements) = db.statements_run_by(|| db.query_styled(&q)).unwrap();
            let Err(DataError::Db(e)) = result else {
                panic!("{from}: {result:?}");
            };
            assert!(e.to_string().starts_with(UNINSPECTABLE), "{from}: {e}");
            assert!(statements.is_empty(), "{statements:?}");
        }
    }

    /// [`verdict`] lets one statement through only when the serializer
    /// wrote it; `serialization` is refused since #322 ([`UNINSPECTABLE`]),
    /// and a class it was not decided for,
    /// which DuckDB 1.5.6 does not report for one statement, is refused in
    /// DuckDB's words, on one line. More than one statement stays "Multiple
    /// statements provided" whatever the class.
    #[test]
    fn single_statement_verdicts_let_through_only_serialized_selects() {
        let refused =
            |statements, error_type, message| match verdict(statements, error_type, message) {
                Err(DataError::Db(e)) => Some(e),
                Ok(()) => None,
                Err(e) => panic!("{e:?}"),
            };
        assert!(refused(1, None, "").is_none());
        assert_eq!(
            refused(1, Some("serialization"), "Cannot serialize")
                .map(|e| e.to_string())
                .as_deref(),
            Some(format!("{UNINSPECTABLE}: Serialization Error: Cannot serialize").as_str())
        );
        for (error_type, message, words) in [
            (
                "internal",
                "Attempted to dereference unique_ptr that is NULL!\nLINE 1: …",
                "Internal Error: Attempted to dereference unique_ptr that is NULL!",
            ),
            ("made up", "a new class", "Made up Error: a new class"),
            (
                "not implemented",
                "Unsupported construct\nLINE 1: SELECT …",
                "Not implemented Error: Unsupported construct",
            ),
            (
                "not implemented",
                "Only SELECT statements can be serialized to json!",
                NOT_A_SELECT,
            ),
        ] {
            let e = refused(1, Some(error_type), message).expect(error_type);
            assert_eq!(e.to_string(), words, "{error_type}");
            assert!(!matches!(e, duckdb::Error::MultipleStatement));
        }
        for error_type in [None, Some("serialization"), Some("internal")] {
            assert!(matches!(
                refused(2, error_type, "x"),
                Some(duckdb::Error::MultipleStatement)
            ));
            assert_eq!(
                refused(0, error_type, "x")
                    .map(|e| e.to_string())
                    .as_deref(),
                Some(NO_STATEMENT)
            );
        }
    }

    /// Connections on different threads, as the render thread's parallel
    /// layer builds use them, check their queries on parser connections of
    /// their own, and each check still refuses what it must.
    #[test]
    fn clones_check_style_queries_on_their_own_threads() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let good = compile(
            &fill_rule(Color::WHITE.into(), 1.0.into(), Some("pop > 15")),
            &SQUARES,
            &params("EPSG:3857"),
        );
        let smuggled = compile(
            &fill_rule(
                Color::WHITE.into(),
                1.0.into(),
                Some("true) ; DROP TABLE squares; SELECT (1"),
            ),
            &SQUARES,
            &params("EPSG:3857"),
        );
        std::thread::scope(|s| {
            for _ in 0..4 {
                let clone = db.try_clone().unwrap();
                let (good, smuggled) = (&good, &smuggled);
                s.spawn(move || {
                    for _ in 0..5 {
                        assert_eq!(clone.query_styled(good).unwrap().len(), 1);
                        assert!(matches!(
                            clone.query_styled(smuggled),
                            Err(DataError::Db(duckdb::Error::MultipleStatement))
                        ));
                    }
                });
            }
        });
        assert_eq!(db.row_count("squares").unwrap(), 2);
    }

    #[test]
    fn copy_to_file_persists_tables() {
        let Some(db) = spatial_available() else {
            return;
        };
        db.execute_batch("CREATE TABLE t AS SELECT 1 AS x").unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("data.duckdb");
        db.copy_to_file(&path).unwrap();
        drop(db);
        let reopened = Database::open(&path).unwrap();
        assert_eq!(reopened.row_count("t").unwrap(), 1);
        assert_eq!(
            reopened.list_tables().unwrap().len(),
            1,
            "nothing but the user's tables"
        );
        drop(reopened);

        // The style macros are per connection, not stored in the file.
        let raw = Connection::open(&path).unwrap();
        let macros: i64 = raw
            .query_row(
                "SELECT count(*) FROM duckdb_functions() \
                 WHERE function_name IN ('color_ramp', 'interpolate_linear', 'step', 'size_by_scale')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(macros, 0);
    }

    fn column_names(db: &Database, table: &str) -> Vec<String> {
        db.describe(table)
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect()
    }

    #[test]
    fn vector_import_refuses_reserved_tables_and_columns_without_replacing_data() {
        let Some(db) = spatial_available() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.geojson");
        std::fs::write(&source, GEOJSON).unwrap();
        for table in ["__carto_undo_1", "__CaRtO_geom"] {
            let err = db.import_vector(&source, table).unwrap_err().to_string();
            assert!(err.contains("reserved prefix “__carto_”"), "{err}");
            assert!(!db.has_table(table).unwrap());
        }
        db.import_vector(&source, "original").unwrap();
        let before = db
            .query_json("SELECT name, pop FROM original ORDER BY rowid")
            .unwrap();
        let columns = column_names(&db, "original");
        std::fs::write(&source, GEOJSON.replace("\"name\":", "\"__CaRtO_geom\":")).unwrap();
        let parquet = tmp.path().join("reserved.parquet");
        db.execute_batch(&format!(
            "COPY (SELECT 1 AS __CARTO_value, ST_Point(1, 2) AS geom) TO {} (FORMAT PARQUET)",
            quote_literal(&parquet.to_string_lossy())
        ))
        .unwrap();
        for path in [&source, &parquet] {
            for table in ["original", "new"] {
                let err = db.import_vector(path, table).unwrap_err().to_string();
                assert!(err.contains("reserved prefix “__carto_”"), "{err}");
            }
            assert!(!db.has_table("new").unwrap());
            assert_eq!(column_names(&db, "original"), columns);
            assert_eq!(
                db.query_json("SELECT name, pop FROM original ORDER BY rowid")
                    .unwrap(),
                before
            );
        }
    }

    #[test]
    fn json_queries_cannot_create_reserved_objects_with_injected_statements() {
        let Some(db) = spatial_available() else {
            return;
        };
        let sql = "SELECT 1) q; CREATE TABLE __carto_injected AS SELECT 1 AS x; SELECT to_json(q) FROM (SELECT 1";
        assert!(matches!(
            db.query_json(sql),
            Err(DataError::Db(duckdb::Error::MultipleStatement))
        ));
        assert!(!db.has_table("__carto_injected").unwrap());
    }

    /// A database file, written directly or copied from memory, keeps the
    /// CRS in the geometry column's type once reopened: DuckDB's default
    /// storage format dropped it (#186).
    #[test]
    fn database_files_keep_the_geometry_crs() {
        let Some(mem) = spatial_available() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let geojson = tmp.path().join("squares.geojson");
        std::fs::write(&geojson, GEOJSON).unwrap();
        let file = tmp.path().join("direct.duckdb");
        Database::open(&file)
            .unwrap()
            .import_vector(&geojson, "squares")
            .unwrap();
        mem.import_vector(&geojson, "squares").unwrap();
        let copy = tmp.path().join("copy.duckdb");
        mem.copy_to_file(&copy).unwrap();
        for path in [&file, &copy] {
            let db = Database::open(path).unwrap();
            let storage: String = db
                .conn()
                .query_row(
                    "SELECT tags['storage_version'] FROM duckdb_databases() \
                     WHERE database_name = current_database()",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(storage, format!("{STORAGE_VERSION}+"), "{path:?}");
            assert_eq!(
                db.geometry_crs("squares", "geom").unwrap().as_deref(),
                Some("EPSG:4326"),
                "{path:?}"
            );
        }

        // A file in DuckDB's default format still opens, in its format.
        let old = tmp.path().join("old.duckdb");
        Connection::open(&old)
            .unwrap()
            .execute_batch("CREATE TABLE t AS SELECT 1 AS x")
            .unwrap();
        assert_eq!(Database::open(&old).unwrap().row_count("t").unwrap(), 1);
    }

    /// The `OGC_FID` that `ST_Read` makes up for a format without feature
    /// ids goes when it is the row number, from 0 (GeoJSON) or from 1
    /// (CSV), and stays when it holds the GeoJSON features' own ids.
    #[test]
    fn made_up_feature_ids_are_dropped() {
        let Some(db) = spatial_available() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let write = |name: &str, body: &str| {
            let path = tmp.path().join(name);
            std::fs::write(&path, body).unwrap();
            path
        };
        let plain = write("plain.geojson", GEOJSON);
        db.import_vector(&plain, "plain").unwrap();
        assert_eq!(column_names(&db, "plain"), ["name", "pop", "geom"]);

        let csv = write("points.csv", "name,WKT\na,POINT (1 2)\nb,POINT (3 4)\n");
        db.import_vector(&csv, "points").unwrap();
        assert!(
            !column_names(&db, "points").contains(&"OGC_FID".to_string()),
            "{:?}",
            column_names(&db, "points")
        );

        let ids = write(
            "ids.geojson",
            r#"{"type":"FeatureCollection","features":[
              {"type":"Feature","id":7,"properties":{"name":"A"},"geometry":{"type":"Point","coordinates":[1,2]}},
              {"type":"Feature","id":9,"properties":{"name":"B"},"geometry":{"type":"Point","coordinates":[3,4]}}]}"#,
        );
        db.import_vector(&ids, "ids").unwrap();
        assert_eq!(column_names(&db, "ids"), ["OGC_FID", "name", "geom"]);
        assert_eq!(
            db.query_json("SELECT OGC_FID FROM ids ORDER BY rowid")
                .unwrap(),
            [r#"{"OGC_FID":7}"#, r#"{"OGC_FID":9}"#]
        );
    }

    /// Each Natural Earth fixture imports with the columns GDAL declares, in
    /// order and with the matching DuckDB types (an `Integer` field is an
    /// `INTEGER` column), no made-up `OGC_FID`, and the geometry typed
    /// `GEOMETRY('EPSG:4326')` after the database is reopened. Skipped
    /// without the fixtures (`make fixtures`; CI fetches them).
    #[test]
    fn natural_earth_imports_with_the_declared_schema() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/natural-earth");
        let names = [
            "ne_110m_admin_0_countries",
            "ne_110m_populated_places",
            "ne_110m_rivers_lake_centerlines",
            "ne_110m_lakes",
        ];
        if !names
            .iter()
            .all(|n| dir.join(format!("{n}.geojson")).exists())
        {
            eprintln!(
                "skipped natural_earth_imports_with_the_declared_schema: run `make fixtures`"
            );
            return;
        }
        if spatial_available().is_none() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("data.duckdb");
        let mut declared = Vec::new();
        {
            let db = Database::open(&file).unwrap();
            for name in names {
                let path = dir.join(format!("{name}.geojson"));
                db.import_vector(&path, name).unwrap();
                let meta = unguarded_json(
                    &db,
                    &format!(
                        "SELECT layers[1].fields AS fields FROM ST_Read_Meta({})",
                        quote_literal(&path.to_string_lossy())
                    ),
                );
                let meta: serde_json::Value = serde_json::from_str(&meta[0]).unwrap();
                let fields: Vec<(String, String)> = meta["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| {
                        let gdal = f["type"].as_str().unwrap();
                        let duckdb = match gdal {
                            "Integer" => "INTEGER",
                            "Integer64" => "BIGINT",
                            "Real" => "DOUBLE",
                            "String" => "VARCHAR",
                            other => panic!("{name}: a {other} field"),
                        };
                        (f["name"].as_str().unwrap().to_string(), duckdb.to_string())
                    })
                    .collect();
                declared.push(fields);
            }
        }
        let db = Database::open(&file).unwrap();
        for (name, fields) in names.iter().zip(declared) {
            let columns: Vec<(String, String)> = db
                .describe(name)
                .unwrap()
                .into_iter()
                .map(|c| (c.name, c.data_type))
                .collect();
            let (geom, rest) = columns.split_last().unwrap();
            assert_eq!(
                geom,
                &("geom".to_string(), "GEOMETRY('EPSG:4326')".to_string()),
                "{name}"
            );
            assert_eq!(rest, fields.as_slice(), "{name}");
        }
        // Integers stay integers; POP_EST is a Real in the source, where
        // one country's estimate has a fraction.
        let types: std::collections::HashMap<String, String> = db
            .describe("ne_110m_admin_0_countries")
            .unwrap()
            .into_iter()
            .map(|c| (c.name, c.data_type))
            .collect();
        for (column, ty) in [
            ("scalerank", "INTEGER"),
            ("POP_RANK", "INTEGER"),
            ("GDP_MD", "INTEGER"),
            ("POP_EST", "DOUBLE"),
            ("NAME", "VARCHAR"),
        ] {
            assert_eq!(types[column], ty, "{column}");
        }
        let fractional: i64 = db
            .conn()
            .query_row(
                "SELECT count(*) FROM ne_110m_admin_0_countries WHERE POP_EST <> round(POP_EST)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(fractional > 0);
    }

    /// The coordinates of every polygon in a GeoJSON geometry, one list per
    /// polygon (rings concatenated). Fails on non-finite numbers, which are
    /// not JSON.
    fn polygon_coordinates(geojson: &str) -> Vec<Vec<[f64; 2]>> {
        let v: serde_json::Value =
            serde_json::from_str(geojson).unwrap_or_else(|e| panic!("{e}: {geojson}"));
        let polygons = match v["type"].as_str() {
            Some("Polygon") => vec![v["coordinates"].clone()],
            Some("MultiPolygon") => v["coordinates"].as_array().unwrap().clone(),
            other => panic!("{other:?}: {geojson}"),
        };
        polygons
            .iter()
            .map(|rings| {
                let rings = rings.as_array().unwrap();
                rings
                    .iter()
                    .flat_map(|ring| ring.as_array().unwrap())
                    .map(|p| [p[0].as_f64().unwrap(), p[1].as_f64().unwrap()])
                    .collect()
            })
            .collect()
    }

    /// The projected GeoJSON of every feature of `table` that is not wholly
    /// outside `target`'s domain, as a style query reads it.
    fn projected(db: &Database, table: &str, target: &str) -> Vec<String> {
        projected_from(db, table, "EPSG:4326", target)
    }

    /// [`projected`] for a table in `source_crs`.
    fn projected_from(db: &Database, table: &str, source_crs: &str, target: &str) -> Vec<String> {
        let g = "\"geom\"";
        let clipped = clip_expr(g, source_crs, target).unwrap();
        let sql = format!(
            "SELECT ST_AsGeoJSON({}) AS g FROM {table} WHERE NOT ST_IsEmpty({clipped})",
            transform_expr(g, source_crs, target)
        );
        db.query_json(&sql)
            .unwrap_or_else(|e| panic!("{target}: {e}"))
            .iter()
            .map(|row| {
                let v: serde_json::Value = serde_json::from_str(row).unwrap();
                v["g"].to_string()
            })
            .collect()
    }

    /// The projected x of `(lon, 0)`.
    fn x_of(db: &Database, lon: f64, target: &str) -> f64 {
        let sql = format!(
            "SELECT ST_X(ST_Transform(ST_Point({lon}, 0), 'EPSG:4326', {}, true)) AS x",
            quote_literal(target)
        );
        let v: serde_json::Value = serde_json::from_str(&one(db, &sql)).unwrap();
        v["x"].as_f64().unwrap()
    }

    /// A polygon across the antimeridian, from 170° E to 170° W (written
    /// with longitudes past 180°, as data not split there is), projected
    /// into world maps centred on Greenwich: two pieces, one at each edge of
    /// the map, every coordinate finite and within the map's width. A map
    /// centred on 150° E shows it whole, and cuts a polygon across 30° W
    /// instead.
    #[test]
    fn polygons_across_the_cut_come_back_in_two_pieces() {
        let Some(db) = spatial_available() else {
            return;
        };
        db.execute_batch(
            "CREATE TABLE pacific AS SELECT ST_GeomFromText(\
               'POLYGON ((170 -10, 190 -10, 190 10, 170 10, 170 -10))') AS geom; \
             CREATE TABLE atlantic AS SELECT ST_GeomFromText(\
               'POLYGON ((-40 -10, -20 -10, -20 10, -40 10, -40 -10))') AS geom;",
        )
        .unwrap();
        for (table, target, lon_0) in [
            ("pacific", "EPSG:8857", 0.0),
            ("pacific", "ESRI:54030", 0.0),
            ("pacific", "EPSG:3857", 0.0),
            ("atlantic", "+proj=robin +lon_0=150", 150.0),
        ] {
            let half_width = x_of(&db, lon_0 + 180.0, target).abs();
            let rows = projected(&db, table, target);
            assert_eq!(rows.len(), 1, "{target}");
            let pieces = polygon_coordinates(&rows[0]);
            assert_eq!(pieces.len(), 2, "{target}: {}", rows[0]);
            let mut sides = Vec::new();
            for piece in &pieces {
                assert!(
                    piece
                        .iter()
                        .all(|p| p[0].abs() <= half_width * (1.0 + 1e-9)),
                    "{target}: beyond ±{half_width}: {piece:?}"
                );
                // Each piece runs from its edge of the map inwards (to within
                // the curve of the edge between 1° N and the equator).
                let edge = piece
                    .iter()
                    .map(|p| p[0])
                    .fold(0.0, |a: f64, x| if x.abs() > a.abs() { x } else { a });
                assert!(
                    (edge.abs() - half_width).abs() < half_width * 1e-3,
                    "{target}: {edge}"
                );
                sides.push(edge.signum());
            }
            sides.sort_by(f64::total_cmp);
            assert_eq!(sides, [-1.0, 1.0], "{target}: one piece per edge");
        }
        let whole = projected(&db, "pacific", "+proj=robin +lon_0=150");
        assert_eq!(polygon_coordinates(&whole[0]).len(), 1);
    }

    /// NTF (Paris) in degrees: longitudes east of the Paris meridian.
    /// EPSG:4807 is NTF (Paris) in grads (`PARIS_GRADS`, #132).
    const PARIS_DEGREES: &str = "+proj=longlat +ellps=clrk80ign +pm=paris +type=crs";

    /// The Paris meridian, in degrees east of Greenwich: PROJ's 2°20′14.025″.
    const PARIS_PM: f64 = 2.0 + 20.0 / 60.0 + 14.025 / 3600.0;

    /// Every line of `table`, in `source_crs`, projected into `target` as a
    /// style query reads it, unless it is wholly outside the domain: its
    /// pieces, each a list of coordinates.
    fn projected_lines(
        db: &Database,
        table: &str,
        source_crs: &str,
        target: &str,
    ) -> Vec<Vec<Vec<[f64; 2]>>> {
        let g = "\"geom\"";
        let clipped = clip_expr(g, source_crs, target).unwrap();
        let sql = format!(
            "SELECT ST_AsGeoJSON({}) AS g FROM {table} WHERE NOT ST_IsEmpty({clipped})",
            transform_expr(g, source_crs, target)
        );
        let point = |p: &serde_json::Value| [p[0].as_f64().unwrap(), p[1].as_f64().unwrap()];
        let line = |l: &serde_json::Value| -> Vec<[f64; 2]> {
            l.as_array().unwrap().iter().map(point).collect()
        };
        db.query_json(&sql)
            .unwrap_or_else(|e| panic!("{source_crs} → {target}: {e}"))
            .iter()
            .map(|row| {
                let v: serde_json::Value = serde_json::from_str(row).unwrap();
                let g = &v["g"];
                match g["type"].as_str() {
                    Some("LineString") => vec![line(&g["coordinates"])],
                    Some("MultiLineString") => g["coordinates"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(line)
                        .collect(),
                    other => panic!("{other:?}: {g}"),
                }
            })
            .collect()
    }

    /// A geographic layer on the Paris meridian is cut where the map cuts
    /// the globe, as the same data in WGS 84 is (#121). On an Equal Earth
    /// world map, a line along the equator from 177° to 183° E of Greenwich
    /// (174.66° to 180.66° E of Paris, written past 180° like `pacific`)
    /// comes back in two pieces, one at each edge of the map. One from 170°
    /// to 178° E comes back whole on the east side, and one from 181° to 184°
    /// E (178.66° to 181.66° E of Paris), which crosses Paris' 180° but not
    /// the map's cut, whole on the west side, where clipping in Greenwich's
    /// longitudes cut it in two.
    #[test]
    fn layers_on_another_prime_meridian_are_cut_where_the_map_is() {
        let Some(db) = spatial_available() else {
            return;
        };
        let line =
            |west: f64, east: f64| format!("ST_GeomFromText('LINESTRING ({west} 0, {east} 0)')");
        // Each line in WGS 84 and on the Paris meridian.
        for (table, west, east) in [
            ("across", 177.0, 183.0),
            ("east", 170.0, 178.0),
            ("beyond", 181.0, 184.0),
        ] {
            db.execute_batch(&format!(
                "CREATE TABLE {table}_wgs84 AS SELECT {} AS geom; \
                 CREATE TABLE {table}_paris AS SELECT {} AS geom;",
                line(west, east),
                line(west - PARIS_PM, east - PARIS_PM),
            ))
            .unwrap();
        }
        let target = "EPSG:8857";
        let half_width = x_of(&db, 180.0, target).abs();
        // The same pieces as from WGS 84, to a millimetre.
        let alike = |paris: &[Vec<[f64; 2]>], wgs84: &[Vec<[f64; 2]>]| {
            assert_eq!(paris.len(), wgs84.len(), "{paris:?} vs {wgs84:?}");
            for (p, w) in paris.iter().zip(wgs84) {
                assert_eq!(p.len(), w.len(), "{p:?} vs {w:?}");
                for (a, b) in p.iter().zip(w) {
                    assert!(
                        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3,
                        "{p:?} vs {w:?}"
                    );
                }
            }
        };

        let across = projected_lines(&db, "across_paris", PARIS_DEGREES, target);
        assert_eq!(across.len(), 1);
        let pieces = &across[0];
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        let mut sides = Vec::new();
        for piece in pieces {
            assert!(
                piece
                    .iter()
                    .all(|p| p[0].abs() <= half_width * (1.0 + 1e-9)),
                "beyond ±{half_width}: {piece:?}"
            );
            // Each piece runs from its edge of the map inwards.
            let edge = piece
                .iter()
                .map(|p| p[0])
                .fold(0.0, |a: f64, x| if x.abs() > a.abs() { x } else { a });
            assert!(
                (edge.abs() - half_width).abs() < half_width * 1e-6,
                "{edge}"
            );
            sides.push(edge.signum());
        }
        sides.sort_by(f64::total_cmp);
        assert_eq!(sides, [-1.0, 1.0], "one piece per edge");
        alike(
            pieces,
            &projected_lines(&db, "across_wgs84", "EPSG:4326", target)[0],
        );

        for (table, side) in [("east", 1.0), ("beyond", -1.0)] {
            let whole = projected_lines(&db, &format!("{table}_paris"), PARIS_DEGREES, target);
            assert_eq!(whole.len(), 1, "{table}");
            assert_eq!(whole[0].len(), 1, "{table}, whole: {whole:?}");
            assert!(
                whole[0][0].iter().all(|p| p[0].signum() == side),
                "{table}: {whole:?}"
            );
            let wgs84 = projected_lines(&db, &format!("{table}_wgs84"), "EPSG:4326", target);
            alike(&whole[0], &wgs84[0]);
        }
        // In Greenwich's longitudes, as before #121, the line beyond Paris'
        // 180° was cut there.
        let greenwich = ProjectionDomain::for_crs(target, 0.0, 1.0, 0.0)
            .unwrap()
            .clip_sql("\"geom\"", true);
        let sql = format!("SELECT ST_NumGeometries({greenwich}) AS n FROM beyond_paris");
        let v: serde_json::Value = serde_json::from_str(&one(&db, &sql)).unwrap();
        assert_eq!(v["n"], 2, "{v}");
    }

    /// NTF (Paris) in degrees with a datum shift to WGS 84 (#177).
    const PARIS_TOWGS84: &str =
        "+proj=longlat +ellps=clrk80ign +pm=paris +towgs84=-168,-60,320 +no_defs +type=crs";

    /// How far PROJ shifts a layer's datum on its way to the map decides
    /// its slit (#177): nothing between WGS 84 and a WGS 84 map, a PROJ
    /// string's unnamed datum, or NTF (Paris) without `+towgs84`, which PROJ
    /// only relabels; about twice the shift, a few hundred metres, for NTF
    /// with `+towgs84` and for NAD27; nothing for a geographic map, which
    /// has no domain.
    #[test]
    fn datum_slits_follow_projs_datum_shift() {
        for (source, target) in [
            ("EPSG:4326", "EPSG:8857"),
            ("EPSG:4326", "+proj=robin +lon_0=150"),
            ("OGC:CRS84", "EPSG:3857"),
            (PARIS_DEGREES, "EPSG:8857"),
            (PARIS_GRADS, "EPSG:8857"),
            (PARIS_TOWGS84, "EPSG:4326"),
            ("EPSG:2056", "EPSG:8857"),
        ] {
            assert_eq!(datum_slit(source, target), 0.0, "{source} → {target}");
        }
        for target in ["EPSG:8857", "+proj=robin +lon_0=150", "EPSG:3857"] {
            let ntf = datum_slit(PARIS_TOWGS84, target);
            // The shift is about 370 m, 0.0033° on the equator.
            assert!(ntf > MIN_DATUM_SLIT && ntf < 0.02, "{target}: {ntf}");
            let nad27 = datum_slit("EPSG:4267", target);
            assert!((MIN_DATUM_SLIT..0.02).contains(&nad27), "{target}: {nad27}");
        }
        // A wider slit is a different domain.
        let ntf = clip_expr("\"geom\"", PARIS_TOWGS84, "EPSG:8857").unwrap();
        let paris = clip_expr("\"geom\"", PARIS_DEGREES, "EPSG:8857").unwrap();
        assert_ne!(ntf, paris);
        assert!(
            ntf.contains("ST_Difference(ST_MakeValid(\"geom\"), "),
            "{ntf}"
        );
        assert!(paris.contains("ST_Difference(\"geom\", "), "{paris}");
    }

    /// A layer on another datum is cut where the map cuts the globe even
    /// though PROJ moves it after the cut (#177). With NTF's `+towgs84`, a
    /// line along 60° N or S across the map's seam (Greenwich's 180° on
    /// Equal Earth, 30° W on Robinson centred on 150° E) moves 60 to 140 m
    /// east or west at the seam. Cut a slit of 1e-7° (a centimetre) from
    /// the seam, one end of a piece crossed it and was put on the far edge
    /// of the map: a streak across the map. Now each piece stays on its
    /// side, one at each edge, as from WGS 84.
    #[test]
    fn layers_on_another_datum_are_cut_where_the_map_is() {
        let Some(db) = spatial_available() else {
            return;
        };
        for (target, seam) in [("EPSG:8857", 180.0), ("+proj=robin +lon_0=150", -30.0)] {
            let half_width = x_of(&db, seam, target).abs();
            for lat in [60.0, 0.0, -60.0] {
                let (west, east) = (seam - 10.0 - PARIS_PM, seam + 10.0 - PARIS_PM);
                db.execute_batch(&format!(
                    "CREATE OR REPLACE TABLE seam AS SELECT \
                     ST_GeomFromText('LINESTRING ({west} {lat}, {east} {lat})') AS geom"
                ))
                .unwrap();
                let lines = projected_lines(&db, "seam", PARIS_TOWGS84, target);
                assert_eq!(lines.len(), 1, "{target}, {lat}");
                let pieces = &lines[0];
                assert_eq!(pieces.len(), 2, "{target}, {lat}: {pieces:?}");
                let mut sides = Vec::new();
                for piece in pieces {
                    let side = piece[0][0].signum();
                    assert!(
                        piece
                            .iter()
                            .all(|p| p[0].signum() == side
                                && p[0].abs() <= half_width * (1.0 + 1e-9)),
                        "{target}, {lat}: a piece across the map: {piece:?}"
                    );
                    sides.push(side);
                }
                sides.sort_by(f64::total_cmp);
                assert_eq!(sides, [-1.0, 1.0], "{target}, {lat}: one piece per edge");
            }
        }
    }

    /// The query window and `view_bbox` of a layer on the Paris meridian
    /// are in its own longitudes (#121): GDAL and DuckDB map the view into
    /// the layer's CRS with the meridian applied. The world they clamp to
    /// and the longitudes a pole in view reaches are the layer's, widened by
    /// the meridian's offset on both sides (#136). A place 1° E of Greenwich (1.34° W of Paris) is in an
    /// Equal Earth view of 0..10° E and 0..10° N, one 1° W is not; in a
    /// polar stereographic view, the places of
    /// `geographic_layers_read_alike_whatever_their_crs_string` read alike.
    #[test]
    fn layers_on_another_prime_meridian_are_read_in_their_own_longitudes() {
        let Some(db) = spatial_available() else {
            return;
        };
        let place = |name: &str, lon: f64, lat: f64| {
            format!("('{name}', ST_Point({}, {lat}))", lon - PARIS_PM)
        };
        db.execute_batch(&format!(
            "CREATE TABLE paris_places AS SELECT * FROM (VALUES {}, {}) t(name, geom); \
             CREATE TABLE paris_polar AS SELECT * FROM (VALUES {}, {}, {}, {}) t(name, geom);",
            place("A", 1.0, 5.0),
            place("B", -1.0, 5.0),
            place("P", 100.0, 89.9),
            place("Q", 0.0, 70.0),
            place("R", 135.0, 75.0),
            place("S", 10.0, 10.0),
        ))
        .unwrap();
        let read = |table: &str, target: &str, view: Bbox| {
            let source = TableSource {
                table,
                geometry_column: "geom",
                crs: PARIS_DEGREES,
                generalized: None,
                extra_where: None,
                feature_id_column: None,
                tile_geometry: false,
            };
            let params = |window| RenderParams {
                target_crs: target,
                scale_denominator: 1e8,
                view_bbox: view,
                window,
            };
            let (names, bbox) = view_bbox_in(&db, &source, &params(None));
            let window = crate::layer_window(view, PARIS_DEGREES, target)
                .unwrap_or_else(|| panic!("{target}: no window"));
            let (through, _) = view_bbox_in(&db, &source, &params(Some(window)));
            assert_eq!(through, names, "{target}: through the window");
            (names, bbox, window)
        };

        let y: serde_json::Value = serde_json::from_str(&one(
            &db,
            "SELECT ST_Y(ST_Transform(ST_Point(0, 10), 'EPSG:4326', 'EPSG:8857', true)) AS y",
        ))
        .unwrap();
        let view = Bbox::new(
            0.0,
            0.0,
            x_of(&db, 10.0, "EPSG:8857"),
            y["y"].as_f64().unwrap(),
        );
        let (names, bbox, window) = read("paris_places", "EPSG:8857", view);
        assert_eq!(names, ["A"]);
        for rect in [bbox, window] {
            // 0..10° E of Greenwich, padded by less than a degree.
            assert!(
                rect.min_x < -PARIS_PM && rect.min_x > -PARIS_PM - 1.0,
                "{rect:?}"
            );
            assert!(
                rect.max_x > 10.0 - PARIS_PM && rect.max_x < 11.0 - PARIS_PM,
                "{rect:?}"
            );
        }

        let polar = Bbox::new(-2.9e6, -3.1e6, 3.3e6, 2.7e6);
        let (names, bbox, window) = read("paris_polar", "EPSG:3413", polar);
        assert_eq!(names, ["P", "Q", "R"]);
        let reach = world_lon_reach(geographic_info(PARIS_DEGREES).prime_meridian);
        assert!((reach - 180.0 - PARIS_PM).abs() < 1e-6, "{reach}");
        for rect in [bbox, window] {
            assert_eq!((rect.min_x, rect.max_x, rect.max_y), (-reach, reach, 90.0));
        }
    }

    /// NTF (Paris) in grads, longitude first, as EPSG:4807 is but on a
    /// datum of its own, so that PROJ maps it to WGS 84 without a datum
    /// shift, as it does `PARIS_DEGREES`: the same places come back to a
    /// millimetre.
    const PARIS_GRADS: &str = r#"GEOGCRS["NTF (Paris) in grads, unshifted",DATUM["Unshifted",ELLIPSOID["Clarke 1880 (IGN)",6378249.2,293.466021293627,LENGTHUNIT["metre",1]]],PRIMEM["Paris",2.5969213,ANGLEUNIT["grad",0.0157079632679489]],CS[ellipsoidal,2],AXIS["longitude",east,ORDER[1],ANGLEUNIT["grad",0.0157079632679489]],AXIS["latitude",north,ORDER[2],ANGLEUNIT["grad",0.0157079632679489]]]"#;

    /// The Paris meridian in grads east of Greenwich, as EPSG gives it.
    const PARIS_PM_GRADS: f64 = 2.5969213;

    /// Degrees east of Greenwich as grads east of Paris.
    fn grads_east_of_paris(lon: f64) -> f64 {
        lon / 0.9 - PARIS_PM_GRADS
    }

    /// A layer in grads (EPSG:4807, NTF (Paris)) is geographic, on the
    /// Paris meridian, 0.9° to its unit (#132).
    #[test]
    fn geographic_crss_in_grads_know_their_unit() {
        for crs in ["EPSG:4807", PARIS_GRADS] {
            let info = geographic_info(crs);
            assert!(info.geographic, "{crs}");
            assert!((info.degrees_per_unit - 0.9).abs() < 1e-12, "{info:?}");
            assert!((info.prime_meridian - PARIS_PM).abs() < 1e-6, "{info:?}");
            let (reach, pole) = info.world();
            assert!((reach - (180.0 + PARIS_PM) / 0.9).abs() < 1e-6, "{reach}");
            assert!((pole - 100.0).abs() < 1e-9, "{pole}");
        }
        for crs in ["EPSG:4326", PARIS_DEGREES] {
            assert_eq!(geographic_info(crs).degrees_per_unit, 1.0, "{crs}");
            assert_eq!(geographic_info(crs).world().1, 90.0, "{crs}");
        }
    }

    /// A geographic layer in grads on the Paris meridian is cut and split
    /// where the map cuts the globe, as the same data in WGS 84 is (#132):
    /// the lines of `layers_on_another_prime_meridian_are_cut_where_the_map_is`
    /// in grads come back as the WGS 84 ones do, to a millimetre. Through
    /// EPSG:4807 itself, whose datum PROJ shifts by some hundred metres on
    /// the way to WGS 84, the lines clear of the cut come back whole on the
    /// same sides, to within a kilometre, and the line across the cut in
    /// two pieces, one at each edge, to within two: its slit is twice the
    /// shift wide (#177, #195). Before #132 grads were not geographic: the
    /// line across the map's cut was not clipped and streaked across the
    /// map.
    #[test]
    fn layers_in_grads_are_cut_where_the_map_is() {
        let Some(db) = spatial_available() else {
            return;
        };
        let line = |west: f64, east: f64| {
            format!(
                "ST_GeomFromText('LINESTRING ({} 0, {} 0)')",
                grads_east_of_paris(west),
                grads_east_of_paris(east)
            )
        };
        let wgs84 =
            |west: f64, east: f64| format!("ST_GeomFromText('LINESTRING ({west} 0, {east} 0)')");
        for (table, west, east) in [
            ("across", 177.0, 183.0),
            ("east", 170.0, 178.0),
            ("beyond", 181.0, 184.0),
        ] {
            db.execute_batch(&format!(
                "CREATE TABLE {table}_wgs84 AS SELECT {} AS geom; \
                 CREATE TABLE {table}_grads AS SELECT {} AS geom;",
                wgs84(west, east),
                line(west, east),
            ))
            .unwrap();
        }
        let target = "EPSG:8857";
        let half_width = x_of(&db, 180.0, target).abs();
        let alike = |grads: &[Vec<[f64; 2]>], wgs84: &[Vec<[f64; 2]>], tolerance: f64| {
            assert_eq!(grads.len(), wgs84.len(), "{grads:?} vs {wgs84:?}");
            for (g, w) in grads.iter().zip(wgs84) {
                assert_eq!(g.len(), w.len(), "{g:?} vs {w:?}");
                for (a, b) in g.iter().zip(w) {
                    assert!(
                        (a[0] - b[0]).abs() < tolerance && (a[1] - b[1]).abs() < tolerance,
                        "{g:?} vs {w:?}"
                    );
                }
            }
        };
        for (crs, tolerance) in [(PARIS_GRADS, 1e-3), ("EPSG:4807", 2e3)] {
            let across = projected_lines(&db, "across_grads", crs, target);
            assert_eq!(across.len(), 1, "{crs}");
            let pieces = &across[0];
            assert_eq!(pieces.len(), 2, "{crs}: {pieces:?}");
            for piece in pieces {
                assert!(
                    piece
                        .iter()
                        .all(|p| p[0].abs() <= half_width * (1.0 + 1e-9)),
                    "{crs}: beyond ±{half_width}: {piece:?}"
                );
            }
            alike(
                pieces,
                &projected_lines(&db, "across_wgs84", "EPSG:4326", target)[0],
                tolerance,
            );
        }
        for (crs, tolerance) in [(PARIS_GRADS, 1e-3), ("EPSG:4807", 1e3)] {
            for (table, side) in [("east", 1.0), ("beyond", -1.0)] {
                let whole = projected_lines(&db, &format!("{table}_grads"), crs, target);
                assert_eq!(whole.len(), 1, "{crs}: {table}");
                assert_eq!(whole[0].len(), 1, "{crs}: {table}, whole: {whole:?}");
                assert!(
                    whole[0][0].iter().all(|p| p[0].signum() == side),
                    "{crs}: {table}: {whole:?}"
                );
                let wgs84 = projected_lines(&db, &format!("{table}_wgs84"), "EPSG:4326", target);
                alike(&whole[0], &wgs84[0], tolerance);
            }
        }
    }

    /// A polygon in EPSG:4807 (NTF (Paris), in grads) across the map's cut
    /// is cut and split as the same polygon in WGS 84 is (#195): on Equal
    /// Earth, two pieces, one at each edge of the map, each as narrow as
    /// the WGS 84 one and within two kilometres of it (the slit along the
    /// cut is twice the datum shift wide, #177). PROJ shifts NTF to WGS
    /// 84 by some hundred metres, so the map's cut, Greenwich's 180°, lies
    /// about 0.0006 grads west of 200 grads less Paris's meridian. Cut a
    /// 1e-7° slit from there, as before #177, the polygon's western piece
    /// reached past the real cut and streaked across the map, as Fiji did
    /// in Natural Earth's countries written into EPSG:4807 by `ogr2ogr`.
    #[test]
    fn polygons_in_grads_on_a_shifted_datum_are_cut_where_the_map_is() {
        let Some(db) = spatial_available() else {
            return;
        };
        // 179.5° E to 179.5° W of Greenwich (written past 180°) and 16° to
        // 17° S, Fiji's latitudes.
        let corners = [
            (179.5, -17.0),
            (180.5, -17.0),
            (180.5, -16.0),
            (179.5, -16.0),
            (179.5, -17.0),
        ];
        let wkt = |points: &[(f64, f64)]| {
            let points: Vec<String> = points.iter().map(|(x, y)| format!("{x} {y}")).collect();
            format!("ST_GeomFromText('POLYGON (({}))')", points.join(", "))
        };
        // Each corner as PROJ writes it in EPSG:4807, kept east of the
        // others past 200 grads, as data not split at the cut is.
        let grads: Vec<(f64, f64)> = corners
            .iter()
            .map(|(lon, lat)| {
                let v: serde_json::Value = serde_json::from_str(&one(
                    &db,
                    &format!(
                        "SELECT ST_X(p) AS x, ST_Y(p) AS y FROM (SELECT ST_Transform(\
                         ST_Point({lon}, {lat}), 'EPSG:4326', 'EPSG:4807', true) AS p)"
                    ),
                ))
                .unwrap();
                let x = v["x"].as_f64().unwrap();
                (
                    if x < 0.0 { x + 400.0 } else { x },
                    v["y"].as_f64().unwrap(),
                )
            })
            .collect();
        let cut = (180.0 - PARIS_PM) / 0.9;
        assert!(
            grads[0].0 < cut && grads[1].0 > cut,
            "the polygon straddles the cut: {grads:?}"
        );
        db.execute_batch(&format!(
            "CREATE TABLE fiji_wgs84 AS SELECT {} AS geom; \
             CREATE TABLE fiji_grads AS SELECT {} AS geom;",
            wkt(&corners),
            wkt(&grads),
        ))
        .unwrap();
        let target = "EPSG:8857";
        let half_width = x_of(&db, 180.0, target).abs();
        // Each piece's west and east x, west piece first.
        let pieces = |table: &str, crs: &str| {
            let rows = projected_from(&db, table, crs, target);
            assert_eq!(rows.len(), 1, "{crs}: {rows:?}");
            let mut spans: Vec<(f64, f64)> = polygon_coordinates(&rows[0])
                .iter()
                .map(|piece| {
                    piece
                        .iter()
                        .fold((f64::INFINITY, f64::NEG_INFINITY), |s, p| {
                            (s.0.min(p[0]), s.1.max(p[0]))
                        })
                })
                .collect();
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            spans
        };
        let wgs84 = pieces("fiji_wgs84", "EPSG:4326");
        let grads = pieces("fiji_grads", "EPSG:4807");
        assert_eq!(wgs84.len(), 2, "{wgs84:?}");
        assert_eq!(grads.len(), 2, "two pieces, no more: {grads:?}");
        for (g, w) in grads.iter().zip(&wgs84) {
            assert!(
                g.0 >= -half_width * (1.0 + 1e-9) && g.1 <= half_width * (1.0 + 1e-9),
                "beyond ±{half_width}: {grads:?}"
            );
            assert!(
                g.1 - g.0 < half_width / 100.0,
                "a streak across the map: {grads:?}"
            );
            assert!(
                (g.0 - w.0).abs() < 2e3 && (g.1 - w.1).abs() < 2e3,
                "{grads:?} vs {wgs84:?}"
            );
        }
        assert!(grads[0].0 < 0.0 && grads[1].1 > 0.0, "{grads:?}");
    }

    /// The query window and `view_bbox` of a layer in grads on the Paris
    /// meridian are in its own grads, clamped to its world and reaching its
    /// poles in its unit (#132), as `layers_on_another_prime_meridian_are_read_in_their_own_longitudes`
    /// has them in degrees: in an Equal Earth view of 0..10° E and 0..10°
    /// N, a place 1° E of Greenwich is read and one 1° W is not; in a polar
    /// stereographic view, a place nearer the pole than any sample of the
    /// view is read, which only the pole's reaching every longitude does.
    #[test]
    fn layers_in_grads_are_read_in_their_own_units() {
        let Some(db) = spatial_available() else {
            return;
        };
        let place = |name: &str, lon: f64, lat: f64| {
            format!(
                "('{name}', ST_Point({}, {}))",
                grads_east_of_paris(lon),
                lat / 0.9
            )
        };
        db.execute_batch(&format!(
            "CREATE TABLE grads_places AS SELECT * FROM (VALUES {}, {}) t(name, geom); \
             CREATE TABLE grads_polar AS SELECT * FROM (VALUES {}, {}, {}, {}) t(name, geom);",
            place("A", 1.0, 5.0),
            place("B", -1.0, 5.0),
            place("P", 100.0, 89.9),
            place("Q", 0.0, 70.0),
            place("R", 135.0, 75.0),
            place("S", 10.0, 10.0),
        ))
        .unwrap();
        for crs in [PARIS_GRADS, "EPSG:4807"] {
            let read = |table: &str, target: &str, view: Bbox| {
                let source = TableSource {
                    table,
                    geometry_column: "geom",
                    crs,
                    generalized: None,
                    extra_where: None,
                    feature_id_column: None,
                    tile_geometry: false,
                };
                let params = |window| RenderParams {
                    target_crs: target,
                    scale_denominator: 1e8,
                    view_bbox: view,
                    window,
                };
                let (names, bbox) = view_bbox_in(&db, &source, &params(None));
                let window = crate::layer_window(view, crs, target)
                    .unwrap_or_else(|| panic!("{target}: no window"));
                let (through, _) = view_bbox_in(&db, &source, &params(Some(window)));
                assert_eq!(through, names, "{crs} → {target}: through the window");
                (names, bbox, window)
            };

            let y: serde_json::Value = serde_json::from_str(&one(
                &db,
                "SELECT ST_Y(ST_Transform(ST_Point(0, 10), 'EPSG:4326', 'EPSG:8857', true)) AS y",
            ))
            .unwrap();
            let view = Bbox::new(
                0.0,
                0.0,
                x_of(&db, 10.0, "EPSG:8857"),
                y["y"].as_f64().unwrap(),
            );
            let (names, bbox, window) = read("grads_places", "EPSG:8857", view);
            assert_eq!(names, ["A"], "{crs}");
            for rect in [bbox, window] {
                // 0..10° E of Greenwich and 0..10° N, in grads, padded by
                // less than a degree.
                let (west, east) = (grads_east_of_paris(0.0), grads_east_of_paris(10.0));
                assert!(
                    rect.min_x < west && rect.min_x > west - 1.0 / 0.9,
                    "{crs}: {rect:?}"
                );
                assert!(
                    rect.max_x > east && rect.max_x < east + 1.0 / 0.9,
                    "{crs}: {rect:?}"
                );
                assert!(
                    rect.max_y > 10.0 / 0.9 && rect.max_y < 11.0 / 0.9,
                    "{crs}: {rect:?}"
                );
            }

            let polar = Bbox::new(-2.9e6, -3.1e6, 3.3e6, 2.7e6);
            let (names, bbox, window) = read("grads_polar", "EPSG:3413", polar);
            assert_eq!(names, ["P", "Q", "R"], "{crs}");
            let (reach, pole) = geographic_info(crs).world();
            for rect in [bbox, window] {
                assert_eq!(
                    (rect.min_x, rect.max_x, rect.max_y),
                    (-reach, reach, pole),
                    "{crs}"
                );
            }
        }
    }

    /// A layer on the Paris meridian whose data PROJ wrote from WGS 84 keeps
    /// Greenwich's −180..180, which is −182.34..177.66 east of Paris: a
    /// place 179° W of Greenwich lies at −181.34°, past the layer's own
    /// −180° (#136). The query window and `view_bbox` read it, and the place
    /// 179° E of Greenwich, wherever the same places in WGS 84 are read: in
    /// Equal Earth and Web Mercator views across the map that stop short of
    /// the projection's edge, and in a polar stereographic view, where the
    /// pole in view takes every longitude.
    #[test]
    fn layers_on_another_prime_meridian_are_read_past_their_own_180() {
        let Some(db) = spatial_available() else {
            return;
        };
        let places = |pm: f64, lat: f64| {
            format!(
                "('E', ST_Point({}, {lat})), ('W', ST_Point({}, {lat}))",
                179.0 - pm,
                -179.0 - pm
            )
        };
        db.execute_batch(&format!(
            "CREATE TABLE seam_wgs84 AS SELECT * FROM (VALUES {}) t(name, geom); \
             CREATE TABLE seam_paris AS SELECT * FROM (VALUES {}) t(name, geom); \
             CREATE TABLE seam_polar_wgs84 AS SELECT * FROM (VALUES {}) t(name, geom); \
             CREATE TABLE seam_polar_paris AS SELECT * FROM (VALUES {}) t(name, geom);",
            places(0.0, 5.0),
            places(PARIS_PM, 5.0),
            places(0.0, 80.0),
            places(PARIS_PM, 80.0),
        ))
        .unwrap();
        let read = |table: &str, crs: &str, target: &str, view: Bbox| {
            let source = TableSource {
                table,
                geometry_column: "geom",
                crs,
                generalized: None,
                extra_where: None,
                feature_id_column: None,
                tile_geometry: false,
            };
            let params = |window| RenderParams {
                target_crs: target,
                scale_denominator: 1e8,
                view_bbox: view,
                window,
            };
            let (names, _) = view_bbox_in(&db, &source, &params(None));
            let window = crate::layer_window(view, crs, target)
                .unwrap_or_else(|| panic!("{table} in {target}: no window"));
            let (through, _) = view_bbox_in(&db, &source, &params(Some(window)));
            assert_eq!(through, names, "{table} in {target}: through the window");
            names
        };
        let y_of = |lat: f64, target: &str| {
            let sql = format!(
                "SELECT ST_Y(ST_Transform(ST_Point(0, {lat}), 'EPSG:4326', {}, true)) AS y",
                quote_literal(target)
            );
            let v: serde_json::Value = serde_json::from_str(&one(&db, &sql)).unwrap();
            v["y"].as_f64().unwrap()
        };
        for target in ["EPSG:8857", "EPSG:3857"] {
            // 177.5° W to 177.5° E, 10° S to 10° N: both places are in the
            // padded window, and no sample reaches the edge of the map.
            let x = x_of(&db, 177.5, target);
            let y = y_of(10.0, target);
            let view = Bbox::new(-x, -y, x, y);
            assert_eq!(read("seam_wgs84", "EPSG:4326", target, view), ["E", "W"]);
            assert_eq!(
                read("seam_paris", PARIS_DEGREES, target, view),
                ["E", "W"],
                "{target}"
            );
        }
        let polar = Bbox::new(-2.9e6, -3.1e6, 3.3e6, 2.7e6);
        assert_eq!(
            read("seam_polar_wgs84", "EPSG:4326", "EPSG:3413", polar),
            ["E", "W"]
        );
        assert_eq!(
            read("seam_polar_paris", PARIS_DEGREES, "EPSG:3413", polar),
            ["E", "W"]
        );
    }

    /// The projected polygons of `table`, in `source_crs`, as a style query
    /// reads them, with whether each was clipped: its rings' coordinates,
    /// one list per polygon.
    fn projected_polygons(
        db: &Database,
        table: &str,
        source_crs: &str,
        target: &str,
    ) -> Vec<(bool, Vec<Vec<[f64; 2]>>)> {
        let g = "\"geom\"";
        let clipped = clip_expr(g, source_crs, target).unwrap();
        let sql = format!(
            "SELECT ST_AsGeoJSON({}) AS g, NOT ST_Equals({clipped}, {g}) OR \
             ST_NPoints({clipped}) <> ST_NPoints({g}) AS clipped \
             FROM {table} WHERE NOT ST_IsEmpty({clipped})",
            transform_expr(g, source_crs, target)
        );
        db.query_json(&sql)
            .unwrap_or_else(|e| panic!("{source_crs} → {target}: {e}"))
            .iter()
            .map(|row| {
                let v: serde_json::Value = serde_json::from_str(row).unwrap();
                (
                    v["clipped"].as_bool().unwrap(),
                    polygon_coordinates(&v["g"].to_string()),
                )
            })
            .collect()
    }

    /// Natural Earth's Antarctica and Chukotka, converted to the Paris
    /// meridian, have vertices on Greenwich's −180°, at −182.34° east of
    /// Paris, which PROJ puts on the west edge of a map centred on
    /// Greenwich (#136). A polygon whose western vertices lie there needs no
    /// clip, as the same polygon in WGS 84 with its vertices on −180° does
    /// not, and comes back as that one does; one whose eastern vertices lie
    /// there (Greenwich 170° E..180°, written west of −180°) is clipped a
    /// slit short of them, so that none reaches the west edge and streaks,
    /// and comes back on the east side as the WGS 84 one does. Alike on
    /// Equal Earth and on Robinson centred on 150° E, where neither is cut.
    #[test]
    fn layers_on_another_prime_meridian_are_safe_on_greenwichs_antimeridian() {
        let Some(db) = spatial_available() else {
            return;
        };
        let polygon = |west: f64, east: f64| {
            format!(
                "ST_GeomFromText('POLYGON (({west} -10, {east} -10, {east} 10, {west} 10, {west} -10))')"
            )
        };
        for (table, west, east) in [("from_seam", -180.0, -170.0), ("to_seam", -190.0, -180.0)] {
            db.execute_batch(&format!(
                "CREATE TABLE {table}_wgs84 AS SELECT {} AS geom; \
                 CREATE TABLE {table}_paris AS SELECT {} AS geom;",
                polygon(west, east),
                polygon(west - PARIS_PM, east - PARIS_PM),
            ))
            .unwrap();
        }
        for target in ["EPSG:8857", "+proj=robin +lon_0=150"] {
            // About 18° of longitude.
            let tenth = x_of(&db, 180.0, "EPSG:8857").abs() / 5.0;
            for (table, unclipped) in [("from_seam", true), ("to_seam", false)] {
                let unclipped = unclipped || target != "EPSG:8857";
                let wgs84 = projected_polygons(&db, &format!("{table}_wgs84"), "EPSG:4326", target);
                let paris =
                    projected_polygons(&db, &format!("{table}_paris"), PARIS_DEGREES, target);
                assert_eq!(paris.len(), 1, "{table} in {target}");
                assert_eq!(wgs84.len(), 1, "{table} in {target}");
                let ((paris_clipped, p), (wgs84_clipped, w)) = (&paris[0], &wgs84[0]);
                assert_eq!(*wgs84_clipped, !unclipped, "{table} in {target}: WGS 84");
                assert_eq!(*paris_clipped, !unclipped, "{table} in {target}: Paris");
                assert_eq!(p.len(), 1, "{table} in {target}: one piece: {p:?}");
                assert_eq!(p.len(), w.len(), "{table} in {target}: {p:?} vs {w:?}");
                for (a, b) in p.iter().zip(w) {
                    assert_eq!(a.len(), b.len(), "{table} in {target}: {a:?} vs {b:?}");
                    // No streak: a piece spans a few degrees, not the map.
                    let (lo, hi) = a.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |r, q| {
                        (r.0.min(q[0]), r.1.max(q[0]))
                    });
                    assert!(hi - lo < tenth, "{table} in {target}: {a:?}");
                    for (q, r) in a.iter().zip(b) {
                        assert!(
                            (q[0] - r[0]).abs() < 1e-3 && (q[1] - r[1]).abs() < 1e-3,
                            "{table} in {target}: {a:?} vs {b:?}"
                        );
                    }
                }
            }
        }
    }

    /// Natural Earth's countries project to finite coordinates in the
    /// corpus of #12 and every other kind of domain, and a feature outside
    /// the domain is left out rather than drawn from nothing. Skipped
    /// without the fixtures (`make fixtures`; CI fetches them).
    #[test]
    fn natural_earth_projects_to_finite_coordinates() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        if !path.exists() {
            eprintln!("skipped natural_earth_projects_to_finite_coordinates: run `make fixtures`");
            return;
        }
        let Some(db) = spatial_available() else {
            return;
        };
        db.import_vector(&path, "countries").unwrap();
        let all = db.row_count("countries").unwrap() as usize;
        for (target, shown) in [
            // The corpus: Mercator, Equal Earth, LAEA Europe, polar
            // stereographic, Robinson (and on 150° E).
            ("EPSG:3857", all),
            ("EPSG:8857", all),
            ("EPSG:3035", all),
            ("EPSG:3413", all - 1), // not Antarctica, south of 52° S
            ("ESRI:54030", all),
            ("+proj=robin +lon_0=150", all),
            // Other sheets, caps and cuts.
            ("EPSG:3395", all),
            ("EPSG:3832", all),
            ("EPSG:5070", all),
            ("EPSG:3347", all - 1), // not Antarctica, south of 60° S
            ("EPSG:27572", all - 1),
            ("ESRI:54009", all),
            ("ESRI:54052", all),
            ("+proj=igh_o +lon_0=-160", all),
            // Not Greenland or Iceland, north of 60° N.
            ("+proj=lcc +lat_1=-30 +lat_2=-60 +lon_0=120", all - 2),
            // Not the nine countries north of 52° N, Iceland to Lithuania.
            ("EPSG:3031", all - 9),
            ("+proj=aeqd +lat_0=-30 +lon_0=170", all),
            ("+proj=ortho +lat_0=40 +lon_0=-100", 0),
            ("+proj=gnom +lat_0=90", 0),
            ("+proj=geos +h=35785831 +lon_0=-75", 0),
            ("EPSG:32633", 0),
            ("EPSG:2056", 0),
        ] {
            let rows = projected(&db, "countries", target);
            for row in &rows {
                for piece in polygon_coordinates(row) {
                    assert!(
                        piece
                            .iter()
                            .flatten()
                            .all(|v| v.is_finite() && v.abs() < 1e8),
                        "{target}: {row}"
                    );
                }
            }
            if shown == 0 {
                // Less than the world: some countries are outside.
                assert!(
                    rows.len() > 10 && rows.len() < all,
                    "{target}: {}",
                    rows.len()
                );
            } else {
                assert_eq!(rows.len(), shown, "{target}");
            }
        }
    }

    #[test]
    fn world_extent_is_the_globe_as_the_map_shows_it() {
        let Some(db) = spatial_available() else {
            return;
        };
        let near = |a: f64, b: f64, tol: f64| (a - b).abs() <= tol;
        let wgs84 = db.world_extent("EPSG:4326").unwrap().unwrap();
        assert!(
            near(wgs84.min_x, -180.0, 1e-6) && near(wgs84.max_y, 90.0, 1e-6),
            "{wgs84:?}"
        );
        // Equal Earth spans about ±17 243 km by ±8 392 km.
        let ee = db.world_extent("EPSG:8857").unwrap().unwrap();
        assert!(near(ee.max_x, 17_243_959.0, 50_000.0), "{ee:?}");
        assert!(near(ee.max_y, 8_392_927.0, 50_000.0), "{ee:?}");
        // Web Mercator stops at ±85.05°, not at infinity.
        let merc = db.world_extent("EPSG:3857").unwrap().unwrap();
        assert!(near(merc.max_y, 20_037_508.0, 50_000.0), "{merc:?}");
        // An azimuthal equal-area projection: the globe but the antipode's
        // cap, finite.
        let laea = db
            .world_extent("+proj=laea +lat_0=45 +lon_0=10 +datum=WGS84 +units=m")
            .unwrap()
            .unwrap();
        assert!(
            laea.width() > 20_000_000.0 && laea.width() < 26_000_000.0,
            "{laea:?}"
        );
    }

    #[test]
    fn check_crs_uses_duckdbs_proj() {
        let Some(db) = spatial_available() else {
            return;
        };
        for ok in ["EPSG:8857", "ESRI:54030", "+proj=robin +lon_0=150"] {
            db.check_crs(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        // GDAL accepts these spellings; DuckDB's PROJ does not.
        for gdal_only in ["EPSGA:4326", "CRS:84", "osgb:BNG"] {
            crate::validate_crs(gdal_only).unwrap_or_else(|e| panic!("{gdal_only}: {e}"));
            let err = db.check_crs(gdal_only).unwrap_err();
            assert!(err.to_string().contains("DuckDB"), "{gdal_only}: {err}");
        }
        assert!(matches!(
            db.check_crs("EPSG:999999"),
            Err(DataError::InvalidCrs { .. })
        ));
    }

    /// A clone is another connection to the same database: on another
    /// thread it reads the same tables, in-memory ones included, with the
    /// helper macros, and it carries the database's id.
    #[test]
    fn clones_read_the_same_database_on_another_thread() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let clone = db.try_clone().unwrap();
        assert_eq!(clone.id(), db.id());
        let other = Database::open_in_memory().unwrap();
        assert_ne!(other.id(), db.id());
        let rows = std::thread::spawn(move || {
            let rule = fill_rule(sql("color_ramp('viridis', pop / 20)"), 1.0.into(), None);
            clone
                .query_styled(&compile(&rule, &SQUARES, &params("EPSG:3857")))
                .unwrap()
        })
        .join()
        .unwrap();
        let mut colours: Vec<_> = rows.into_iter().map(|r| r.values).collect();
        colours.sort_by_key(|v| format!("{v:?}"));
        assert_eq!(
            colours,
            [
                vec![Some(SlotValue::Text("#21908c".into()))],
                vec![Some(SlotValue::Text("#fde725".into()))]
            ]
        );
        // What the first connection commits, a clone sees.
        db.execute_batch("DELETE FROM squares WHERE name = 'A'")
            .unwrap();
        assert_eq!(db.try_clone().unwrap().row_count("squares").unwrap(), 1);
    }

    /// GeoParquet, which DuckDB writes for a geometry column, imports with
    /// its CRS and an R-tree index.
    #[test]
    fn geoparquet_imports() {
        let Some(db) = spatial_available() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("points.parquet");
        db.execute_batch(&format!(
            "COPY (SELECT ST_Point(i % 360 - 180, i % 170 - 85) AS geom, i FROM range(1000) r(i)) \
             TO {} (FORMAT parquet)",
            quote_literal(&path.to_string_lossy())
        ))
        .unwrap();
        let s = db.import_vector(&path, "points").unwrap();
        assert_eq!(s.rows, 1000);
        assert_eq!(s.geometry_column.as_deref(), Some("geom"));
        assert_eq!(s.crs.as_deref(), Some("OGC:CRS84"));
        assert_eq!(s.geometry_type.as_deref(), Some("POINT"));
        assert_eq!(s.extent, Some(Bbox::new(-180.0, -85.0, 179.0, 84.0)));
        let indexes = db
            .query_json("SELECT index_name FROM duckdb_indexes() WHERE table_name = 'points'")
            .unwrap();
        assert_eq!(indexes, [r#"{"index_name":"points_geom_rtree"}"#]);
    }

    /// `geometry_types` lists every type in the column, where the import
    /// summary's `geometry_type` is the first feature's.
    #[test]
    fn geometry_types_lists_every_type() {
        let Some(db) = spatial_available() else {
            return;
        };
        db.execute_batch(
            "CREATE TABLE mixed AS SELECT ST_GeomFromText(w) AS geom FROM (VALUES \
             ('POINT (1 1)'), ('POLYGON ((0 0, 1 0, 1 1, 0 0))'), (NULL), \
             ('MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)))'), ('POINT (2 2)')) v(w); \
             CREATE TABLE empty AS SELECT * FROM mixed WHERE false;",
        )
        .unwrap();
        assert_eq!(
            db.geometry_types("mixed", "geom").unwrap(),
            ["MULTIPOLYGON", "POINT", "POLYGON"]
        );
        assert_eq!(db.geometry_type("mixed", "geom").unwrap().unwrap(), "POINT");
        assert!(db.geometry_types("empty", "geom").unwrap().is_empty());
    }

    /// A query window reads only what intersects it, through the R-tree
    /// index that the import built.
    #[test]
    fn windows_read_through_the_rtree_index() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        // The map CRS decides whether the geometry is clipped to a domain
        // (Web Mercator, Equal Earth) as well; filters on other columns or on
        // the geometry and the parameters come on top, as does the geometry
        // type filter of a mixed table's default style (#170).
        let polygons = carto_core::library::geometry_filter(
            carto_core::library::PresetGeometry::Polygon,
            "geom",
        );
        for (target, filter) in [
            ("EPSG:4326", None),
            ("EPSG:3857", None),
            ("EPSG:8857", None),
            ("EPSG:8857", Some("pop > 5")),
            ("EPSG:8857", Some("ST_Intersects(geom, view_bbox)")),
            ("EPSG:4326", Some(polygons.as_str())),
            ("EPSG:8857", Some(polygons.as_str())),
        ] {
            let mut rule = VectorStyle::default_polygon().rules[0].clone();
            rule.filter = filter.map(str::to_string);
            // Around square A (0..10), in degrees whatever the map CRS.
            let params = RenderParams {
                target_crs: target,
                scale_denominator: 2e7,
                view_bbox: Bbox::new(-1e7, -1e7, 1e7, 1e7),
                window: Some(Bbox::new(-1.0, -1.0, 12.0, 12.0)),
            };
            let query = compile(&rule, &SQUARES, &params);
            let rows = db.query_styled(&query).unwrap();
            assert_eq!(rows.len(), 1, "{target} {filter:?}: only square A");
            // The plan of the statement `query_styled` runs, with the render
            // parameters bound.
            let mut stmt = db
                .conn()
                .prepare(&format!("EXPLAIN {}", query.sql))
                .unwrap();
            let plan: Vec<String> = stmt
                .query_map(duckdb::params_from_iter(&query.params), |r| {
                    r.get::<_, String>(1)
                })
                .unwrap()
                .collect::<duckdb::Result<_>>()
                .unwrap();
            let plan = plan.join("\n");
            assert!(
                plan.contains("RTREE_INDEX_SCAN"),
                "{target} {filter:?}: {plan}"
            );
        }
    }

    /// The field calculator's checks: the type of a column expression, and
    /// DuckDB's objection to one that is not a single value of one
    /// `SELECT`, with nothing of it run.
    #[test]
    fn column_expressions_are_checked_without_running() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        // As the session checks a type the user gave.
        let check = |expr: &str, cast: Option<&str>| {
            cast.map_or(Ok(()), check_type_name)?;
            db.check_column_expr("squares", expr, cast)
        };
        assert_eq!(check("pop / ST_Area(geom)", None).unwrap(), "DOUBLE");
        assert_eq!(check("name || '!' -- a comment", None).unwrap(), "VARCHAR");
        assert_eq!(check("pop", Some("BIGINT")).unwrap(), "BIGINT");
        assert_eq!(
            check("pop", Some("DECIMAL(10, 2)")).unwrap(),
            "DECIMAL(10,2)"
        );
        // DuckDB types an untyped NULL as INTEGER.
        assert_eq!(check("NULL", None).unwrap(), "INTEGER");
        let refusal = |expr: &str, cast: Option<&str>| check(expr, cast).unwrap_err().to_string();
        for (expr, cast, expected) in [
            (
                "1); DROP TABLE squares; SELECT (1",
                None,
                "Multiple statements provided",
            ),
            ("1), (2", None, ONE_VALUE),
            ("no_such", None, "Referenced column \"no_such\" not found"),
            ("pop +", None, "Parser Error"),
            ("?", None, NO_PARAMETERS),
            (
                "pop",
                Some("DOUBLE); DROP TABLE squares; --"),
                "is not a type name",
            ),
            ("pop", Some("'x'"), "is not a type name"),
            ("pop", Some("NOT_A_TYPE"), "NOT_A_TYPE"),
        ] {
            let message = refusal(expr, cast);
            assert!(message.contains(expected), "{expr} {cast:?}: {message}");
        }
        assert_eq!(db.row_count("squares").unwrap(), 2);
    }

    #[test]
    fn column_update_checks_resolve_aliases_without_running_values() {
        let Some(db) = spatial_available() else {
            return;
        };
        db.execute_batch(
            "CREATE TYPE number_list AS INTEGER[]; \
             CREATE TYPE number_value AS DECIMAL(8, 2);",
        )
        .unwrap();
        for ty in [
            "INTEGER[]",
            "INTEGER[2]",
            "STRUCT(values INTEGER[])",
            "MAP(VARCHAR, INTEGER)",
            "UNION(i INTEGER, s VARCHAR)",
            "VARIANT",
            "GEOMETRY",
            "GEOMETRY('EPSG:4326')",
            "number_list",
        ] {
            let error = db.check_column_update_type("nested", ty).unwrap_err();
            assert!(
                error.to_string().contains("preserving feature IDs"),
                "{ty}: {error}"
            );
        }
        for ty in [
            "INTEGER",
            "VARCHAR",
            "DECIMAL(10,2)",
            "JSON",
            "DATE",
            "BLOB",
            "number_value",
        ] {
            db.check_column_update_type("scalar", ty).unwrap();
        }
    }

    /// The field calculator's column changes run as one transaction, keep
    /// the feature ids (`rowid`) and the R-tree index (whether or not DuckDB
    /// alters an indexed table), and leave the table as it was when a
    /// statement fails.
    #[test]
    fn altering_a_table_keeps_its_rows_and_rtree_index() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let rows = |db: &Database| {
            db.query_json("SELECT rowid AS fid, name FROM squares ORDER BY rowid")
                .unwrap()
        };
        let before = rows(&db);
        db.alter_table(
            "squares",
            "ALTER TABLE squares ADD COLUMN density DOUBLE;\n\
             UPDATE squares SET density = (pop / ST_Area(geom)\n);",
        )
        .unwrap();
        assert_eq!(
            db.query_json("SELECT rowid AS fid, density FROM squares ORDER BY rowid")
                .unwrap(),
            [r#"{"fid":0,"density":0.1}"#, r#"{"fid":1,"density":0.2}"#]
        );
        assert_eq!(rows(&db), before);

        // A cast that fails for one row fails the whole change.
        let error = db
            .alter_table(
                "squares",
                "ALTER TABLE squares ADD COLUMN n INTEGER;\n\
                 UPDATE squares SET n = (CASE WHEN name = 'B' THEN CAST(name AS INTEGER) END\n);",
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("Conversion Error"), "{error}");
        let columns = |db: &Database| -> Vec<String> {
            db.describe("squares")
                .unwrap()
                .into_iter()
                .map(|c| c.name)
                .collect()
        };
        assert_eq!(columns(&db), ["name", "pop", "geom", "density"]);
        assert_eq!(db.row_count("squares").unwrap(), 2);

        // DuckDB refuses both drops on a table with an index: one after the
        // indexed column and one before it, for different reasons.
        db.alter_table("squares", "ALTER TABLE squares DROP COLUMN density;")
            .unwrap();
        assert_eq!(columns(&db), ["name", "pop", "geom"]);
        assert_eq!(rows(&db), before);
        db.alter_table("squares", "ALTER TABLE squares DROP COLUMN pop;")
            .unwrap();
        assert_eq!(columns(&db), ["name", "geom"]);
        assert_eq!(rows(&db), before);

        let indexes = db
            .query_json("SELECT index_name FROM duckdb_indexes() WHERE table_name = 'squares'")
            .unwrap();
        assert_eq!(indexes, [r#"{"index_name":"squares_geom_rtree"}"#]);
        let params = RenderParams {
            target_crs: "EPSG:4326",
            scale_denominator: 2e7,
            view_bbox: Bbox::new(-1e7, -1e7, 1e7, 1e7),
            window: Some(Bbox::new(-1.0, -1.0, 12.0, 12.0)),
        };
        let query = compile(&VectorStyle::default_polygon().rules[0], &SQUARES, &params);
        let mut stmt = db
            .conn()
            .prepare(&format!("EXPLAIN {}", query.sql))
            .unwrap();
        let plan: Vec<String> = stmt
            .query_map(duckdb::params_from_iter(&query.params), |r| {
                r.get::<_, String>(1)
            })
            .unwrap()
            .collect::<duckdb::Result<_>>()
            .unwrap();
        assert!(plan.join("\n").contains("RTREE_INDEX_SCAN"));
    }

    /// Rows come back in table order with a window too, although the R-tree
    /// scan yields them in the order of the tree: the order features are
    /// drawn in must not change when the view gets a window.
    #[test]
    fn windowed_rows_come_in_table_order() {
        let Some(db) = spatial_available() else {
            return;
        };
        // Points scattered so that the tree's order is not the table's.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("points.parquet");
        db.execute_batch(&format!(
            "COPY (SELECT ST_Point((i * 7919) % 1000 / 10.0, (i * 104729) % 997 / 20.0) AS geom, i \
             FROM range(5000) r(i)) TO {} (FORMAT parquet)",
            quote_literal(&path.to_string_lossy())
        ))
        .unwrap();
        db.import_vector(&path, "points").unwrap();
        let source = TableSource {
            table: "points",
            geometry_column: "geom",
            crs: "EPSG:4326",
            generalized: None,
            extra_where: None,
            feature_id_column: None,
            tile_geometry: false,
        };
        let rule = VectorStyle::default_point().rules[0].clone();
        let everything = Bbox::new(-1.0, -1.0, 101.0, 51.0);
        let mut tree_order = false;
        for window in [
            None,
            Some(everything),
            Some(Bbox::new(10.0, 10.0, 40.0, 30.0)),
        ] {
            let params = RenderParams {
                target_crs: "EPSG:4326",
                scale_denominator: 2e7,
                view_bbox: everything,
                window,
            };
            let query = compile(&rule, &source, &params);
            let rows = db.query_styled(&query).unwrap();
            let ids: Vec<i64> = rows.iter().map(|r| r.feature_id).collect();
            assert!(!ids.is_empty() && ids.is_sorted(), "{window:?}");
            // What DuckDB itself returns, for the record.
            let mut stmt = db.conn().prepare(&query.sql).unwrap();
            let raw: Vec<i64> = stmt
                .query_map(duckdb::params_from_iter(&query.params), |r| r.get(0))
                .unwrap()
                .collect::<duckdb::Result<_>>()
                .unwrap();
            assert_eq!(raw.len(), rows.len());
            tree_order |= !raw.is_sorted();
        }
        assert!(
            tree_order,
            "DuckDB now returns R-tree scans in table order; the sort in query_styled is moot"
        );
    }

    /// A wiggly ring of `n` vertices around (`cx`, `cy`), radius about
    /// `r` degrees, as one GeoJSON polygon feature.
    fn wiggly_ring(name: &str, cx: f64, cy: f64, r: f64, n: usize) -> String {
        let mut coords: Vec<String> = (0..n)
            .map(|i| {
                let a = i as f64 / n as f64 * std::f64::consts::TAU;
                let radius = r * (1.0 + 0.002 * (40.0 * a).sin());
                format!("[{},{}]", cx + radius * a.cos(), cy + radius * a.sin())
            })
            .collect();
        coords.push(coords[0].clone());
        format!(
            r#"{{"type":"Feature","properties":{{"name":"{name}","pop":{n}}},"geometry":{{"type":"Polygon","coordinates":[[{}]]}}}}"#,
            coords.join(",")
        )
    }

    /// Two 10 000-vertex rings and a square, imported as `rings`.
    fn rings() -> Option<(Database, tempfile::TempDir)> {
        let db = spatial_available()?;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rings.geojson");
        let features = [
            wiggly_ring("north", 0.0, 40.0, 10.0, 10_000),
            wiggly_ring("south", 60.0, -20.0, 5.0, 10_000),
            r#"{"type":"Feature","properties":{"name":"square","pop":4},"geometry":{"type":"Polygon","coordinates":[[[100,0],[101,0],[101,1],[100,1],[100,0]]]}}"#.to_string(),
        ];
        std::fs::write(
            &path,
            format!(
                r#"{{"type":"FeatureCollection","features":[{}]}}"#,
                features.join(",")
            ),
        )
        .unwrap();
        db.import_vector(&path, "rings").unwrap();
        Some((db, tmp))
    }

    /// What `query_json` returned before #322 bounded it to the project's
    /// tables: rows of catalog functions and files, for tests that inspect
    /// what the engine wrote.
    fn unguarded_json(db: &Database, sql: &str) -> Vec<String> {
        db.run(|conn| {
            let mut stmt = conn.prepare(&format!("SELECT to_json(q) FROM ({sql}) q"))?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect()
        })
        .unwrap()
    }

    fn table_names(db: &Database) -> Vec<String> {
        unguarded_json(
            db,
            "SELECT table_name FROM duckdb_tables() \
             WHERE database_name = current_database() ORDER BY table_name",
        )
        .iter()
        .map(|row| {
            let v: serde_json::Value = serde_json::from_str(row).unwrap();
            v["table_name"].as_str().unwrap().to_string()
        })
        .collect()
    }

    /// Distance from `p` to the segment `a`–`b`.
    fn segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 == 0.0 {
            0.0
        } else {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        };
        let (x, y) = (a[0] + t * dx - p[0], a[1] + t * dy - p[1]);
        (x * x + y * y).sqrt()
    }

    /// A generalized copy is made once, holds the table's `rowid`s, and
    /// keeps every ring within its tolerance with far fewer vertices.
    #[test]
    fn generalized_copies_are_made_once_and_stay_within_the_tolerance() {
        let Some((db, _tmp)) = rings() else {
            return;
        };
        // 1 : 15 M: 1587 m, bucket 10 (1024 m), about 0.0092°.
        let bucket = generalization::bucket(1.5e7).unwrap();
        assert_eq!(bucket, 10);
        let tolerance = generalization::bucket_tolerance(bucket, "EPSG:4326").unwrap();
        let (name, first) = db
            .statements_run_by(|| db.generalized_source("rings", "geom", bucket, tolerance))
            .unwrap();
        let name = name.unwrap();
        assert_eq!(name, "rings__gen10");
        let creates = |statements: &[String]| {
            statements
                .iter()
                .filter(|s| s.contains("CREATE TABLE \"rings__gen10\""))
                .count()
        };
        assert_eq!(creates(&first), 1, "{first:#?}");
        assert!(
            first.iter().any(|s| s.contains("USING RTREE")),
            "{first:#?}"
        );
        // Asked again, on this connection or another: nothing runs.
        let clone = db.try_clone().unwrap();
        for db in [&db, &clone] {
            let (again, statements) = db
                .statements_run_by(|| db.generalized_source("rings", "geom", bucket, tolerance))
                .unwrap();
            assert_eq!(again.unwrap(), name);
            assert_eq!(creates(&statements), 0, "{statements:#?}");
        }
        assert!(table_names(&db).contains(&name));
        // The copy is the engine's: not one of the project's tables.
        let listed: Vec<String> = db
            .list_tables()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(listed, ["rings"]);

        // Every row, with the table's rowid.
        let ids = |sql: &str| -> Vec<i64> {
            let mut stmt = db.conn().prepare(sql).unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<duckdb::Result<_>>()
                .unwrap()
        };
        assert_eq!(
            ids("SELECT rowid FROM rings__gen10 ORDER BY 1"),
            ids("SELECT rowid FROM rings ORDER BY 1")
        );
        let pairs = |sql: &str| -> Vec<(i64, String, String)> {
            let mut stmt = db.conn().prepare(sql).unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<duckdb::Result<_>>()
                .unwrap()
        };
        let rows = pairs(
            "SELECT r.rowid, ST_AsGeoJSON(r.geom), ST_AsGeoJSON(g.__carto_geom) \
             FROM rings r JOIN rings__gen10 g USING (rowid) ORDER BY r.rowid",
        );
        assert_eq!(rows.len(), 3);
        for (id, original, simplified) in rows {
            let original = &polygon_coordinates(&original)[0];
            let simplified = &polygon_coordinates(&simplified)[0];
            if original.len() <= 5 {
                // The square has nothing to simplify.
                assert_eq!(simplified, original, "feature {id}");
                continue;
            }
            assert!(
                simplified.len() * 5 <= original.len(),
                "feature {id}: {} of {} vertices left",
                simplified.len(),
                original.len()
            );
            // Every simplified vertex is one of the ring's…
            for p in simplified {
                assert!(
                    original.contains(p),
                    "feature {id}: {p:?} is not on the ring"
                );
            }
            // …and every vertex of the ring is within the tolerance of the
            // simplified ring.
            let worst = original
                .iter()
                .map(|&p| {
                    simplified
                        .windows(2)
                        .map(|s| segment_distance(p, s[0], s[1]))
                        .fold(f64::INFINITY, f64::min)
                })
                .fold(0.0, f64::max);
            assert!(
                worst <= tolerance * (1.0 + 1e-9),
                "feature {id}: {worst} > {tolerance}"
            );
            assert!(worst > tolerance / 10.0, "feature {id}: hardly simplified");
        }
    }

    #[test]
    fn copied_geometry_uses_the_compacted_feature_ids() {
        let Some((db, tmp)) = rings() else {
            return;
        };
        db.execute_batch("DELETE FROM rings WHERE name = 'south'")
            .unwrap();
        let name = db.generalized_source("rings", "geom", 10, 0.01).unwrap();
        let path = tmp.path().join("filtered.duckdb");
        db.copy_to_file(&path).unwrap();
        let copy = Database::open(&path).unwrap();
        let rows = |db: &Database| -> i64 {
            db.conn()
                .query_row(
                    "SELECT count(*) FROM rings JOIN rings__gen10 USING (rowid) \
                 WHERE ST_Intersects(geom, __carto_geom)",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(rows(&db), 2);
        assert_eq!(
            copy.generalized_source("rings", "geom", 10, 0.01).unwrap(),
            name
        );
        assert_eq!(rows(&copy), 2);
        assert_eq!(rows(&db), 2, "the original still uses its own ids");
        drop(copy);
        let reopened = Database::open(&path).unwrap();
        let (derived, log) = reopened
            .statements_run_by(|| reopened.generalized_source("rings", "geom", 10, 0.01))
            .unwrap();
        assert_eq!(derived.unwrap(), name);
        assert!(
            !log.iter()
                .any(|q| q.contains("DROP TABLE") || q.contains("CREATE TABLE"))
        );
        assert_eq!(rows(&reopened), 2);
    }

    /// Re-importing a table drops its generalized copies, so the next render
    /// makes them again from the new data, and leaves other tables' alone.
    #[test]
    fn reimports_drop_the_generalized_copies() {
        let Some((db, tmp)) = rings() else {
            return;
        };
        let path = tmp.path().join("squares.geojson");
        std::fs::write(&path, GEOJSON).unwrap();
        db.import_vector(&path, "rings_x").unwrap();
        for scale in [1.5e7, 1.5e8] {
            for table in ["rings", "rings_x"] {
                db.generalized_for_scale(table, "geom", "EPSG:4326", scale)
                    .unwrap()
                    .unwrap();
            }
        }
        assert_eq!(
            table_names(&db),
            [
                "rings",
                "rings__gen10",
                "rings__gen13",
                "rings_x",
                "rings_x__gen10",
                "rings_x__gen13"
            ]
        );
        db.import_vector(&path, "rings").unwrap();
        assert_eq!(
            table_names(&db),
            ["rings", "rings_x", "rings_x__gen10", "rings_x__gen13"]
        );
        // Made again, from the squares now in `rings`.
        let name = db
            .generalized_for_scale("rings", "geom", "EPSG:4326", 1.5e7)
            .unwrap()
            .unwrap();
        assert_eq!(db.row_count(&name).unwrap(), 2);
    }

    /// No copy where it would not help: zoomed in, for points, or when the
    /// layer's unit is unknown.
    #[test]
    fn generalization_is_skipped_where_it_cannot_help() {
        let Some((db, _tmp)) = rings() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("points.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[
              {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#,
        )
        .unwrap();
        db.import_vector(&path, "points").unwrap();
        let generalized = |table: &str, crs: &str, scale: f64| {
            db.generalized_for_scale(table, "geom", crs, scale).unwrap()
        };
        assert_eq!(generalized("rings", "EPSG:4326", 1e4), None);
        assert_eq!(generalized("points", "EPSG:4326", 1.5e8), None);
        assert_eq!(generalized("rings", "not a CRS", 1.5e8), None);
        assert_eq!(table_names(&db), ["points", "rings"]);
        assert_eq!(
            generalized("rings", "EPSG:4326", 1.5e8).as_deref(),
            Some("rings__gen13")
        );
    }

    /// With a generalized copy the query reads the copy's geometry, through
    /// its own R-tree index and the table's, while feature ids, filters and
    /// expressions, a bare `geom` or `rowid` included, are the table's.
    #[test]
    fn generalized_queries_read_the_copy_through_its_rtree_index() {
        let Some((db, _tmp)) = rings() else {
            return;
        };
        let explain = |query: &CompiledQuery| -> String {
            let mut stmt = db
                .conn()
                .prepare(&format!("EXPLAIN {}", query.sql))
                .unwrap();
            let plan: Vec<String> = stmt
                .query_map(duckdb::params_from_iter(&query.params), |r| {
                    r.get::<_, String>(1)
                })
                .unwrap()
                .collect::<duckdb::Result<_>>()
                .unwrap();
            plan.join("\n")
        };
        let generalized = db
            .generalized_for_scale("rings", "geom", "EPSG:4326", 1.5e7)
            .unwrap()
            .unwrap();
        let raw = TableSource {
            table: "rings",
            geometry_column: "geom",
            crs: "EPSG:4326",
            generalized: None,
            extra_where: None,
            feature_id_column: None,
            tile_geometry: false,
        };
        let simplified = TableSource {
            generalized: Some(&generalized),
            ..raw
        };
        // A bare `rowid`, in a property and the filter, is the feature id
        // (the copy has one too, which a careless join made ambiguous).
        let rule = fill_rule(
            sql("CASE WHEN ST_NPoints(geom) > 100 THEN '#ff0000' ELSE '#0000ff' END"),
            sql("pop / 1000 + rowid"),
            Some("ST_GeometryType(geom) = 'POLYGON' AND name <> 'south' AND rowid + pop <> 10001"),
        );
        for target in ["EPSG:4326", "EPSG:8857"] {
            for window in [None, Some(Bbox::new(-20.0, 20.0, 20.0, 60.0))] {
                let params = RenderParams {
                    target_crs: target,
                    scale_denominator: 1.5e7,
                    view_bbox: Bbox::new(-180.0, -90.0, 180.0, 90.0),
                    window,
                };
                let read = |source: &TableSource| {
                    let query = compile(&rule, source, &params);
                    let rows = db.query_styled(&query).unwrap();
                    (query, rows)
                };
                let (raw_query, raw_rows) = read(&raw);
                let (query, rows) = read(&simplified);
                assert!(!raw_query.sql.contains(GEN_ALIAS));
                assert!(
                    query.sql.contains(
                        "FROM \"rings\" JOIN \"rings__gen10\" AS __carto_gen USING (rowid)"
                    ),
                    "{}",
                    query.sql
                );
                let ids =
                    |rows: &[StyledRow]| rows.iter().map(|r| r.feature_id).collect::<Vec<_>>();
                let expected: &[i64] = if window.is_some() { &[0] } else { &[0, 2] };
                assert_eq!(ids(&raw_rows), expected, "{target} {window:?}");
                assert_eq!(ids(&rows), expected, "{target} {window:?}");
                // The same values: expressions see the table's geometry and
                // its rowid.
                for (a, b) in raw_rows.iter().zip(&rows) {
                    assert_eq!(a.values, b.values, "{target} {window:?}");
                }
                let widths = |rows: &[StyledRow]| -> Vec<f64> {
                    rows.iter()
                        .map(|r| match r.values[1] {
                            Some(SlotValue::Number(n)) => n,
                            ref other => panic!("{other:?}"),
                        })
                        .collect()
                };
                let expected_widths: &[f64] = if window.is_some() {
                    &[10.0]
                } else {
                    &[10.0, 2.004]
                };
                assert_eq!(widths(&rows), expected_widths, "{target} {window:?}");
                // Fewer coordinates for the ring.
                let size = |rows: &[StyledRow]| rows[0].geojson.len();
                assert!(size(&rows) * 4 < size(&raw_rows), "{target} {window:?}");
                if window.is_some() {
                    // The copy through its R-tree index. (The table is read
                    // whole: the filter's test of `geom` is pushed into its
                    // scan beside the window, as it is without a copy.)
                    let plan = explain(&query);
                    assert!(
                        plan.contains("RTREE_INDEX_SCAN") && plan.contains("Table: rings__gen10"),
                        "{target}: {plan}"
                    );
                }
            }
        }
        // With a filter on other columns both tables are read through their
        // R-tree index (the copy and, as there are two, the table), neither
        // whole: DuckDB joins two small sets of rows.
        let windowed_rule = fill_rule(sql("'#ff0000'"), sql("1"), Some("pop > 5 AND name <> 'x'"));
        for target in ["EPSG:4326", "EPSG:8857"] {
            let params = RenderParams {
                target_crs: target,
                scale_denominator: 1.5e7,
                view_bbox: Bbox::new(-180.0, -90.0, 180.0, 90.0),
                window: Some(Bbox::new(-20.0, 20.0, 20.0, 60.0)),
            };
            let query = compile(&windowed_rule, &simplified, &params);
            let plan = explain(&query);
            assert!(
                plan.matches("RTREE_INDEX_SCAN").count() == 2
                    && plan.contains("Table: rings__gen10")
                    && !plan.contains("SEQ_SCAN"),
                "{target}: {plan}"
            );
            let ids: Vec<i64> = db
                .query_styled(&query)
                .unwrap()
                .iter()
                .map(|r| r.feature_id)
                .collect();
            assert_eq!(ids, [0], "{target}");
        }
        // A filter on the feature id alone, as the window draws it. (Without
        // a window, DuckDB 1.5's R-tree optimizer fails `rowid % 5 = 0`
        // with an internal error, with or without a copy; with one, it
        // fails `rowid <> 1`.)
        let by_id = fill_rule(sql("'#ff0000'"), sql("1"), Some("rowid % 5 = 0"));
        let windowed = RenderParams {
            target_crs: "EPSG:8857",
            scale_denominator: 1.5e7,
            view_bbox: Bbox::new(-180.0, -90.0, 180.0, 90.0),
            window: Some(Bbox::new(-180.0, -90.0, 180.0, 90.0)),
        };
        for source in [&raw, &simplified] {
            let rows = db
                .query_styled(&compile(&by_id, source, &windowed))
                .unwrap();
            let ids: Vec<i64> = rows.iter().map(|r| r.feature_id).collect();
            assert_eq!(ids, [0], "{:?}", source.generalized);
        }
        // Repairs read the copy too.
        let params = RenderParams {
            target_crs: "EPSG:8857",
            scale_denominator: 1.5e7,
            view_bbox: Bbox::new(-180.0, -90.0, 180.0, 90.0),
            window: None,
        };
        let repair = compile(&rule, &simplified, &params).repair_sql.unwrap();
        assert!(
            repair.starts_with("SELECT __carto_gen.rowid, ST_AsGeoJSON(")
                && repair.contains("FROM \"rings__gen10\" AS __carto_gen")
                && repair.ends_with("WHERE __carto_gen.rowid IN "),
            "{repair}"
        );
        let sql = format!("{repair}(0, 2)");
        let mut stmt = db.conn().prepare(&sql).unwrap();
        let repaired: Vec<i64> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<duckdb::Result<_>>()
            .unwrap();
        assert_eq!(repaired, [0, 2]);
    }

    /// DuckDB's PROJ takes an inline `+proj=aeqd` string: a corridor of a
    /// straight 0.1° meridian segment by 500 m is about 2·d·length plus the
    /// round ends (π·d²), and its envelope is the segment grown by d.
    #[test]
    fn corridor_is_buffered_in_metres() {
        let Some(db) = spatial_available() else {
            return;
        };
        let line = "LINESTRING (-110.7 43.5, -110.7 43.6)";
        let (wkt, m2, b) = db.lonlat_corridor(line, 500.0).unwrap().unwrap();
        assert!(wkt.starts_with("POLYGON"), "{wkt}");
        // 0.1° of latitude at 43.55° N is about 11 115 m.
        let length = 11_115.0;
        let expected = 2.0 * 500.0 * length + std::f64::consts::PI * 500.0 * 500.0;
        assert!(
            (m2 - expected).abs() / expected < 0.01,
            "{m2} vs {expected}"
        );
        let dlon = 500.0 / (111_320.0 * 43.55_f64.to_radians().cos());
        assert!((b[0] - (-110.7 - dlon)).abs() < 1e-4, "{b:?}");
        assert!((b[2] - (-110.7 + dlon)).abs() < 1e-4, "{b:?}");
        assert!((b[1] - (43.5 - 500.0 / 111_100.0)).abs() < 1e-4, "{b:?}");
        // Twice the distance, about twice the area; the same input, the
        // same text.
        let (_, m2_1000, _) = db.lonlat_corridor(line, 1000.0).unwrap().unwrap();
        assert!(m2_1000 > 1.9 * m2, "{m2_1000} {m2}");
        assert_eq!(db.lonlat_corridor(line, 500.0).unwrap().unwrap().0, wkt);
        assert!(db.lonlat_corridor(line, 0.0).is_err());
        // Measured and mapped like any shape.
        let (area, envelope) = db.lonlat_shape_measure(&wkt).unwrap().unwrap();
        assert!((area - m2).abs() / m2 < 1e-6, "{area} {m2}");
        assert_eq!(envelope, b);
        let (extent, rings) = db.lonlat_shape_in_crs(&wkt, "EPSG:3857").unwrap().unwrap();
        assert_eq!(rings.len(), 1);
        assert!(rings[0].len() > 16);
        assert!(
            extent.min_x < -12_322_000.0 && extent.max_x > -12_324_000.0,
            "{extent:?}"
        );
        let square = "POLYGON ((0 0, 1 0, 1 1, 0 1, 0 0), (0.2 0.2, 0.4 0.2, 0.4 0.4, 0.2 0.2))";
        let (_, rings) = db
            .lonlat_shape_in_crs(square, "EPSG:4326")
            .unwrap()
            .unwrap();
        assert_eq!(rings.len(), 2, "outer and inner rings");
        assert_eq!(rings[0][1], [1.0, 0.0]);
    }

    /// A row's geometry in lon/lat, by rowid, from a projected column.
    #[test]
    fn feature_geometry_is_read_in_lonlat() {
        let Some(db) = spatial_available() else {
            return;
        };
        db.execute_batch(
            "CREATE TABLE lines AS SELECT * FROM (VALUES \
             (ST_Transform(ST_GeomFromText('LINESTRING (7 46, 8 47)'), 'EPSG:4326', 'EPSG:3857', true)), \
             (NULL)) t(geom);",
        )
        .unwrap();
        let (kind, wkt) = db
            .feature_geometry_lonlat("lines", "geom", 0, "EPSG:3857")
            .unwrap()
            .unwrap();
        assert_eq!(kind, "LINESTRING");
        let numbers: Vec<f64> = wkt
            .trim_start_matches("LINESTRING (")
            .trim_end_matches(')')
            .split([' ', ','])
            .filter(|t| !t.is_empty())
            .map(|t| t.parse().unwrap())
            .collect();
        for (got, want) in numbers.iter().zip([7.0, 46.0, 8.0, 47.0]) {
            assert!((got - want).abs() < 1e-9, "{wkt}");
        }
        assert!(
            db.feature_geometry_lonlat("lines", "geom", 1, "EPSG:3857")
                .unwrap()
                .is_none()
        );
        assert!(
            db.feature_geometry_lonlat("lines", "geom", 9, "EPSG:3857")
                .unwrap()
                .is_none()
        );
    }

    /// Intersect keeps whole every feature that meets the shape; cut keeps
    /// the same features, each cut to it, of its own dimension.
    #[test]
    fn clip_to_shape_intersects_or_cuts() {
        let Some(db) = spatial_available() else {
            return;
        };
        let rows = "CREATE OR REPLACE TABLE t AS SELECT * FROM (VALUES \
             ('inside', ST_GeomFromText('POINT (0.5 0.5)')), \
             ('across', ST_GeomFromText('LINESTRING (-1 0.5, 2 0.5)')), \
             ('corner', ST_GeomFromText('POLYGON ((0.8 0.8, 1.5 0.8, 1.5 1.5, 0.8 1.5, 0.8 0.8))')), \
             ('touching', ST_GeomFromText('LINESTRING (1 2, 1 1, 2 1)')), \
             ('outside', ST_GeomFromText('POINT (5 5)')), \
             ('none', NULL)) v(name, geom);";
        // A triangle: (0,0)-(1,0)-(0,1) would miss the corner; use a square.
        let square = "POLYGON ((0 0, 1 0, 1 1, 0 1, 0 0))";
        db.execute_batch(rows).unwrap();
        assert_eq!(
            db.clip_to_lonlat_shape("t", "geom", "EPSG:4326", square, false)
                .unwrap(),
            4
        );
        let length: f64 = db
            .conn()
            .query_row(
                "SELECT ST_Length(geom) FROM t WHERE name = 'across'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(length, 3.0, "kept whole");
        db.execute_batch(rows).unwrap();
        // Cut: the line touching the corner only at one point becomes a
        // point of a line's collection, which keeps nothing of dimension 1.
        assert_eq!(
            db.clip_to_lonlat_shape("t", "geom", "EPSG:4326", square, true)
                .unwrap(),
            3
        );
        let cut: Vec<(String, String, f64)> = {
            let mut stmt = db
                .conn()
                .prepare(
                    "SELECT name, ST_GeometryType(geom)::VARCHAR, \
                     ST_Length(geom) + ST_Area(geom) FROM t ORDER BY name",
                )
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        assert_eq!(cut[0].0, "across");
        assert_eq!((cut[0].1.as_str(), cut[0].2), ("LINESTRING", 1.0));
        assert_eq!(cut[1].0, "corner");
        assert_eq!(cut[1].1, "POLYGON");
        assert!((cut[1].2 - 0.04).abs() < 1e-9, "{cut:?}");
        assert_eq!(cut[2].0, "inside");
        // In a projected column, the shape is transformed into its CRS.
        db.execute_batch(
            "CREATE OR REPLACE TABLE m AS SELECT ST_Transform(ST_GeomFromText(w), \
             'EPSG:4326', 'EPSG:3857', true) AS geom FROM (VALUES ('POINT (0.5 0.5)'), \
             ('POINT (3 3)')) v(w);",
        )
        .unwrap();
        assert_eq!(
            db.clip_to_lonlat_shape("m", "geom", "EPSG:3857", square, true)
                .unwrap(),
            1
        );
        assert!(
            db.clip_to_lonlat_shape("m", "geom", "EPSG:4326", "LINESTRING (0 0, 1 1)", false)
                .is_err()
        );
    }
}
