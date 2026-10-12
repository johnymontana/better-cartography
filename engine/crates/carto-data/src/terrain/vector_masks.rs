//! Immutable, bounded vector-mask snapshots. No display-style/visibility input.
use super::{Result, invalid, projection};
use crate::{Database, DatabaseReadSnapshot, quote_ident};
use carto_core::terrain::*;
use carto_core::{Crs, LayerId};
use carto_terrain::masks::VectorMaskProvider;
use carto_terrain::{BudgetedTerrainTile, TerrainReadControl, TerrainReadError};
use duckdb::arrow::array::{Array, BinaryArray, Int64Array, UInt64Array};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const MAX_WKB: u64 = 4 * 1024 * 1024;
const MAX_POINTS: usize = 262_144;
const MAX_STAGED: u64 = 512 * 1024 * 1024;
const SCRATCH: u64 = 32 * 1024 * 1024;
const PREPARE_SCRATCH: u64 = 64 * 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorMaskRequest {
    pub layer: LayerId,
    pub table: String,
    pub geometry_column: String,
    pub source_crs: Crs,
    pub filter: Option<String>,
}
/// The staged geometry is immutable, projected once and owns no live DB connection.
pub struct PreparedVectorMask {
    request: VectorMaskRequest,
    grid: ProcessingGrid,
    operation: ResolvedHorizontalOperation,
    fingerprint: [u8; 32],
    file: tempfile::TempPath,
    _metadata: carto_terrain::TerrainMemoryReservation,
    pub features: u64,
    pub staged_bytes: u64,
}
impl PreparedVectorMask {
    pub fn request(&self) -> &VectorMaskRequest {
        &self.request
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
    pub fn operation(&self) -> &ResolvedHorizontalOperation {
        &self.operation
    }
    pub fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
}
fn io(e: impl std::fmt::Display) -> TerrainReadError {
    TerrainReadError::Io(e.to_string())
}
/// Per-worker query cancellation; the thread always joins before the connection
/// or its snapshot transaction can be reused, so cancellation never leaks jobs.
struct QueryCancellation {
    done: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl QueryCancellation {
    fn new(db: &Database, control: &TerrainReadControl) -> Result<Self> {
        let done = Arc::new(AtomicBool::new(false));
        let finish = Arc::clone(&done);
        let control = control.clone();
        let interrupt = db.conn().interrupt_handle();
        let worker = std::thread::Builder::new()
            .name("terrain-mask-query-cancel".into())
            .spawn(move || {
                while !finish.load(Ordering::Acquire) {
                    if control.check_cancelled().is_err() {
                        interrupt.interrupt();
                        break;
                    }
                    std::thread::park_timeout(Duration::from_millis(5));
                }
            })
            .map_err(io)?;
        Ok(Self {
            done,
            worker: Some(worker),
        })
    }
}
impl Drop for QueryCancellation {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}
struct Transaction<'a>(&'a Database);
impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        let _ = self.0.conn().execute_batch("ROLLBACK");
    }
}

