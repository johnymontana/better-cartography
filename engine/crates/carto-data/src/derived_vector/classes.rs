//! Physical Horn class polygons, sharing immutable generation publication with
//! contours. Classification and topology finish for the entire AOI before IDs.
use super::*;
use crate::class_spool::{ClassPolygon, ClassSpool, SpoolLimits};
use carto_core::terrain::ProcessingGrid;
use carto_terrain::classes::emit_classes;

#[derive(Debug, Clone, Copy)]
pub struct ClassLimits {
    pub tile_size: u32,
    pub max_cells: u64,
    pub max_edges: u64,
    pub max_points_per_feature: usize,
    pub max_rings_per_feature: usize,
    pub max_spool_bytes: u64,
    pub max_output_bytes: u64,
}
impl Default for ClassLimits {
    fn default() -> Self {
        let spool = SpoolLimits::default();
        Self {
            tile_size: 256,
            max_cells: spool.max_cells,
            max_edges: spool.max_edges,
            max_points_per_feature: spool.max_points,
            max_rings_per_feature: spool.max_rings,
            max_spool_bytes: spool.max_disk_bytes,
            max_output_bytes: 1024 * 1024 * 1024,
        }
    }
}

pub fn class_fingerprint(
    input: &DerivedTerrainInput,
    aoi: GridWindow,
    settings: &ClassSettings,
) -> Result<String> {
    generation_fingerprint(input, aoi, "horn_class_polygons_v1", settings)
}

