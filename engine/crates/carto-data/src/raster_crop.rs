//! Crop a north-up GeoTIFF to a rectangle in its own CRS, on whole source
//! pixels (#353): what a catalog terrain acquisition keeps of each
//! downloaded 1° tile. Nothing is resampled; the source grid's phase, CRS
//! and nodata are kept, so the copy samples exactly as the original did.

use std::path::Path;

use carto_core::Bbox;
use gdal::raster::{Buffer, RasterCreationOptions};
use gdal::{Dataset, DriverManager};

use crate::DataError;

/// Rows read and written at once.
const STRIP_ROWS: usize = 256;

/// What [`crop_lonlat_geotiff`] wrote.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropInfo {
    /// The written raster's outer pixel edges, in the source CRS.
    pub extent: Bbox,
    /// Columns and rows.
    pub size: [u64; 2],
    /// The source's pixel size (x, y), positive, in source CRS units.
    pub pixel: [f64; 2],
}

/// What a downloaded elevation tile is, as Verify checks it (#353).
#[derive(Debug, Clone, PartialEq)]
pub struct GridFacts {
    pub bands: u32,
    /// GDAL's name of the first band's type (`Float32`).
    pub band_type: Option<String>,
    /// The CRS's EPSG code, when it has one.
    pub epsg: Option<u32>,
    /// The outer pixel edges, in the raster's CRS; `None` for a rotated or
    /// missing geotransform.
    pub extent: Option<Bbox>,
    /// The pixel size (x, y), positive.
    pub pixel: Option<[f64; 2]>,
}

/// Read `path`'s [`GridFacts`] (its header only).
pub fn grid_facts(path: &Path) -> Result<GridFacts, DataError> {
    let info = crate::raster::raster_info(path)?;
    let epsg = info.crs_wkt.as_deref().and_then(|wkt| {
        let srs = gdal::spatial_ref::SpatialRef::from_wkt(wkt).ok()?;
        let name = srs.auth_name()?;
        (name == "EPSG")
            .then(|| srs.auth_code().ok())?
            .map(|c| c as u32)
    });
    let (extent, pixel) = match info.geo_transform {
        Some(gt) if gt[2] == 0.0 && gt[4] == 0.0 && gt[1] > 0.0 && gt[5] < 0.0 => {
            let (w, h) = (info.width as f64, info.height as f64);
            (
                Some(Bbox::new(
                    gt[0],
                    gt[3] + h * gt[5],
                    gt[0] + w * gt[1],
                    gt[3],
                )),
                Some([gt[1], -gt[5]]),
            )
        }
        _ => (None, None),
    };
    Ok(GridFacts {
        bands: info.bands,
        band_type: info.band_type,
        epsg,
        extent,
        pixel,
    })
}

