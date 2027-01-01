//! Source footprints from a USGS S1M tile's GeoPackage. Read only the
//! embedded feature tables. Links are never opened, indexed or copied.
use crate::DataError;
use gdal::vector::{Feature, Geometry, LayerAccess};
use gdal::{Dataset, DatasetOptions, DriverManager, GdalOpenFlags};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_PIXELS: usize = 4 * 1024 * 1024;
const MAX_POLYGONS: usize = 1024;
const MAX_RECTS: usize = 16_384;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Evidence {
    Lidar,
    Backfill,
    Interpolation,
    Blend,
    BackfillBlend,
    Unknown,
}

/// A compact, lossless mask on the requested metre grid, including holes.
pub struct Footprint {
    pub evidence: Evidence,
    pub primary: Option<String>,
    pub secondary: Option<String>,
    pub resolution: Option<f64>,
    pub level: Option<f64>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub rectangles: Vec<[i32; 4]>,
}

fn invalid() -> DataError {
    DataError::Other("No verifiable S1M source footprints for this window".into())
}

fn text(f: &Feature<'_>, key: &str) -> Option<String> {
    f.field_as_string(f.field_index(key).ok()?)
        .ok()?
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'_' | b'.' | b' ' | b'-' | b'/' | b'(' | b')')
                })
        })
}

fn number(f: &Feature<'_>, key: &str) -> Option<f64> {
    f.field_as_double(f.field_index(key).ok()?)
        .ok()?
        .filter(|v| v.is_finite() && *v >= 0.0 && *v < 100_000.0)
}