/// All native/provider work and SQL staging happen off the Session lock. The
/// result uses exactly the same transaction and publication lease as contours.
///
/// Once `control` is cancelled the call returns [`TerrainReadError::Cancelled`],
/// also when the cancel interrupted a DuckDB statement.
#[allow(clippy::too_many_arguments)] // Frozen inputs, native worker and explicit resource limits are independent.
pub fn prepare_classes(
    db: Database,
    table: String,
    input: DerivedTerrainInput,
    aoi: GridWindow,
    settings: ClassSettings,
    provider: &mut dyn ElevationProvider,
    control: &TerrainReadControl,
    limits: ClassLimits,
) -> Result<PreparedDerivedVector> {
    let result = generate_classes(db, table, input, aoi, settings, provider, control, limits);
    if result.is_err() {
        control.check_cancelled()?;
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn generate_classes(
    db: Database,
    table: String,
    input: DerivedTerrainInput,
    aoi: GridWindow,
    settings: ClassSettings,
    provider: &mut dyn ElevationProvider,
    control: &TerrainReadControl,
    limits: ClassLimits,
) -> Result<PreparedDerivedVector> {
    control.check_cancelled()?;
    input.validate().map_err(fail)?;
    validate_class_aoi(&input.grid, aoi).map_err(fail)?;
    settings.validate().map_err(fail)?;
    validate_generation_table(&table)?;
    if provider.grid() != &input.grid {
        return Err(fail("class provider grid differs from frozen input"));
    }
    if limits.tile_size == 0 || limits.tile_size > 1024 || limits.max_output_bytes == 0 {
        return Err(fail("invalid class polygon work limits"));
    }
    let mut spool = ClassSpool::new(
        aoi.width,
        aoi.height,
        SpoolLimits {
            max_cells: limits.max_cells,
            max_edges: limits.max_edges,
            max_points: limits.max_points_per_feature,
            max_rings: limits.max_rings_per_feature,
            max_disk_bytes: limits.max_spool_bytes,
        },
        control,
    )?;
    let fingerprint = class_fingerprint(&input, aoi, &settings)?;
    let descriptor = DerivedTerrainVector {
        version: 1,
        input,
        aoi,
        product: DerivedTerrainProduct::ClassPolygons(settings.clone()),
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
    // Re-arming: a cancel before any statement's setup still interrupts it (#529).
    let _cancel = crate::interrupt_guard::InterruptGuard::new(
        prepared.db.conn(),
        control.cancellation_token().clone(),
        "derived-query-cancellation",
    )
    .map_err(sql)?;
    for y in (0..aoi.height).step_by(limits.tile_size as usize) {
        for x in (0..aoi.width).step_by(limits.tile_size as usize) {
            control.check_cancelled()?;
            let owned = GridWindow {
                x: aoi.x + i64::from(x),
                y: aoi.y + i64::from(y),
                width: limits.tile_size.min(aoi.width - x),
                height: limits.tile_size.min(aoi.height - y),
            };
            let samples = provider.read(
                GridWindow {
                    x: owned.x - 1,
                    y: owned.y - 1,
                    width: owned.width + 2,
                    height: owned.height + 2,
                },
                control,
            )?;
            emit_classes(
                &prepared.descriptor.input.grid,
                &samples,
                owned,
                &settings,
                control,
                |x, y, class| spool.set((x - aoi.x) as u32, (y - aoi.y) as u32, class),
            )?;
        }
    }
    let raw = format!("{}_raw", prepared.table);
    let rawq = quote_ident(&raw);
    prepared.db.conn().execute_batch(&format!("CREATE TABLE {rawq} (feature_key VARCHAR PRIMARY KEY, geometry_signature VARCHAR, class_id INTEGER, class_kind VARCHAR, class_label VARCHAR, lower_deg DOUBLE, upper_deg DOUBLE, wraps BOOLEAN, cell_count BIGINT, area_m2 DOUBLE, wkb BLOB)")).map_err(sql)?;
    let mut insert = prepared
        .db
        .conn()
        .prepare(&format!(
            "INSERT INTO {rawq} VALUES (?,?,?,?,?,?,?,?,?,?,?)"
        ))
        .map_err(sql)?;
    let mut bytes = 0_u64;
    spool.finish(|polygon| {
        control.check_cancelled()?;
        let definition = settings.definition(polygon.class).map_err(fail)?;
        let wkb = polygon_wkb(polygon, &prepared.descriptor.input.grid, aoi, control)?;
        bytes = bytes.checked_add(wkb.len() as u64 + 512)
            .ok_or_else(|| fail("class polygon output size overflow"))?;
        if bytes > limits.max_output_bytes {
            return Err(fail("class polygon output exceeds its configured limit"));
        }
        let (valid, area): (bool, f64) = prepared.db.conn().query_row(
            "SELECT ST_IsValid(g), ST_Area(g) FROM (SELECT ST_GeomFromWKB(?) AS g)",
            [&wkb], |row| Ok((row.get(0)?, row.get(1)?))).map_err(sql)?;
        let resolution = prepared.descriptor.input.grid.resolution_m;
        let expected_area = polygon.cell_count as f64 * resolution * resolution;
        // Integer topology already proved exact coverage. This final native
        // gate catches floating-coordinate collapse/invalidity on publication.
        if !valid || !area.is_finite() || area <= 0. || !expected_area.is_finite() {
            return Err(fail("class polygon cannot be represented as valid native geometry at this grid origin/resolution"));
        }
        let mut key = Sha256::new();
        key.update(b"class-polygon-feature-v1");
        key.update(polygon.class.to_le_bytes());
        key.update(&wkb);
        let feature_key = format!("{:x}", key.finalize());
        let signature = format!("{:x}", Sha256::digest(&wkb));
        insert.execute(duckdb::params![feature_key, signature, i32::from(polygon.class),
            definition.kind, definition.label, definition.lower_deg, definition.upper_deg,
            definition.wraps, polygon.cell_count as i64, expected_area, wkb]).map_err(sql)?;
        Ok(())
    })?;
    drop(insert);
    control.check_cancelled()?;
    let target = quote_ident(&prepared.table);
    prepared.db.conn().execute_batch(&format!("CREATE TABLE {target} (rowid BIGINT PRIMARY KEY, feature_key VARCHAR UNIQUE, geometry_signature VARCHAR, class_id INTEGER, class_kind VARCHAR, class_label VARCHAR, lower_deg DOUBLE, upper_deg DOUBLE, wraps BOOLEAN, cell_count BIGINT, area_m2 DOUBLE, geom GEOMETRY({crs})); INSERT INTO {target} SELECT row_number() OVER (ORDER BY feature_key)-1,feature_key,geometry_signature,class_id,class_kind,class_label,lower_deg,upper_deg,wraps,cell_count,area_m2,ST_GeomFromWKB(wkb) FROM {rawq} ORDER BY feature_key; DROP TABLE {rawq}; CREATE INDEX {index} ON {target} USING RTREE(geom);",crs=quote_literal(&prepared.descriptor.input.grid.crs.to_auth_string()),index=quote_ident(&format!("{}_rtree",prepared.table)))).map_err(sql)?;
    let mut hash = Sha256::new();
    hash.update(b"class-polygon-content-v1");
    let mut statement = prepared.db.conn().prepare(&format!("SELECT rowid,feature_key,geometry_signature,class_id,class_kind,class_label,lower_deg,upper_deg,wraps,cell_count,area_m2 FROM {target} ORDER BY rowid")).map_err(sql)?;
    let mut rows = statement.query([]).map_err(sql)?;
    while let Some(row) = rows.next().map_err(sql)? {
        control.check_cancelled()?;
        let rowid: i64 = row.get(0).map_err(sql)?;
        if rowid != prepared.descriptor.feature_count as i64 {
            return Err(fail(
                "class feature IDs differ from the prepared deterministic order",
            ));
        }
        hash.update(rowid.to_le_bytes());
        for column in [1, 2, 4, 5] {
            let text: String = row.get(column).map_err(sql)?;
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
        hash.update(row.get::<_, i32>(3).map_err(sql)?.to_le_bytes());
        for column in [6, 7] {
            let value: Option<f64> = row.get(column).map_err(sql)?;
            hash.update([u8::from(value.is_some())]);
            if let Some(value) = value {
                hash.update(value.to_bits().to_le_bytes());
            }
        }
        hash.update([u8::from(row.get::<_, bool>(8).map_err(sql)?)]);
        hash.update(row.get::<_, i64>(9).map_err(sql)?.to_le_bytes());
        hash.update(row.get::<_, f64>(10).map_err(sql)?.to_bits().to_le_bytes());
        prepared.descriptor.feature_count += 1;
    }
    drop(rows);
    drop(statement);
    prepared.descriptor.content_revision = format!("{:x}", hash.finalize());
    prepared.descriptor.validate().map_err(fail)?;
    control.check_cancelled()?;
    Ok(prepared)
}

fn polygon_wkb(
    polygon: &ClassPolygon,
    grid: &ProcessingGrid,
    aoi: GridWindow,
    control: &TerrainReadControl,
) -> Result<Vec<u8>> {
    let capacity = polygon
        .rings
        .iter()
        .try_fold(9_usize, |total, ring| {
            total
                .checked_add(4)?
                .checked_add(ring.len().checked_add(1)?.checked_mul(16)?)
        })
        .ok_or_else(|| fail("class WKB size overflow"))?;
    let mut bytes = allocated(capacity)?;
    bytes.push(1);
    bytes.extend_from_slice(&3_u32.to_le_bytes());
    bytes.extend_from_slice(&(polygon.rings.len() as u32).to_le_bytes());
    for ring in &polygon.rings {
        bytes.extend_from_slice(&((ring.len() + 1) as u32).to_le_bytes());
        let mut previous = None;
        for (i, point) in ring.iter().chain(ring.first()).enumerate() {
            if i.is_multiple_of(4096) {
                control.check_cancelled()?;
            }
            let x = aoi
                .x
                .checked_add(point[0])
                .ok_or_else(|| fail("class corner overflow"))?;
            let y = aoi
                .y
                .checked_add(point[1])
                .ok_or_else(|| fail("class corner overflow"))?;
            let world = [
                grid.origin[0] + x as f64 * grid.resolution_m,
                grid.origin[1] - y as f64 * grid.resolution_m,
            ];
            if !world.iter().all(|v| v.is_finite()) || previous == Some(world) {
                return Err(fail(
                    "class corners collapse at this grid origin/resolution",
                ));
            }
            previous = Some(world);
            for value in world {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
    }
    Ok(bytes)
}