/// Write the part of `src`'s first band inside `bounds` (in `src`'s CRS:
/// lon/lat for a Copernicus tile) to `dst` as a Float32, tiled,
/// DEFLATE-compressed GeoTIFF. The window is snapped outward to whole
/// source pixels and widened by `margin_px` pixels on each side (terrain
/// processing reads neighbours), then clamped to the source. The source's
/// CRS, geotransform phase and nodata are kept; rows are read in strips.
/// A rotated geotransform or a window outside the source is refused.
pub fn crop_lonlat_geotiff(
    src: &Path,
    bounds: Bbox,
    margin_px: u32,
    dst: &Path,
) -> Result<CropInfo, DataError> {
    crate::raster::configure_gdal();
    let fail = |message: String| DataError::Raster {
        path: src.display().to_string(),
        message,
    };
    let source = Dataset::open(src).map_err(|e| fail(e.to_string()))?;
    if source.raster_count() < 1 {
        return Err(fail("no raster band".into()));
    }
    let gt = source
        .geo_transform()
        .map_err(|_| fail("no geotransform".into()))?;
    let (dx, dy) = (gt[1], gt[5]);
    if gt[2] != 0.0 || gt[4] != 0.0 || dx.is_nan() || dy.is_nan() || dx <= 0.0 || dy >= 0.0 {
        return Err(fail(
            "only a north-up, unrotated grid can be cropped".into(),
        ));
    }
    let (width, height) = source.raster_size();
    if !(bounds.min_x < bounds.max_x && bounds.min_y < bounds.max_y) {
        return Err(fail("the crop rectangle is empty".into()));
    }
    // Pixel coordinates of the rectangle; a bound within a millionth of a
    // pixel of an edge counts as on it, so float noise never adds a column.
    const SNAP: f64 = 1e-6;
    let margin = i64::from(margin_px);
    let col = |x: f64| (x - gt[0]) / dx;
    let row = |y: f64| (y - gt[3]) / dy;
    let c0 = (col(bounds.min_x) + SNAP).floor() as i64 - margin;
    let c1 = (col(bounds.max_x) - SNAP).ceil() as i64 + margin;
    let r0 = (row(bounds.max_y) + SNAP).floor() as i64 - margin;
    let r1 = (row(bounds.min_y) - SNAP).ceil() as i64 + margin;
    let (c0, c1) = (c0.max(0), c1.min(width as i64));
    let (r0, r1) = (r0.max(0), r1.min(height as i64));
    if c0 >= c1 || r0 >= r1 {
        return Err(fail("the crop rectangle is outside the raster".into()));
    }
    let (w, h) = ((c1 - c0) as usize, (r1 - r0) as usize);
    let origin = [gt[0] + c0 as f64 * dx, gt[3] + r0 as f64 * dy];

    let band = source.rasterband(1)?;
    let nodata = band.no_data_value();
    let unit = band.unit();
    let driver = DriverManager::get_driver_by_name("GTiff")?;
    let options = RasterCreationOptions::from_iter([
        "TILED=YES",
        "COMPRESS=DEFLATE",
        "PREDICTOR=3",
        "BIGTIFF=IF_SAFER",
    ]);
    let mut out = driver.create_with_band_type_with_options::<f32, _>(dst, w, h, 1, &options)?;
    out.set_geo_transform(&[origin[0], dx, 0.0, origin[1], 0.0, dy])?;
    out.set_projection(&source.projection())?;
    {
        let mut target = out.rasterband(1)?;
        if let Some(nodata) = nodata {
            target.set_no_data_value(Some(nodata))?;
        }
        if !unit.is_empty()
            && let Ok(unit) = std::ffi::CString::new(unit)
        {
            // The safe binding has no setter for the unit; keep metres a
            // metre band, as the source declared.
            // SAFETY: a valid band handle and a NUL-terminated string that
            // GDAL copies.
            unsafe { gdal_sys::GDALSetRasterUnitType(target.c_rasterband(), unit.as_ptr()) };
        }
        let mut y = 0usize;
        while y < h {
            let rows = STRIP_ROWS.min(h - y);
            let strip = band.read_as::<f32>(
                (c0 as isize, (r0 as usize + y) as isize),
                (w, rows),
                (w, rows),
                None,
            )?;
            let (_, data) = strip.into_shape_and_vec();
            let mut buffer = Buffer::new((w, rows), data);
            target.write((0, y as isize), (w, rows), &mut buffer)?;
            y += rows;
        }
    }
    out.flush_cache()?;
    out.close()?;
    Ok(CropInfo {
        extent: Bbox::new(
            origin[0],
            origin[1] + h as f64 * dy,
            origin[0] + w as f64 * dx,
            origin[1],
        ),
        size: [w as u64, h as u64],
        pixel: [dx, -dy],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The committed GLO-30 window, or `None` (with a note) when absent.
    fn alps() -> Option<std::path::PathBuf> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/downloads/terrain/alps-mattertal.tif");
        if path.exists() {
            Some(path)
        } else {
            eprintln!(
                "skipped: {} is absent (testdata/terrain/fetch.py --fetch alps-mattertal)",
                path.display()
            );
            None
        }
    }

    #[test]
    fn copernicus_crop_keeps_whole_source_pixels_and_their_values() {
        let Some(src) = alps() else { return };
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("crop.tif");
        // The window: 512 × 512 pixels of 1/3600°, west 7.4998611, north 46.23625.
        let px = 1.0 / 3600.0;
        let x0 = 7.499_861_111_111_111_5;
        let y0 = 46.236_25;
        // Ten pixels in from the west and north edges, 100 × 50 pixels, with
        // a margin of 2: 104 × 54 pixels starting at pixel (8, 8).
        let bounds = Bbox::new(
            x0 + 10.0 * px + 0.3 * px,
            y0 - 60.0 * px + 0.2 * px,
            x0 + 110.0 * px - 0.4 * px,
            y0 - 10.0 * px - 0.1 * px,
        );
        let facts = grid_facts(&src).unwrap();
        assert_eq!(
            (facts.bands, facts.band_type.as_deref(), facts.epsg),
            (1, Some("Float32"), Some(4326))
        );
        let extent = facts.extent.unwrap();
        assert!((extent.min_x - x0).abs() < 1e-9 && (extent.max_y - y0).abs() < 1e-9);
        let info = crop_lonlat_geotiff(&src, bounds, 2, &dst).unwrap();
        assert_eq!(info.size, [104, 54]);
        assert_eq!(grid_facts(&dst).unwrap().extent, Some(info.extent));
        assert!((info.pixel[0] - px).abs() < 1e-12 && (info.pixel[1] - px).abs() < 1e-12);
        assert!(
            (info.extent.min_x - (x0 + 8.0 * px)).abs() < 1e-9,
            "{info:?}"
        );
        assert!(
            (info.extent.max_y - (y0 - 8.0 * px)).abs() < 1e-9,
            "{info:?}"
        );
        let out = Dataset::open(&dst).unwrap();
        assert_eq!(out.raster_size(), (104, 54));
        let band = out.rasterband(1).unwrap();
        assert_eq!(band.band_type(), gdal::raster::GdalDataType::Float32);
        assert!(out.spatial_ref().unwrap().auth_code().unwrap() == 4326);
        let gt = out.geo_transform().unwrap();
        assert!(
            (gt[0] - info.extent.min_x).abs() < 1e-12 && (gt[3] - info.extent.max_y).abs() < 1e-12
        );
        // Every value is the source's at the same place.
        let source = Dataset::open(&src).unwrap();
        let original = source
            .rasterband(1)
            .unwrap()
            .read_as::<f32>((8, 8), (104, 54), (104, 54), None)
            .unwrap();
        let cropped = band
            .read_as::<f32>((0, 0), (104, 54), (104, 54), None)
            .unwrap();
        assert_eq!(original.data(), cropped.data());
        // A rectangle reaching past the source is clamped to it.
        let wide = Bbox::new(x0 - 1.0, y0 - 1.0, x0 + 1.0, y0 + 1.0);
        let all = crop_lonlat_geotiff(&src, wide, 2, &dir.path().join("all.tif")).unwrap();
        assert_eq!(all.size, [512, 512]);
        // One outside it is refused.
        let away = Bbox::new(x0 + 1.0, y0, x0 + 2.0, y0 + 1.0);
        assert!(crop_lonlat_geotiff(&src, away, 2, &dir.path().join("away.tif")).is_err());
    }
}
