//! Worker-owned terrain vector generation and invisible DuckDB publication staging.
//! Indexed generation tables keep their names: DuckDB refuses indexed-table
//! rename. A session Command switches ordinary vector source pointers instead.
use std::io::Write;
use std::sync::{atomic::Ordering, mpsc};
use std::time::Duration;

use carto_core::derived_terrain::*;
use carto_core::terrain::GridWindow;
use carto_terrain::contours::{canonicalize_line, emit_segments};
use carto_terrain::{ElevationProvider, TerrainReadControl, TerrainReadError};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::contour_spool::ContourSpool;
use crate::{Database, quote_ident, quote_literal};

mod classes;
pub use classes::{ClassLimits, class_fingerprint, prepare_classes};

type Result<T> = std::result::Result<T, TerrainReadError>;
pub const GENERATION_TABLE_PREFIX: &str = "__carto_derived_";
/// DuckDB identifiers are case-insensitive, including metadata-only aliases.
pub fn is_generation_table(table: &str) -> bool {
    table
        .get(..GENERATION_TABLE_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(GENERATION_TABLE_PREFIX))
}
fn fail(s: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(s.into())
}
fn sql(e: impl std::fmt::Display) -> TerrainReadError {
    TerrainReadError::Io(e.to_string())
}

#[derive(Debug, Clone, Copy)]
pub struct ContourLimits {
    pub tile_size: u32,
    pub max_levels_per_cell: u32,
    pub max_segments: u64,
    pub max_points_per_feature: usize,
    pub max_spool_bytes: u64,
    pub max_output_bytes: u64,
}
impl Default for ContourLimits {
    fn default() -> Self {
        Self {
            tile_size: 256,
            max_levels_per_cell: 4096,
            max_segments: 4_000_000,
            max_points_per_feature: 1_000_000,
            max_spool_bytes: 4 * 1024 * 1024 * 1024,
            max_output_bytes: 1024 * 1024 * 1024,
        }
    }
}

/// Full deterministic identity. Navigation-only layer UUIDs, runtime budgets,
/// tile size, timestamps, view and backing table names are excluded.
pub fn contour_fingerprint(
    input: &DerivedTerrainInput,
    aoi: GridWindow,
    settings: &ContourSettings,
) -> Result<String> {
    generation_fingerprint(input, aoi, "marching_squares_v1", settings)
}
fn generation_fingerprint<S: Serialize>(
    input: &DerivedTerrainInput,
    aoi: GridWindow,
    algorithm: &'static str,
    settings: &S,
) -> Result<String> {
    #[derive(Serialize)]
    struct Identity<'a, S> {
        algorithm: &'static str,
        sources: &'a [carto_core::terrain::TerrainSource],
        grid: &'a carto_core::terrain::ProcessingGrid,
        preprocessing: &'a carto_core::terrain::TerrainPreprocessing,
        managed_files: &'a [carto_core::terrain::ManagedTerrainFile],
        aoi: GridWindow,
        settings: &'a S,
    }
    struct HashWriter(Sha256);
    impl Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut hash = HashWriter(Sha256::new());
    serde_json::to_writer(
        &mut hash,
        &Identity {
            algorithm,
            sources: &input.sources,
            grid: &input.grid,
            preprocessing: &input.preprocessing,
            managed_files: &input.managed_files,
            aoi,
            settings,
        },
    )
    .map_err(sql)?;
    Ok(format!("{:x}", hash.0.finalize()))
}

fn validate_generation_table(table: &str) -> Result<()> {
    if !table.starts_with(GENERATION_TABLE_PREFIX)
        || !table
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || table.len() > 128
    {
        return Err(fail("invalid internal generation table name"));
    }
    Ok(())
}

/// Owns an uncommitted connection. Drop before publication rolls back all data
/// and indexes; a failed post-COMMIT model preflight can still discard the table.
/// Once accepted, the private document DB retains immutable history generations.
pub struct PreparedDerivedVector {
    db: Database,
    table: String,
    descriptor: DerivedTerrainVector,
    committed: bool,
    published: bool,
}
impl PreparedDerivedVector {
    pub fn database_id(&self) -> u64 {
        self.db.id()
    }
    pub fn database_clone(&self) -> std::result::Result<Database, crate::DataError> {
        self.db.try_clone()
    }
    pub fn table(&self) -> &str {
        &self.table
    }
    pub fn descriptor(&self) -> &DerivedTerrainVector {
        &self.descriptor
    }
    /// Only call after the Session has validated its complete command under lock.
    pub fn commit(&mut self) -> Result<()> {
        if self.committed {
            return Err(fail("prepared generation already committed"));
        }
        self.db.conn().execute_batch("COMMIT").map_err(sql)?;
        self.committed = true;
        Ok(())
    }
    pub fn accept_publication(&mut self) {
        assert!(self.committed, "publication follows commit");
        self.published = true;
    }
}
impl Drop for PreparedDerivedVector {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.db.conn().execute_batch("ROLLBACK");
        } else if !self.published {
            let _ = self.db.conn().execute_batch(&format!(
                "DROP TABLE IF EXISTS {}",
                quote_ident(&self.table)
            ));
        }
    }
}

