//! Natural Earth SR_50M, the individually pinned shaded relief edition.
//! Keep the source pixel grid. World files locate pixel *centres*, while
//! the GeoTIFF transform locates edges. Both controls must agree.
use crate::DataError;
use carto_core::Bbox;
use gdal::{DriverManager, raster::RasterCreationOptions, spatial_ref::SpatialRef};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use zip::ZipArchive;

const WIDTH: usize = 10_800;
const HEIGHT: usize = 5_400;
const STEP: f64 = 1. / 30.;
const TIFF_BYTES: u64 = 58_401_016;
const TILE_ROWS: usize = 256;

fn invalid() -> DataError {
    DataError::Other(
        "Natural Earth SR_50M must be the pinned 2.0.0 WGS 84 grid, registered to its world file."
            .into(),
    )
}

fn check_centres(gt: [f64; 6], world: &str) -> Result<(), DataError> {
    let terms: Vec<f64> = world
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(|_| invalid())?;
    let [dx, ry, rx, dy, cx, cy] = terms[..] else {
        return Err(invalid());
    };
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    if ![dx, ry, rx, dy, cx, cy]
        .into_iter()
        .zip([STEP, 0., 0., -STEP, -180. + STEP / 2., 90. - STEP / 2.])
        .all(|(a, b)| close(a, b))
    {
        return Err(invalid());
    }
    for (column, row) in [(0., 0.), (10799., 0.), (0., 5399.), (10799., 5399.)] {
        let x = gt[0] + (column + 0.5) * gt[1] + (row + 0.5) * gt[2];
        let y = gt[3] + (column + 0.5) * gt[4] + (row + 0.5) * gt[5];
        if !close(x, cx + column * dx + row * rx) || !close(y, cy + column * ry + row * dy) {
            return Err(invalid());
        }
    }
    Ok(())
}

fn text(zip: &mut ZipArchive<File>, name: &str) -> Result<String, DataError> {
    let mut s = String::new();
    let entry = zip.by_name(name).map_err(|_| invalid())?;
    if entry.size() > 512 {
        return Err(invalid());
    }
    entry
        .take(513)
        .read_to_string(&mut s)
        .map_err(|_| invalid())?;
    if s.len() > 512 {
        return Err(invalid());
    }
    Ok(s)
}

/// Decode only fixed, bounded members of the verified archive, with no
/// archive-supplied output paths. Expand grey to RGB by replication.
pub fn shaded_relief(
    archive: &Path,
    source: &Path,
    dst: &Path,
    bounds: Bbox,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Bbox, DataError> {
    let mut zip =
        ZipArchive::new(File::open(archive).map_err(|_| invalid())?).map_err(|_| invalid())?;
    let world = text(&mut zip, "SR_50M.tfw")?;
    if text(&mut zip, "SR_50M.VERSION.txt")? != "2.0.0"
        || !text(&mut zip, "SR_50M.prj")?.contains("GCS_WGS_1984")
    {
        return Err(invalid());
    }
    {
        let member = zip.by_name("SR_50M.tif").map_err(|_| invalid())?;
        if member.size() != TIFF_BYTES {
            return Err(invalid());
        }
        let mut input = member.take(TIFF_BYTES + 1);
        let mut output = File::create_new(source).map_err(|_| invalid())?;
        let mut buffer = vec![0; 256 * 1024];
        let mut copied = 0;
        loop {
            if cancelled() {
                return Err(invalid());
            }
            let n = input.read(&mut buffer).map_err(|_| invalid())?;
            if n == 0 {
                break;
            }
            output.write_all(&buffer[..n]).map_err(|_| invalid())?;
            copied += n as u64;
        }
        if copied != TIFF_BYTES {
            return Err(invalid());
        }
    }
    let input = crate::raster::open_geotiff_only(source)?;
    if input.raster_size() != (WIDTH, HEIGHT)
        || input.raster_count() != 1
        || input.spatial_ref()?.auth_code()? != 4326
    {
        return Err(invalid());
    }
    let band = input.rasterband(1)?;
    if band.band_type().name() != "Byte" {
        return Err(invalid());
    }
    check_centres(input.geo_transform()?, &world)?;
    // Round near-grid coordinates before taking the outer covering cells.
    let x = |lon: f64| (lon + 180.) * 30.;
    let y = |lat: f64| (90. - lat) * 30.;
    let lower = |v: f64| (v + 1e-9).floor() as usize;
    let upper = |v: f64| (v - 1e-9).ceil() as usize;
    let (c, r) = (lower(x(bounds.min_x)), lower(y(bounds.max_y)));
    let (end, bottom) = (
        upper(x(bounds.max_x)).min(WIDTH),
        upper(y(bounds.min_y)).min(HEIGHT),
    );
    if end <= c || bottom <= r {
        return Err(invalid());
    }
    let (w, h) = (end - c, bottom - r);
    let edge = |col: usize| -180. + col as f64 * STEP;
    let north = |row: usize| 90. - row as f64 * STEP;
    let options = RasterCreationOptions::from_iter([
        "TILED=YES",
        "COMPRESS=DEFLATE",
        "PREDICTOR=2",
        "PHOTOMETRIC=RGB",
    ]);
    let mut out = DriverManager::get_driver_by_name("GTiff")?
        .create_with_band_type_with_options::<u8, _>(dst, w, h, 3, &options)?;
    out.set_spatial_ref(&SpatialRef::from_epsg(4326)?)?;
    out.set_geo_transform(&[edge(c), STEP, 0., north(r), 0., -STEP])?;
    for row in (0..h).step_by(TILE_ROWS) {
        if cancelled() {
            return Err(invalid());
        }
        let strip = (w, TILE_ROWS.min(h - row));
        let mut values =
            band.read_as::<u8>((c as isize, (r + row) as isize), strip, strip, None)?;
        for channel in 1..=3 {
            out.rasterband(channel)?
                .write((0, row as isize), strip, &mut values)?;
        }
    }
    out.flush_cache()?;
    out.close()?;
    Ok(Bbox::new(edge(c), north(bottom), edge(end), north(r)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn natural_earth_relief_world_file_is_a_centre_control() {
        // Independently transcribed from SR_50M.tfw in the 2.0.0 archive.
        let tfw =
            "0.03333333333333\n0\n0\n-0.03333333333333\n-179.98333333333333\n89.98333333333333";
        let mut gt = [-180., STEP, 0., 90., 0., -STEP];
        check_centres(gt, tfw).unwrap();
        gt[0] += STEP / 2.;
        assert!(check_centres(gt, tfw).is_err());
        gt[0] = -180.;
        gt[5] += 1e-11;
        assert!(check_centres(gt, tfw).is_err());
    }
}