fn attributes(layer: &str, f: &Feature<'_>) -> (i32, Footprint) {
    let primary = text(f, "workunit_name");
    let secondary = text(f, "secondary_workunit_name");
    let resolution = number(f, "source_resolution_meters").filter(|n| *n > 0.);
    let rank = number(f, "priority_rank")
        .filter(|v| *v >= 1. && v.fract() == 0.)
        .map_or(i32::MAX, |v| v as i32);
    let source = text(f, "data_type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let blend = text(f, "blend_type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let evidence = match layer {
        // USGS uses a slope-weighted transition into a coarser fill.
        // Distinguish this from cells sourced entirely from that fill.
        "s1m_blending_area_statistics" if blend == "backfill blend" => Evidence::BackfillBlend,
        "s1m_blending_area_statistics" => Evidence::Blend,
        "s1m_backfill" | "s1m_backfill_areas" => Evidence::Backfill,
        "s1m_void_interpolation" | "s1m_interpolated_voids" | "s1m_void_fill" => {
            Evidence::Interpolation
        }
        "s1m_source_inputs" if source.contains("backfill") || source.contains("arc-second") => {
            Evidence::Backfill
        }
        "s1m_source_inputs" if source.contains("interpolat") => Evidence::Interpolation,
        "s1m_source_inputs"
            if matches!(
                source.as_str(),
                "lidar" | "linear-mode lidar" | "topographic lidar"
            ) && primary.is_some()
                && resolution.is_some()
                && rank != i32::MAX =>
        {
            Evidence::Lidar
        }
        _ => Evidence::Unknown,
    };
    (
        rank,
        Footprint {
            evidence,
            primary,
            secondary,
            resolution,
            level: number(f, "quality_level"),
            start: text(f, "collect_start"),
            end: text(f, "collect_end"),
            rectangles: Vec::new(),
        },
    )
}

/// Rasterize by pixel centre. Apply the highest priority (lowest source
/// rank) last, then fill, blend and unknown regions over the source areas.
/// A read failure or unsupported shape invalidates the evidence, never DEM
/// heights. The caller presents unknown quality rather than inferring it.
pub fn footprints(mut bytes: Vec<u8>, window: [i32; 4]) -> Result<Vec<Footprint>, DataError> {
    if !(100..=2 * 1024 * 1024).contains(&bytes.len())
        || !bytes.starts_with(b"SQLite format 3\0")
        || &bytes[68..72] != b"GPKG"
    {
        return Err(invalid());
    }
    let [w, s, e, n] = window;
    let width = usize::try_from(i64::from(e) - i64::from(w)).map_err(|_| invalid())?;
    let height = usize::try_from(i64::from(n) - i64::from(s)).map_err(|_| invalid())?;
    if width == 0 || height == 0 || width > 10_000 || height > 10_000 || width * height > MAX_PIXELS
    {
        return Err(invalid());
    }
    static ID: AtomicU64 = AtomicU64::new(0);
    let path = format!(
        "/vsimem/carto-s1m-{}-{}.gpkg",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    );
    let _guard = gdal::vsi::create_mem_file_from_ref(&path, &mut bytes)?;
    let ds = Dataset::open_ex(
        &path,
        DatasetOptions {
            open_flags: GdalOpenFlags::GDAL_OF_VECTOR | GdalOpenFlags::GDAL_OF_READONLY,
            allowed_drivers: Some(&["GPKG"]),
            open_options: Some(&["IMMUTABLE=YES"]),
            ..Default::default()
        },
    )?;
    if !(1..=8).contains(&ds.layer_count()) {
        return Err(invalid());
    }
    let mut shapes = Vec::<(i32, Footprint, Geometry)>::new();
    for i in 0..ds.layer_count() {
        let mut layer = ds.layer(i)?;
        let name = layer.name();
        if !name.starts_with("s1m_")
            || layer.spatial_ref().ok_or_else(invalid)?.auth_code()? != 6350
        {
            return Err(invalid());
        }
        let count = layer.feature_count() as usize;
        let before = shapes.len();
        if count > MAX_POLYGONS - before {
            return Err(invalid());
        }
        for f in layer.features() {
            let g = f.geometry().ok_or_else(invalid)?;
            if shapes.len() >= MAX_POLYGONS
                || !matches!(g.geometry_name().as_str(), "POLYGON" | "MULTIPOLYGON")
                || g.is_empty()
            {
                return Err(invalid());
            }
            let (rank, record) = attributes(&name, &f);
            shapes.push((rank, record, g.clone()));
        }
        if shapes.len() - before != count {
            return Err(invalid());
        }
    }
    if shapes.is_empty() {
        return Ok(Vec::new());
    }
    shapes.sort_by_key(|(rank, record, _)| (record.evidence, std::cmp::Reverse(*rank)));
    let (mut records, geometries): (Vec<_>, Vec<_>) =
        shapes.into_iter().map(|(_, a, g)| (a, g)).unzip();
    let values: Vec<_> = (1..=records.len()).map(|i| i as f64).collect();
    let mut mask = DriverManager::get_driver_by_name("MEM")?
        .create_with_band_type::<u16, _>("", width, height, 1)?;
    mask.set_geo_transform(&[w as f64, 1., 0., n as f64, 0., -1.])?;
    gdal::raster::rasterize(&mut mask, &[1], &geometries, &values, None)?;
    let ids = mask.rasterband(1)?.read_band_as::<u16>()?;
    // Include holes in the summary and the offline inspection mask.
    // Empty metadata still returns no footprints (all quality unknown).
    records.push(Footprint {
        evidence: Evidence::Unknown,
        primary: None,
        secondary: None,
        resolution: None,
        level: None,
        start: None,
        end: None,
        rectangles: Vec::new(),
    });
    let mut previous = BTreeMap::<(usize, usize, usize), usize>::new();
    let mut total = 0;
    for (row, line) in ids.data().chunks_exact(width).enumerate() {
        let y = n - row as i32;
        let mut current = BTreeMap::new();
        let mut x = 0;
        while x < width {
            let start = x;
            let id = line[x] as usize;
            while x < width && line[x] as usize == id {
                x += 1;
            }
            let id = if id == 0 { records.len() } else { id };
            let key = (id, start, x);
            let rects = &mut records.get_mut(id - 1).ok_or_else(invalid)?.rectangles;
            let ix = if let Some(&ix) = previous.get(&key) {
                rects[ix][1] = y - 1;
                ix
            } else {
                if total >= MAX_RECTS {
                    return Err(invalid());
                }
                total += 1;
                rects.push([w + start as i32, y - 1, w + x as i32, y]);
                rects.len() - 1
            };
            current.insert(key, ix);
        }
        previous = current;
    }
    records.retain(|r| !r.rectangles.is_empty());
    Ok(records)
}