/// The caller supplies a dedicated worker connection. All geometries come from
/// one MVCC transaction; failure/cancel drops partial staging and rolls back.
pub fn prepare_vector_mask(
    db: &Database,
    request: VectorMaskRequest,
    grid: ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<PreparedVectorMask> {
    let mut result = prepare_vector_masks(db, vec![request], grid, control)?;
    result
        .masks
        .pop()
        .ok_or_else(|| invalid("missing prepared mask"))
}
/// One snapshot transaction and one aggregate staging bound for all inputs.
pub fn prepare_vector_masks(
    db: &Database,
    requests: Vec<VectorMaskRequest>,
    grid: ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<PreparedVectorMasks> {
    control.check_cancelled()?;
    if requests.len() > 4096 {
        return Err(invalid("too many vector mask dependencies"));
    }
    db.conn().execute_batch("BEGIN TRANSACTION").map_err(io)?;
    let _transaction = Transaction(db);
    prepare_in_transaction(db, requests, grid, control)
}

/// Stage mask inputs in the caller's retained read snapshot. This never begins,
/// commits or rolls back that transaction, so subsequent overlay queries observe
/// the same database generation. The typed owner is checked before and after I/O.
pub fn prepare_vector_masks_in_snapshot(
    snapshot: &DatabaseReadSnapshot,
    requests: Vec<VectorMaskRequest>,
    grid: ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<PreparedVectorMasks> {
    control.check_cancelled()?;
    snapshot.validate().map_err(io)?;
    let masks = prepare_in_transaction(snapshot.database(), requests, grid, control)?;
    snapshot.validate().map_err(io)?;
    Ok(masks)
}

fn prepare_in_transaction(
    db: &Database,
    requests: Vec<VectorMaskRequest>,
    grid: ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<PreparedVectorMasks> {
    control.check_cancelled()?;
    if requests.len() > 4096 {
        return Err(invalid("too many vector mask dependencies"));
    }
    let _cancel = QueryCancellation::new(db, control)?;
    let result = (|| {
        let mut masks = Vec::new();
        masks.try_reserve_exact(requests.len()).map_err(io)?;
        let mut remaining = MAX_STAGED;
        for request in requests {
            let prepared = prepare(db, request, grid.clone(), control, remaining)?;
            remaining -= prepared.staged_bytes;
            masks.push(prepared);
        }
        Ok(PreparedVectorMasks { masks })
    })();
    control.check_cancelled()?;
    result
}
fn prepare(
    db: &Database,
    request: VectorMaskRequest,
    grid: ProcessingGrid,
    control: &TerrainReadControl,
    max_staged: u64,
) -> Result<PreparedVectorMask> {
    grid.validate().map_err(|e| invalid(e.to_string()))?;
    control.check_cancelled()?;
    if request.table.is_empty()
        || request.geometry_column.is_empty()
        || request
            .filter
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 65536)
    {
        return Err(invalid("invalid vector mask table/column/filter"));
    }
    let source = projection::horizontal(&request.source_crs)?;
    let operation = projection::resolve(&grid, &source, control)?;
    let transform = projection::Projection::open(&operation, [0., 1., 0., 0., 0., 1.], control)?;
    // Bounds one WKB plus densified rings/metadata, SQL result and transform
    // scratch. DuckDB's process database budget remains separate from this job.
    let _scratch = control.reserve_bytes(PREPARE_SCRATCH)?;
    let t = quote_ident(&request.table);
    let g = quote_ident(&request.geometry_column);
    let filter = request.filter.as_deref().unwrap_or("true");
    let aoi = source_clip_polygon(&transform, &grid, control)?;
    // Clip in source coordinates before projecting vertices. The inverse outline
    // is padded by one processing cell and refined to 1/32 cell error, so distant
    // features (or distant parts of crossing polygons) never enter the regional
    // operation. Invalid/unsupported relevant source geometry still fails.
    let aoi = format!("ST_GeomFromText('{}')", aoi);
    let selected = format!("({filter}\n) AND {g} IS NOT NULL");
    let sql = format!(
        r#"
WITH selected AS MATERIALIZED (
    SELECT rowid AS id, CASE
        WHEN NOT ST_IsValid({g}) OR ST_GeometryType({g})::VARCHAR NOT IN ('POLYGON','MULTIPOLYGON')
        THEN error('vector mask requires valid polygon/multipolygon features')
        ELSE ST_CollectionExtract(ST_Intersection({g}::GEOMETRY,{aoi}),3) END AS clipped
    FROM {t} WHERE {selected} AND ST_Intersects({g}::GEOMETRY,{aoi})
), encoded AS MATERIALIZED (
    SELECT id, hex(ST_AsWKB(clipped)) AS data FROM selected WHERE NOT ST_IsEmpty(clipped)
), admitted AS MATERIALIZED (
    SELECT id, CASE WHEN length(data) > {max_hex}
        THEN error('vector mask geometry exceeds the 4 MiB per-feature limit')
        ELSE data END AS data FROM encoded
)
SELECT id, (length(data)//2)::UBIGINT AS bytes, part::UBIGINT,
       from_hex(substr(data, part*8192+1, 8192)) AS fragment
FROM admitted, LATERAL range((length(data)+8191)//8192) AS parts(part)
ORDER BY id, part
"#,
        max_hex = MAX_WKB * 2
    );
    db.check_select(&sql).map_err(io)?;
    let mut staged = tempfile::NamedTempFile::new().map_err(io)?;
    let mut hash = Sha256::new();
    hash.update(b"vector-mask-4x4-v1");
    hash.update(serde_json::to_vec(&(&request, &grid, &operation)).map_err(io)?);
    let mut features = 0;
    let mut bytes = 0;
    let mut total_wkb = 0u64;
    let mut current: Option<(i64, u64)> = None;
    let mut wkb = Vec::new();
    let mut statement = db.conn().prepare(&sql).map_err(io)?;
    // The high-level Arrow iterator panics on a late fetch error. Initialize the
    // stream, drop that adapter, and use its public fallible step API instead.
    drop(statement.stream_arrow([]).map_err(io)?);
    while let Some(batch) = statement.step().map_err(io)? {
        control.check_cancelled()?;
        let ids = batch
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .ok_or_else(|| invalid("invalid vector-mask identifier batch"))?;
        let lengths = batch
            .column(1)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .ok_or_else(|| invalid("invalid vector-mask length batch"))?;
        let parts = batch
            .column(2)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .ok_or_else(|| invalid("invalid vector-mask fragment batch"))?;
        let fragments = batch
            .column(3)
            .as_any()
            .downcast_ref::<BinaryArray>()
            .ok_or_else(|| invalid("invalid vector-mask WKB batch"))?;
        for row in 0..batch.len() {
            control.check_cancelled()?;
            if [
                ids.is_null(row),
                lengths.is_null(row),
                parts.is_null(row),
                fragments.is_null(row),
            ]
            .into_iter()
            .any(|v| v)
            {
                return Err(invalid("null vector-mask stream value"));
            }
            let (id, length, part) = (ids.value(row), lengths.value(row), parts.value(row));
            let fragment = fragments.value(row);
            if length == 0 || length > MAX_WKB || fragment.len() > 4096 {
                return Err(invalid("vector-mask stream exceeded its fragment limit"));
            }
            if current.is_none() {
                if part != 0 {
                    return Err(invalid("missing first vector-mask fragment"));
                }
                total_wkb = total_wkb
                    .checked_add(length)
                    .filter(|v| *v <= MAX_STAGED)
                    .ok_or_else(|| invalid("selected mask geometry exceeds 512 MiB"))?;
                wkb.try_reserve_exact(length as usize).map_err(io)?;
                current = Some((id, length));
            }
            if current != Some((id, length))
                || part * 4096 != wkb.len() as u64
                || wkb.len() as u64 + fragment.len() as u64 > length
            {
                return Err(invalid("noncontiguous vector-mask stream"));
            }
            wkb.extend_from_slice(fragment);
            if wkb.len() as u64 == length {
                hash.update(id.to_le_bytes());
                hash.update(length.to_le_bytes());
                hash.update(&wkb);
                for polygon in decode_projected(&wkb, &transform, &grid, control)? {
                    write_polygon(
                        staged.as_file_mut(),
                        &polygon,
                        &mut bytes,
                        max_staged,
                        control,
                    )?;
                }
                features += 1;
                current = None;
                wkb.clear();
            }
        }
    }
    if current.is_some() {
        return Err(invalid("incomplete vector-mask stream"));
    }
    control.check_cancelled()?;
    staged.as_file_mut().flush().map_err(io)?;
    let metadata_bytes = serde_json::to_vec(&(&request, &grid, &operation))
        .map_err(io)?
        .len() as u64;
    let metadata = control.reserve_bytes(
        metadata_bytes
            .checked_mul(2)
            .and_then(|n| n.checked_add(4096))
            .ok_or_else(|| invalid("mask metadata size overflow"))?,
    )?;
    Ok(PreparedVectorMask {
        request,
        grid,
        operation,
        fingerprint: hash.finalize().into(),
        file: staged.into_temp_path(),
        _metadata: metadata,
        features,
        staged_bytes: bytes,
    })
}

/// A one-cell padded inverse outline. Checking source-chord mid/quarterpoints
/// in processing metres bounds its deviation relative to the actual numeric grid.
/// A discontinuous/ambiguous operation fails explicitly rather than dropping land.
fn source_clip_polygon(
    t: &projection::Projection,
    g: &ProcessingGrid,
    c: &TerrainReadControl,
) -> Result<String> {
    let bounds = g.extent().map_err(|e| invalid(e.to_string()))?;
    let r = g.resolution_m;
    let corners = [
        [bounds.min_x - r, bounds.max_y + r],
        [bounds.max_x + r, bounds.max_y + r],
        [bounds.max_x + r, bounds.min_y - r],
        [bounds.min_x - r, bounds.min_y - r],
    ];
    let mut ring = Vec::new();
    ring.try_reserve_exact(5).map_err(io)?;
    ring.push(t.processing_to_source(corners[0])?);
    #[allow(clippy::too_many_arguments)] // Explicit endpoint pairs keep recursive subdivisions reproducible.
    fn outline(
        a: [f64; 2],
        b: [f64; 2],
        pa: [f64; 2],
        pb: [f64; 2],
        depth: u8,
        t: &projection::Projection,
        r: f64,
        c: &TerrainReadControl,
        ring: &mut Vec<[f64; 2]>,
    ) -> Result<()> {
        c.check_cancelled()?;
        let mut error = 0.0f64;
        for f in [0.25, 0.5, 0.75] {
            let linear = [pa[0] * (1. - f) + pb[0] * f, pa[1] * (1. - f) + pb[1] * f];
            let actual = t.source_to_processing(linear)?;
            error = error.max(
                (actual[0] - (a[0] * (1. - f) + b[0] * f))
                    .hypot(actual[1] - (a[1] * (1. - f) + b[1] * f))
                    / r,
            );
        }
        if error > 0.03125 {
            if depth >= 16 {
                return Err(invalid(
                    "mask source AOI crosses an ambiguous projection domain",
                ));
            }
            let mid = [a[0] * 0.5 + b[0] * 0.5, a[1] * 0.5 + b[1] * 0.5];
            let mapped = t.processing_to_source(mid)?;
            outline(a, mid, pa, mapped, depth + 1, t, r, c, ring)?;
            outline(mid, b, mapped, pb, depth + 1, t, r, c, ring)
        } else {
            if ring.len() >= 65536 {
                return Err(invalid("mask source AOI exceeds outline limit"));
            }
            ring.try_reserve(1).map_err(io)?;
            ring.push(pb);
            Ok(())
        }
    }
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        outline(
            a,
            b,
            t.processing_to_source(a)?,
            t.processing_to_source(b)?,
            0,
            t,
            r,
            c,
            &mut ring,
        )?;
    }
    use std::fmt::Write as _;
    let mut text = String::new();
    text.try_reserve(ring.len().saturating_mul(48))
        .map_err(io)?;
    text.push_str("POLYGON((");
    for (i, p) in ring.iter().enumerate() {
        if i > 0 {
            text.push(',');
        }
        write!(&mut text, "{} {}", p[0], p[1]).map_err(io)?;
    }
    text.push_str("))");
    Ok(text)
}

// Compact private staging format: polygon ring count, each ring point count and
// little-endian processing-pixel-corner coordinates. No JSON allocation amplification.
type Ring = Vec<[f64; 2]>;
type Polygon = Vec<Ring>;
fn write_polygon(
    file: &mut File,
    polygon: &Polygon,
    bytes: &mut u64,
    max_staged: u64,
    control: &TerrainReadControl,
) -> Result<()> {
    let n = polygon
        .iter()
        .try_fold(4u64, |n, r| n.checked_add(4 + r.len() as u64 * 16))
        .ok_or_else(|| invalid("mask staging size overflow"))?;
    *bytes = bytes
        .checked_add(n)
        .filter(|n| *n <= max_staged)
        .ok_or_else(|| invalid("mask snapshot exceeds 512 MiB staging limit"))?;
    file.write_all(&(polygon.len() as u32).to_le_bytes())
        .map_err(io)?;
    for ring in polygon {
        file.write_all(&(ring.len() as u32).to_le_bytes())
            .map_err(io)?;
        for (i, p) in ring.iter().enumerate() {
            if i.is_multiple_of(1024) {
                control.check_cancelled()?;
            }
            for v in p {
                file.write_all(&v.to_le_bytes()).map_err(io)?;
            }
        }
    }
    Ok(())
}
struct Wkb<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl Wkb<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let end = self
            .at
            .checked_add(N)
            .filter(|n| *n <= self.bytes.len())
            .ok_or_else(|| invalid("truncated mask geometry"))?;
        let v = self.bytes[self.at..end]
            .try_into()
            .map_err(|_| invalid("invalid mask geometry"))?;
        self.at = end;
        Ok(v)
    }
    fn u32(&mut self, little: bool) -> Result<u32> {
        let b = self.take()?;
        Ok(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }
    fn f64(&mut self, little: bool) -> Result<f64> {
        let b = self.take()?;
        let v = if little {
            f64::from_le_bytes(b)
        } else {
            f64::from_be_bytes(b)
        };
        if !v.is_finite() {
            return Err(invalid("mask geometry has nonfinite coordinates"));
        }
        Ok(v)
    }
}
fn decode_projected(
    wkb: &[u8],
    transform: &projection::Projection,
    grid: &ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<Vec<Polygon>> {
    let mut reader = Wkb { bytes: wkb, at: 0 };
    let mut output = Vec::new();
    let mut points = 0;
    read_geometry(
        &mut reader,
        transform,
        grid,
        control,
        &mut output,
        &mut points,
        false,
    )?;
    if reader.at != wkb.len() {
        return Err(invalid("trailing bytes in mask geometry"));
    }
    Ok(output)
}
fn mapped(
    p: [f64; 2],
    transform: &projection::Projection,
    grid: &ProcessingGrid,
) -> Result<[f64; 2]> {
    let p = transform.source_to_processing(p)?;
    let pixel = [
        (p[0] - grid.origin[0]) / grid.resolution_m,
        (grid.origin[1] - p[1]) / grid.resolution_m,
    ];
    if pixel
        .iter()
        .any(|v| !v.is_finite() || v.abs() > ((1u64 << 52) - 1) as f64)
    {
        return Err(invalid(
            "vector mask coordinates exceed stable processing-grid addresses",
        ));
    }
    Ok(pixel)
}
fn push_point(ring: &mut Ring, p: [f64; 2], points: &mut usize) -> Result<()> {
    if *points >= MAX_POINTS {
        return Err(invalid("densified mask geometry exceeds 262144 vertices"));
    }
    ring.try_reserve(1).map_err(io)?;
    ring.push(p);
    *points += 1;
    Ok(())
}
#[allow(clippy::too_many_arguments)] // Explicit source/projected endpoints avoid recomputing shared vertices.
fn edge(
    a: [f64; 2],
    b: [f64; 2],
    pa: [f64; 2],
    pb: [f64; 2],
    depth: u8,
    ring: &mut Ring,
    points: &mut usize,
    t: &projection::Projection,
    g: &ProcessingGrid,
    c: &TerrainReadControl,
) -> Result<()> {
    c.check_cancelled()?;
    let middle = [a[0] * 0.5 + b[0] * 0.5, a[1] * 0.5 + b[1] * 0.5];
    let pm = mapped(middle, t, g)?;
    let error = (pm[0] - (pa[0] * 0.5 + pb[0] * 0.5)).hypot(pm[1] - (pa[1] * 0.5 + pb[1] * 0.5));
    // Quarter samples avoid a midpoint-only false flat curve.
    let q1 = mapped([a[0] * 0.75 + b[0] * 0.25, a[1] * 0.75 + b[1] * 0.25], t, g)?;
    let q3 = mapped([a[0] * 0.25 + b[0] * 0.75, a[1] * 0.25 + b[1] * 0.75], t, g)?;
    let error = error
        .max((q1[0] - (pa[0] * 0.75 + pb[0] * 0.25)).hypot(q1[1] - (pa[1] * 0.75 + pb[1] * 0.25)))
        .max((q3[0] - (pa[0] * 0.25 + pb[0] * 0.75)).hypot(q3[1] - (pa[1] * 0.25 + pb[1] * 0.75)));
    if error > 0.03125 {
        if depth >= 16 {
            return Err(invalid(
                "vector mask transform curvature exceeds densification limit",
            ));
        }
        edge(a, middle, pa, pm, depth + 1, ring, points, t, g, c)?;
        edge(middle, b, pm, pb, depth + 1, ring, points, t, g, c)
    } else {
        push_point(ring, pb, points)
    }
}
fn read_geometry(
    r: &mut Wkb<'_>,
    t: &projection::Projection,
    g: &ProcessingGrid,
    c: &TerrainReadControl,
    out: &mut Vec<Polygon>,
    points: &mut usize,
    child: bool,
) -> Result<()> {
    c.check_cancelled()?;
    let little = match r.take::<1>()?[0] {
        0 => false,
        1 => true,
        _ => return Err(invalid("invalid WKB byte order")),
    };
    let kind = r.u32(little)?;
    if kind == 6 && !child {
        let count = r.u32(little)?;
        if count as usize > MAX_POINTS {
            return Err(invalid("too many mask polygons"));
        }
        for _ in 0..count {
            read_geometry(r, t, g, c, out, points, true)?;
        }
        return Ok(());
    }
    if kind != 3 {
        return Err(invalid(
            "mask coverage requires 2D polygon/multipolygon geometry",
        ));
    }
    let rings = r.u32(little)?;
    if rings as usize > MAX_POINTS {
        return Err(invalid("too many mask rings"));
    }
    let mut polygon = Vec::new();
    for _ in 0..rings {
        let count = r.u32(little)?;
        if count < 4 || count as usize > MAX_POINTS {
            return Err(invalid("invalid mask ring length"));
        }
        let mut ring = Vec::new();
        let first = [r.f64(little)?, r.f64(little)?];
        let first_p = mapped(first, t, g)?;
        push_point(&mut ring, first_p, points)?;
        let (mut previous, mut pp) = (first, first_p);
        for _ in 1..count {
            let p = [r.f64(little)?, r.f64(little)?];
            let mapped = mapped(p, t, g)?;
            edge(previous, p, pp, mapped, 0, &mut ring, points, t, g, c)?;
            previous = p;
            pp = mapped;
        }
        if previous != first {
            return Err(invalid("unclosed mask polygon ring"));
        }
        polygon.try_reserve(1).map_err(io)?;
        polygon.push(ring);
    }
    out.try_reserve(1).map_err(io)?;
    out.push(polygon);
    Ok(())
}

fn u32_file(file: &mut File) -> Result<u32> {
    let mut bytes = [0; 4];
    file.read_exact(&mut bytes).map_err(io)?;
    Ok(u32::from_le_bytes(bytes))
}
fn read_polygon(file: &mut File, control: &TerrainReadControl) -> Result<Option<Polygon>> {
    let mut first = [0; 1];
    if file.read(&mut first).map_err(io)? == 0 {
        return Ok(None);
    }
    let mut tail = [0; 3];
    file.read_exact(&mut tail).map_err(io)?;
    let rings = u32::from_le_bytes([first[0], tail[0], tail[1], tail[2]]) as usize;
    if rings > MAX_POINTS {
        return Err(invalid("invalid staged polygon ring count"));
    }
    let mut polygon = Vec::new();
    polygon.try_reserve_exact(rings).map_err(io)?;
    let mut points = 0;
    for _ in 0..rings {
        let count = u32_file(file)? as usize;
        points += count;
        if count < 4 || points > MAX_POINTS {
            return Err(invalid("invalid staged polygon vertex count"));
        }
        let mut ring = Vec::new();
        ring.try_reserve_exact(count).map_err(io)?;
        for i in 0..count {
            if i.is_multiple_of(1024) {
                control.check_cancelled()?;
            }
            let mut bytes = [0; 8];
            file.read_exact(&mut bytes).map_err(io)?;
            let x = f64::from_le_bytes(bytes);
            file.read_exact(&mut bytes).map_err(io)?;
            let y = f64::from_le_bytes(bytes);
            if !x.is_finite() || !y.is_finite() {
                return Err(invalid("nonfinite staged mask vertex"));
            }
            ring.push([x, y]);
        }
        polygon.push(ring);
    }
    Ok(Some(polygon))
}
/// Half-open ray crossings. Shared edges use exactly the same absolute samples;
/// clockwise/counterclockwise rings have identical membership.
fn ring_contains(ring: &Ring, p: [f64; 2], control: &TerrainReadControl) -> Result<bool> {
    let mut inside = false;
    for (i, edge) in ring.windows(2).enumerate() {
        if i.is_multiple_of(1024) {
            control.check_cancelled()?;
        }
        let (a, b) = (edge[0], edge[1]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    Ok(inside)
}
fn contains(polygon: &Polygon, p: [f64; 2], control: &TerrainReadControl) -> Result<bool> {
    let Some(exterior) = polygon.first() else {
        return Ok(false);
    };
    if !ring_contains(exterior, p, control)? {
        return Ok(false);
    }
    for hole in polygon.iter().skip(1) {
        if ring_contains(hole, p, control)? {
            return Ok(false);
        }
    }
    Ok(true)
}
impl PreparedVectorMask {
    pub fn read_window(
        &self,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        control.check_cancelled()?;
        let count = window
            .checked_cells()
            .ok_or_else(|| invalid("invalid vector mask window"))?;
        if window.x < 0
            || window.y < 0
            || window.x as u64 + window.width as u64 > self.grid.width
            || window.y as u64 + window.height as u64 > self.grid.height
        {
            return Err(invalid("vector mask window lies outside processing grid"));
        }
        let memory = control.reserve_bytes(count as u64 * 6)?;
        let _bits = control.reserve_bytes(count as u64 * 2)?;
        let _scratch = control.reserve_bytes(SCRATCH)?;
        let mut coverage = Vec::new();
        coverage.try_reserve_exact(count).map_err(io)?;
        coverage.resize(count, 0u16);
        let mut file = File::open(&self.file).map_err(io)?;
        file.seek(SeekFrom::Start(0)).map_err(io)?;
        while let Some(polygon) = read_polygon(&mut file, control)? {
            control.check_cancelled()?;
            let bounds = polygon.iter().flatten().fold(
                [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ],
                |b, p| {
                    [
                        b[0].min(p[0]),
                        b[1].min(p[1]),
                        b[2].max(p[0]),
                        b[3].max(p[1]),
                    ]
                },
            );
            let left = (bounds[0].floor() as i64).max(window.x);
            let top = (bounds[1].floor() as i64).max(window.y);
            let right = (bounds[2].ceil() as i64).min(window.x + i64::from(window.width));
            let bottom = (bounds[3].ceil() as i64).min(window.y + i64::from(window.height));
            for y in top..bottom {
                control.check_cancelled()?;
                for x in left..right {
                    let i = ((y - window.y) * i64::from(window.width) + x - window.x) as usize;
                    if coverage[i] == u16::MAX {
                        continue;
                    }
                    for sy in 0..4 {
                        for sx in 0..4 {
                            let bit = 1u16 << (sy * 4 + sx);
                            if coverage[i] & bit == 0
                                && contains(
                                    &polygon,
                                    [
                                        x as f64 + (sx as f64 + 0.5) / 4.,
                                        y as f64 + (sy as f64 + 0.5) / 4.,
                                    ],
                                    control,
                                )?
                            {
                                coverage[i] |= bit;
                            }
                        }
                    }
                }
            }
        }
        control.check_cancelled()?;
        let mut values = Vec::new();
        values.try_reserve_exact(count).map_err(io)?;
        values.extend(coverage.into_iter().map(|v| v.count_ones() as f32 / 16.));
        let mut valid = Vec::new();
        valid.try_reserve_exact(count).map_err(io)?;
        valid.resize(count, true);
        let mut filled = Vec::new();
        filled.try_reserve_exact(count).map_err(io)?;
        filled.resize(count, false);
        BudgetedTerrainTile::new(
            TerrainTile {
                window,
                values: TerrainValues::Mask(values),
                valid,
                filled,
            },
            memory,
        )
    }
}
/// One immutable snapshot per distinct (layer, filter); sharing layers through
/// different filters remains explicit and never aliases cached masks.
#[derive(Default)]
pub struct PreparedVectorMasks {
    pub masks: Vec<PreparedVectorMask>,
}
impl VectorMaskProvider for PreparedVectorMasks {
    fn validate_grid(&self, grid: &ProcessingGrid) -> Result<()> {
        if self.masks.iter().any(|m| &m.grid != grid) {
            Err(invalid(
                "prepared vector mask grid differs from compiled plan",
            ))
        } else {
            Ok(())
        }
    }
    fn revision(&self, layer: LayerId, filter: Option<&str>) -> Option<[u8; 32]> {
        self.masks
            .iter()
            .find(|m| m.request.layer == layer && m.request.filter.as_deref() == filter)
            .map(|m| m.fingerprint)
    }
    fn read(
        &mut self,
        layer: LayerId,
        filter: Option<&str>,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        self.masks
            .iter()
            .find(|m| m.request.layer == layer && m.request.filter.as_deref() == filter)
            .ok_or_else(|| {
                invalid(format!(
                    "mask references unavailable layer {layer:?}; restore or select its source"
                ))
            })?
            .read_window(window, control)
    }
}