struct QueryCancellation {
    stop: mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl QueryCancellation {
    fn new(db: &Database, control: &TerrainReadControl) -> Result<Self> {
        let token = control.cancellation_token().clone();
        let handle = db.conn().interrupt_handle();
        let (stop, receiver) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("derived-query-cancellation".into())
            .spawn(move || {
                loop {
                    if token.load(Ordering::Acquire) {
                        handle.interrupt();
                        break;
                    }
                    if !matches!(
                        receiver.recv_timeout(Duration::from_millis(20)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })
            .map_err(sql)?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}
impl Drop for QueryCancellation {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Generate the entire AOI from the original provider. All source I/O, stitching,
/// canonicalization, SQL insertion/sort and R-tree construction happen here,
/// outside the Session mutex. Every output row has a real immutable BIGINT
/// `rowid`; no provisional DuckDB transaction-local pseudo-rowid is published.
#[allow(clippy::too_many_arguments)] // Separate frozen generation inputs from the worker's database, provider and job limits.
pub fn prepare_contours(
    db: Database,
    table: String,
    input: DerivedTerrainInput,
    aoi: GridWindow,
    settings: ContourSettings,
    provider: &mut dyn ElevationProvider,
    control: &TerrainReadControl,
    limits: ContourLimits,
) -> Result<PreparedDerivedVector> {
    control.check_cancelled()?;
    input.validate().map_err(fail)?;
    validate_aoi(&input.grid, aoi).map_err(fail)?;
    settings.validate().map_err(fail)?;
    if provider.grid() != &input.grid {
        return Err(fail("contour provider grid differs from frozen input"));
    }
    validate_generation_table(&table)?;
    if limits.tile_size == 0 || limits.tile_size > 1024 || limits.max_output_bytes == 0 {
        return Err(fail("invalid contour work limits"));
    }
    let fingerprint = contour_fingerprint(&input, aoi, &settings)?;
    let descriptor = DerivedTerrainVector {
        version: 1,
        input,
        aoi,
        product: DerivedTerrainProduct::Contours(settings.clone()),
        fingerprint,
        content_revision: "0".repeat(64),
        feature_count: 0,
    };
    let mut prepared = PreparedDerivedVector {
        db,
        table,
        descriptor,
        committed: false,
        published: false,
    };
    prepared.db.conn().execute_batch("BEGIN").map_err(sql)?;
    let _cancel = QueryCancellation::new(&prepared.db, control)?;
    let raw = format!("{}_raw", prepared.table);
    prepared.db.conn().execute_batch(&format!("CREATE TABLE {} (feature_key VARCHAR PRIMARY KEY, geometry_signature VARCHAR, level_index BIGINT, elevation_m DOUBLE, display_elevation DOUBLE, is_index BOOLEAN, wkb BLOB)",quote_ident(&raw))).map_err(sql)?;
    let mut spool = ContourSpool::new(
        control,
        limits.max_segments,
        limits.max_points_per_feature,
        limits.max_spool_bytes,
    )?;
    for y in (0..aoi.height - 1).step_by(limits.tile_size as usize) {
        for x in (0..aoi.width - 1).step_by(limits.tile_size as usize) {
            control.check_cancelled()?;
            let width = limits.tile_size.min(aoi.width - 1 - x);
            let height = limits.tile_size.min(aoi.height - 1 - y);
            let cells = GridWindow {
                x: aoi.x + i64::from(x),
                y: aoi.y + i64::from(y),
                width,
                height,
            };
            let samples = provider.read(
                GridWindow {
                    width: width + 1,
                    height: height + 1,
                    ..cells
                },
                control,
            )?;
            emit_segments(
                &prepared.descriptor.input.grid,
                &samples,
                cells,
                &settings,
                limits.max_levels_per_cell,
                control,
                |segment| spool.push(segment),
            )?;
        }
    }
    let mut bytes = 0_u64;
    let mut insert = prepared
        .db
        .conn()
        .prepare(&format!(
            "INSERT INTO {} VALUES (?,?,?,?,?,?,?) ON CONFLICT DO NOTHING",
            quote_ident(&raw)
        ))
        .map_err(sql)?;
    spool.finish(|level, mut points, cells| {
        control.check_cancelled()?;
        let _buffers = control.reserve_bytes(
            (points.len() as u64)
                .saturating_mul(64)
                .saturating_add((cells.len() as u64).saturating_mul(32))
                .saturating_add(4096),
        )?;
        let raw_wkb = line_wkb(&points)?;
        let mut key = Sha256::new();
        key.update(b"contour-feature-v1");
        key.update(level.to_le_bytes());
        key.update(&raw_wkb);
        let feature_key = format!("{:x}", key.finalize());
        if let ContourSimplification::DouglasPeuckerV1 { tolerance_m } = settings.simplification
            && let Some(mut candidate) = simplify_supported(
                &points,
                &cells,
                &prepared.descriptor.input.grid,
                tolerance_m,
                control,
            )?
        {
            let candidate_wkb = line_wkb(&candidate)?;
            let simple: bool = prepared
                .db
                .conn()
                .query_row(
                    "SELECT ST_IsSimple(ST_GeomFromWKB(?)) AND ST_IsValid(ST_GeomFromWKB(?))",
                    duckdb::params![&candidate_wkb, &candidate_wkb],
                    |row| row.get(0),
                )
                .map_err(sql)?;
            if simple && canonicalize_line(&mut candidate) {
                points = candidate;
            }
        }
        let wkb = line_wkb(&points)?;
        bytes = bytes
            .checked_add(wkb.len() as u64 + 256)
            .ok_or_else(|| fail("contour output size overflow"))?;
        if bytes > limits.max_output_bytes {
            return Err(fail("contour output exceeds the configured limit"));
        }
        let signature = format!("{:x}", Sha256::digest(&wkb));
        let elevation = settings.elevation_m(level).map_err(fail)?;
        insert
            .execute(duckdb::params![
                feature_key,
                signature,
                level,
                elevation,
                elevation / settings.unit.metres_per_unit(),
                settings.is_index(level),
                wkb
            ])
            .map_err(sql)?;
        Ok(())
    })?;
    drop(insert);
    control.check_cancelled()?;
    let target = quote_ident(&prepared.table);
    let rawq = quote_ident(&raw);
    prepared.db.conn().execute_batch(&format!("CREATE TABLE {target} (rowid BIGINT PRIMARY KEY, feature_key VARCHAR UNIQUE, geometry_signature VARCHAR, level_index BIGINT, elevation_m DOUBLE, display_elevation DOUBLE, is_index BOOLEAN, geom GEOMETRY({crs})); INSERT INTO {target} SELECT row_number() OVER (ORDER BY feature_key)-1,feature_key,geometry_signature,level_index,elevation_m,display_elevation,is_index,ST_GeomFromWKB(wkb) FROM {rawq} ORDER BY feature_key; DROP TABLE {rawq}; CREATE INDEX {index} ON {target} USING RTREE(geom);",crs=quote_literal(&prepared.descriptor.input.grid.crs.to_auth_string()),index=quote_ident(&format!("{}_rtree",prepared.table)))).map_err(sql)?;
    let mut hash = Sha256::new();
    hash.update(b"contour-content-v1");
    let mut statement = prepared
        .db
        .conn()
        .prepare(&format!(
            "SELECT rowid,feature_key,geometry_signature,level_index,elevation_m,display_elevation,is_index FROM {target} ORDER BY rowid"
        ))
        .map_err(sql)?;
    let mut rows = statement.query([]).map_err(sql)?;
    while let Some(row) = rows.next().map_err(sql)? {
        control.check_cancelled()?;
        let rowid: i64 = row.get(0).map_err(sql)?;
        if rowid != prepared.descriptor.feature_count as i64 {
            return Err(fail(
                "contour feature IDs are not the prepared deterministic order",
            ));
        }
        let key: String = row.get(1).map_err(sql)?;
        let signature: String = row.get(2).map_err(sql)?;
        hash.update(rowid.to_le_bytes());
        hash.update(key.as_bytes());
        hash.update(signature.as_bytes());
        hash.update(row.get::<_, i64>(3).map_err(sql)?.to_le_bytes());
        hash.update(row.get::<_, f64>(4).map_err(sql)?.to_bits().to_le_bytes());
        hash.update(row.get::<_, f64>(5).map_err(sql)?.to_bits().to_le_bytes());
        hash.update([u8::from(row.get::<_, bool>(6).map_err(sql)?)]);
        prepared.descriptor.feature_count += 1;
    }
    drop(rows);
    drop(statement);
    prepared.descriptor.content_revision = format!("{:x}", hash.finalize());
    prepared.descriptor.validate().map_err(fail)?;
    control.check_cancelled()?;
    Ok(prepared)
}

fn line_wkb(points: &[[f64; 2]]) -> Result<Vec<u8>> {
    let count = u32::try_from(points.len()).map_err(|_| fail("contour exceeds WKB point count"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(9 + points.len() * 16)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    bytes.push(1);
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    for point in points {
        for value in point {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    Ok(bytes)
}

fn allocated<T>(capacity: usize) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    Ok(values)
}

/// A simplified chord is admitted only within cells traversed by the original
/// contour. This conservative subset cannot bridge a nodata gap. Unsupported
/// candidates retain the raw line; simplification never changes validity.
fn simplify_supported(
    points: &[[f64; 2]],
    cells: &[[i64; 2]],
    grid: &carto_core::terrain::ProcessingGrid,
    tolerance: f64,
    control: &TerrainReadControl,
) -> Result<Option<Vec<[f64; 2]>>> {
    let mut keep = allocated(points.len())?;
    keep.resize(points.len(), false);
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = allocated(points.len())?;
    stack.push((0, points.len() - 1));
    while let Some((a, b)) = stack.pop() {
        control.check_cancelled()?;
        let start = points[a];
        let end = points[b];
        let delta = [end[0] - start[0], end[1] - start[1]];
        let squared = delta[0] * delta[0] + delta[1] * delta[1];
        let mut far = None;
        let mut distance = tolerance * tolerance;
        for (index, point) in points.iter().enumerate().take(b).skip(a + 1) {
            if index % 4096 == 0 {
                control.check_cancelled()?;
            }
            let fraction = if squared == 0.0 {
                0.0
            } else {
                ((point[0] - start[0]) * delta[0] + (point[1] - start[1]) * delta[1]) / squared
            }
            .clamp(0.0, 1.0);
            let d = (point[0] - start[0] - fraction * delta[0]).powi(2)
                + (point[1] - start[1] - fraction * delta[1]).powi(2);
            if d > distance {
                distance = d;
                far = Some(index);
            }
        }
        if let Some(index) = far {
            keep[index] = true;
            stack.push((index, b));
            stack.push((a, index));
        }
    }
    let mut candidate = allocated(points.len())?;
    for (point, keep) in points.iter().zip(keep) {
        if keep {
            candidate.push(*point);
        }
    }
    if candidate.len() < 2 || (points.first() == points.last() && candidate.len() < 4) {
        return Ok(None);
    }
    let sample = |point: [f64; 2]| {
        [
            (point[0] - grid.origin[0]) / grid.resolution_m - 0.5,
            (grid.origin[1] - point[1]) / grid.resolution_m - 0.5,
        ]
    };
    let capacity = cells
        .len()
        .checked_mul(4)
        .and_then(|n| n.checked_add(16))
        .ok_or_else(|| fail("contour support capacity overflow"))?;
    let mut crossings = allocated(capacity)?;
    for pair in candidate.windows(2) {
        let a = sample(pair[0]);
        let b = sample(pair[1]);
        let delta = [b[0] - a[0], b[1] - a[1]];
        let steps = (delta[0].abs().max(delta[1].abs()) * 4.0).ceil() as usize;
        if steps > cells.len().saturating_mul(8).saturating_add(8) {
            return Ok(None);
        }
        // Exact grid crossing parameters plus interval midpoints cover every
        // traversed open cell. Boundary-aligned ambiguous support retains raw geometry.
        crossings.clear();
        crossings.extend([0.0, 1.0]);
        for axis in 0..2 {
            if delta[axis] == 0.0 {
                continue;
            }
            let low = a[axis].min(b[axis]).ceil() as i64;
            let high = a[axis].max(b[axis]).floor() as i64;
            for boundary in low..=high {
                if boundary % 4096 == 0 {
                    control.check_cancelled()?;
                }
                let t = (boundary as f64 - a[axis]) / delta[axis];
                if t > 0.0 && t < 1.0 {
                    if crossings.len() == capacity {
                        return Err(fail("contour support bound exceeded"));
                    }
                    crossings.push(t);
                }
            }
        }
        crossings.sort_unstable_by(f64::total_cmp);
        crossings.dedup();
        for times in crossings.windows(2) {
            control.check_cancelled()?;
            let t = (times[0] + times[1]) * 0.5;
            let p = [a[0] + t * delta[0], a[1] + t * delta[1]];
            let cell = [p[0].floor() as i64, p[1].floor() as i64];
            if cells.binary_search(&cell).is_err() {
                return Ok(None);
            }
        }
    }
    Ok(Some(candidate))
}

/// Call only on an exported/private package copy, never the live session DB.
pub fn prune_unreferenced_generations(
    db: &Database,
    retained: &std::collections::BTreeSet<String>,
) -> std::result::Result<(), crate::DataError> {
    for table in db.list_tables()? {
        if is_generation_table(&table.name) && !retained.contains(&table.name.to_ascii_lowercase())
        {
            db.execute_batch(&format!("DROP TABLE {}", quote_ident(&table.name)))?;
        }
    }
    Ok(())
}
