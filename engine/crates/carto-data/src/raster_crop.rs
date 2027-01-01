//! Crop a north-up GeoTIFF to a rectangle in its own CRS, on whole source
//! pixels (#353): what a catalog terrain acquisition keeps of each
//! downloaded 1° tile. Nothing is resampled; the source grid's phase, CRS
//! and nodata are kept, so the copy samples exactly as the original did.

use std::path::Path;

use carto_core::Bbox;
use gdal::raster::{Buffer, RasterCreationOptions};
use gdal::{Dataset, DriverManager, Metadata};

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
    pub size: [u32; 2],
    pub block_size: Option<(usize, usize)>,
    pub point: bool,
    pub scale: Option<f64>,
    pub offset: Option<f64>,
    /// GDAL's name of the first band's type (`Float32`).
    pub band_type: Option<String>,
    /// The CRS's EPSG code, when it has one.
    pub epsg: Option<u32>,
    /// The outer pixel edges, in the raster's CRS; `None` for a rotated or
    /// missing geotransform.
    pub extent: Option<Bbox>,
    /// The pixel size (x, y), positive.
    pub pixel: Option<[f64; 2]>,
    /// The first band's nodata value, when it declares one (#354).
    pub nodata: Option<f64>,
    /// The first band's unit as declared (`m`, `metre`, `ft`); `None` when
    /// it declares none (#354).
    pub unit: Option<String>,
}

/// Read `path`'s [`GridFacts`] (its header only).
pub fn grid_facts(path: &Path) -> Result<GridFacts, DataError> {
    facts_of(crate::raster::open_raster(path)?)
}

/// [`grid_facts`], GTiff only: of a remote COG behind the terrain range
/// shim, whose header then names no further source (#347).
pub fn geotiff_grid_facts(path: &Path) -> Result<GridFacts, DataError> {
    facts_of(crate::raster::open_geotiff_only(path)?)
}

fn facts_of(ds: gdal::Dataset) -> Result<GridFacts, DataError> {
    let info = crate::raster::info_of(&ds)?;
    let band = (info.bands > 0).then(|| ds.rasterband(1).ok()).flatten();
    let point = ds.metadata_item("AREA_OR_POINT", "").as_deref() == Some("Point");
    let block_size = band.as_ref().map(|b| b.block_size());
    let scale = band.as_ref().and_then(|b| b.scale());
    let offset = band.as_ref().and_then(|b| b.offset());
    let nodata = band.as_ref().and_then(|b| b.no_data_value());
    let unit = band
        .as_ref()
        .map(|b| b.unit().trim().to_string())
        .filter(|u| !u.is_empty());
    drop(ds);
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
        size: [info.width as u32, info.height as u32],
        point,
        block_size,
        scale,
        offset,
        band_type: info.band_type,
        epsg,
        extent,
        pixel,
        nodata,
        unit,
    })
}

/// Read a bounded 3DEP native 1 m COG window. Freeze the affine grid and
/// spectral interpretation before RasterIO, use source pixels rather than
/// a warp, and never let an untrusted header dictate the allocation size.
pub fn read_project_window(
    path: &Path,
    epsg: u32,
    origin: [i32; 2],
    offset: [usize; 2],
    size: [usize; 2],
) -> Result<Vec<f32>, DataError> {
    read_usgs_window(path, Some(epsg), origin, offset, size)
}

/// S1M has no overlap border. The source must be the USGS compound
/// horizontal and vertical reference, not an arbitrary metre-based CRS.
pub fn read_s1m_window(
    path: &Path,
    origin: [i32; 2],
    offset: [usize; 2],
    size: [usize; 2],
) -> Result<Vec<f32>, DataError> {
    read_usgs_window(path, None, origin, offset, size)
}

fn read_usgs_window(
    path: &Path,
    epsg: Option<u32>,
    origin: [i32; 2],
    offset: [usize; 2],
    size: [usize; 2],
) -> Result<Vec<f32>, DataError> {
    use gdal::Metadata;
    let side = if epsg.is_some() { 10_012 } else { 10_000 };
    let invalid = || {
        DataError::Other(format!(
            "Expected a {side} × {side} north-up 3DEP 1 m Float32 COG, matching horizontal and vertical reference, metre heights and NoData −999999"
        ))
    };
    if size.contains(&0)
        || (0..2).any(|i| offset[i].saturating_add(size[i]) > side)
        || size[0] * size[1] > 16 * 1024 * 1024
    {
        return Err(invalid());
    }
    let ds = crate::raster::open_geotiff_only(path)?;
    let band = ds.rasterband(1)?;
    let crs = ds.spatial_ref()?;
    let gt = ds.geo_transform()?;
    let (bw, bh) = band.block_size();
    let matches_grid = match epsg {
        Some(code) => {
            !crs.is_compound()
                && crs.axes_count() == 2
                && crs.auth_name().as_deref() == Some("EPSG")
                && crs.auth_code()? as u32 == code
        }
        None => {
            crs.is_compound()
                && crs == gdal::spatial_ref::SpatialRef::from_definition("EPSG:6350+5703")?
                && !band.unit().trim().is_empty()
        }
    };
    if ds.metadata_item("LAYOUT", "IMAGE_STRUCTURE").as_deref() != Some("COG")
        || ds.metadata_item("AREA_OR_POINT", "").as_deref() != Some("Area")
        || ds.raster_count() != 1
        || ds.raster_size() != (side, side)
        || !(128..=1024).contains(&bw)
        || !(128..=1024).contains(&bh)
        || !matches_grid
        || !gt.iter().all(|v| v.is_finite())
        || (gt[0] - f64::from(origin[0])).abs() > 0.001
        || (gt[3] - f64::from(origin[1])).abs() > 0.001
        || [gt[1], gt[2], gt[4], gt[5]] != [1.0, 0.0, 0.0, -1.0]
        || band.band_type() != gdal::raster::GdalDataType::Float32
        || band.no_data_value() != Some(-999_999.0)
        || !band.mask_flags()?.is_nodata()
        || band.scale().unwrap_or(1.0) != 1.0
        || band.offset().unwrap_or(0.0) != 0.0
        || !matches!(
            band.unit().trim().to_ascii_lowercase().as_str(),
            "" | "m" | "meter" | "meters" | "metre" | "metres"
        )
    {
        return Err(invalid());
    }
    let size = (size[0], size[1]);
    let pixels = band.read_as::<f32>((offset[0] as isize, offset[1] as isize), size, size, None)?;
    let (_, data) = pixels.into_shape_and_vec();
    if !data.iter().all(|v| v.is_finite()) {
        return Err(invalid());
    }
    Ok(data)
}

/// Write the part of `src`'s first band inside `bounds` (in `src`'s CRS:
/// lon/lat for a Copernicus tile) to `dst` as a Float32, tiled,
/// DEFLATE-compressed GeoTIFF. The window is snapped outward to whole
/// source pixels and widened by `margin_px` pixels on each side (terrain
/// processing reads neighbours), then clamped to the source. The source's
/// CRS, geotransform phase and nodata are kept; rows are read in strips.
/// A rotated geotransform or a window outside the source is refused.
/// Band 1 is copied; see [`crop_band_geotiff`] for another.
pub fn crop_lonlat_geotiff(
    src: &Path,
    bounds: Bbox,
    margin_px: u32,
    dst: &Path,
) -> Result<CropInfo, DataError> {
    crop_from(
        crate::raster::open_geotiff_only(src)?,
        src,
        1,
        bounds,
        margin_px,
        dst,
    )
}

/// [`crop_lonlat_geotiff`] of the one-based source band `band`, written as
/// the copy's only band. The band's raw values are copied unchanged with
/// its nodata, unit, scale and offset, so `raw * scale + offset` is the
/// same height in the copy as in the source.
pub fn crop_band_geotiff(
    src: &Path,
    band: u32,
    bounds: Bbox,
    margin_px: u32,
    dst: &Path,
) -> Result<CropInfo, DataError> {
    crate::raster::configure_gdal();
    crop_from(Dataset::open(src)?, src, band, bounds, margin_px, dst)
}

fn crop_from(
    source: Dataset,
    src: &Path,
    band: u32,
    bounds: Bbox,
    margin_px: u32,
    dst: &Path,
) -> Result<CropInfo, DataError> {
    let fail = |message: String| DataError::Raster {
        path: src.display().to_string(),
        message,
    };
    if band < 1 || band as usize > source.raster_count() {
        return Err(fail(format!(
            "no band {band} (the raster has {})",
            source.raster_count()
        )));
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

    let band = source.rasterband(band as usize)?;
    let nodata = band.no_data_value();
    let unit = band.unit();
    let (scale, offset) = (band.scale(), band.offset());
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
    if source.metadata_item("AREA_OR_POINT", "").as_deref() == Some("Point") {
        out.set_metadata_item("AREA_OR_POINT", "Point", "")?;
    }
    {
        let mut target = out.rasterband(1)?;
        if let Some(nodata) = nodata {
            target.set_no_data_value(Some(nodata))?;
        }
        if let Some(scale) = scale.filter(|s| *s != 1.0) {
            target.set_scale(scale)?;
        }
        if let Some(offset) = offset.filter(|o| *o != 0.0) {
            target.set_offset(offset)?;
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

/// Read one window of an original WorldCover COG without applying the
/// palette, reconstructing the CRS or resampling from an overview.
pub fn worldcover_window(
    path: &Path,
    origin: [f64; 2],
    release: &str,
    palette: &[(u16, [u8; 3])],
    offset: [usize; 2],
    size: [usize; 2],
) -> Result<Vec<u8>, DataError> {
    let ds = crate::raster::open_geotiff_only(path)?;
    let step = 1. / 12000.;
    let gt = ds.geo_transform()?;
    let band = ds.rasterband(1)?;
    use gdal::Metadata;
    let (year, version) = match release {
        "2020-v100" => ("2020", "V1.0.0"),
        "2021-v200" => ("2021", "V2.0.0"),
        _ => return Err(DataError::Other("Unsupported WorldCover release.".into())),
    };
    let lat = origin[1] as i32 - 3;
    let lon = origin[0] as i32;
    let tile = format!(
        "{}{:02}{}{:03}",
        if lat >= 0 { 'N' } else { 'S' },
        lat.abs(),
        if lon >= 0 { 'E' } else { 'W' },
        lon.abs()
    );
    let attr = |key: &str, value: &str| ds.metadata_item(key, "").as_deref() == Some(value);
    let table = band
        .color_table()
        .ok_or_else(|| DataError::Other("WorldCover class palette is absent.".into()))?;
    if !attr("product_type", "LandCover Map")
        || !attr("product_tile", &tile)
        || !attr("product_version", version)
        || !attr("algorithm_version", version)
        || !attr("time_start", &format!("{year}-01-01T00:00:00Z"))
        || !attr("time_end", &format!("{year}-12-31T23:59:59Z"))
        || palette.len() != 11
        || palette.iter().any(|(n, rgb)| {
            table
                .entry_as_rgb(*n as usize)
                .is_none_or(|entry| [entry.r, entry.g, entry.b] != rgb.map(i16::from))
        })
    {
        return Err(DataError::Other(
            "WorldCover metadata or palette differs from the reviewed edition.".into(),
        ));
    }
    let expected = [origin[0], step, 0., origin[1], 0., -step];
    if ds.raster_count() != 1
        || ds.raster_size() != (36000, 36000)
        || ds.spatial_ref()?.auth_code()? != 4326
        || gt
            .iter()
            .zip(expected)
            .any(|(x, y)| !x.is_finite() || (*x - y).abs() > 1e-11)
        || band.band_type().name() != "Byte"
        || band.no_data_value() != Some(0.)
        || band.scale().unwrap_or(1.) != 1.
        || band.offset().unwrap_or(0.) != 0.
        || band.block_size().0.saturating_mul(band.block_size().1) > 4_194_304
        || size[0].saturating_mul(size[1]) > 4_194_304
        || (0..2).any(|i| size[i] == 0 || offset[i].saturating_add(size[i]) > 36000)
    {
        return Err(DataError::Other(
            "WorldCover grid, encoding or window does not match the selected edition.".into(),
        ));
    }
    worldcover_codes(&band, offset, size)
}

fn worldcover_codes(
    band: &gdal::raster::RasterBand<'_>,
    offset: [usize; 2],
    size: [usize; 2],
) -> Result<Vec<u8>, DataError> {
    // Raw reads ignore independent validity masks. A masked nonzero code
    // would otherwise be counted as an observed land-cover class.
    let mask = band.mask_flags()?;
    if !mask.is_all_valid() && !mask.is_nodata() {
        return Err(DataError::Other(
            "WorldCover has a separate validity mask. Only NoData marks missing cells in the reviewed edition.".into(),
        ));
    }
    let dims = (size[0], size[1]);
    let buf = band.read_as::<u8>((offset[0] as isize, offset[1] as isize), dims, dims, None)?;
    Ok(buf.into_shape_and_vec().1)
}

/// One raw byte per source cell. Deliberately keep the palette in the style
/// so that sampling and raster preparation see unmodified codes.
pub fn write_worldcover(
    path: &Path,
    origin: [f64; 2],
    size: [usize; 2],
    codes: Vec<u8>,
) -> Result<(), DataError> {
    let [w, h] = size;
    if w == 0 || h == 0 || w.checked_mul(h) != Some(codes.len()) || codes.len() > 4_194_304 {
        return Err(DataError::Other("Invalid WorldCover window size".into()));
    }
    let opts = RasterCreationOptions::from_iter(["TILED=YES", "COMPRESS=DEFLATE"]);
    let mut out = DriverManager::get_driver_by_name("GTiff")?
        .create_with_band_type_with_options::<u8, _>(path, w, h, 1, &opts)?;
    let step = 1. / 12000.;
    out.set_geo_transform(&[origin[0], step, 0., origin[1], 0., -step])?;
    out.set_spatial_ref(&gdal::spatial_ref::SpatialRef::from_epsg(4326)?)?;
    let mut b = out.rasterband(1)?;
    b.set_no_data_value(Some(0.))?;
    b.write((0, 0), (w, h), &mut Buffer::new((w, h), codes))?;
    out.flush_cache()?;
    out.close()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worldcover_refuses_a_masked_nonzero_class() {
        let dir = tempfile::tempdir().unwrap();
        let _internal = crate::raster::ThreadConfig::set("GDAL_TIFF_INTERNAL_MASK", "YES");
        for masked in [false, true] {
            let path = dir.path().join(format!("cover-{masked}.tif"));
            let ds = DriverManager::get_driver_by_name("GTiff")
                .unwrap()
                .create_with_band_type::<u8, _>(&path, 2, 1, 1)
                .unwrap();
            let mut band = ds.rasterband(1).unwrap();
            band.set_no_data_value(Some(0.)).unwrap();
            band.write((0, 0), (2, 1), &mut Buffer::new((2, 1), vec![10u8, 80]))
                .unwrap();
            if masked {
                band.create_mask_band(true).unwrap();
                band.open_mask_band()
                    .unwrap()
                    .write((0, 0), (2, 1), &mut Buffer::new((2, 1), vec![255u8, 0]))
                    .unwrap();
            }
            ds.close().unwrap();
            let ds = crate::raster::open_geotiff_only(&path).unwrap();
            let band = ds.rasterband(1).unwrap();
            assert_eq!(band.no_data_value(), Some(0.));
            let codes = worldcover_codes(&band, [0, 0], [2, 1]);
            if masked {
                assert!(matches!(codes, Err(DataError::Other(reason)) if reason.contains("mask")));
            } else {
                assert_eq!(codes.unwrap(), [10, 80]);
            }
        }
    }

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

    /// A second, scaled Int16 band is cropped as the copy's only band with
    /// its raw values, scale, offset and nodata, so heights are unchanged.
    #[test]
    fn band_crop_keeps_the_chosen_band_and_its_scale_and_offset() {
        crate::raster::configure_gdal();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("two.tif");
        {
            let driver = DriverManager::get_driver_by_name("GTiff").unwrap();
            let mut ds = driver
                .create_with_band_type::<i16, _>(&src, 8, 8, 2)
                .unwrap();
            ds.set_geo_transform(&[100.0, 10.0, 0.0, 200.0, 0.0, -10.0])
                .unwrap();
            let srs = gdal::spatial_ref::SpatialRef::from_epsg(2056).unwrap();
            ds.set_spatial_ref(&srs).unwrap();
            let mut first = ds.rasterband(1).unwrap();
            let mut zeros = Buffer::new((8, 8), vec![0i16; 64]);
            first.write((0, 0), (8, 8), &mut zeros).unwrap();
            let mut second = ds.rasterband(2).unwrap();
            let values: Vec<i16> = (0..64).map(|v| v * 10 - 5).collect();
            let mut data = Buffer::new((8, 8), values);
            second.write((0, 0), (8, 8), &mut data).unwrap();
            second.set_scale(0.1).unwrap();
            second.set_offset(500.0).unwrap();
            second.set_no_data_value(Some(-32768.0)).unwrap();
        }
        let dst = dir.path().join("crop.tif");
        // Columns 2..5, rows 1..4 with no margin.
        let bounds = Bbox::new(121.0, 161.0, 149.0, 189.0);
        let info = crop_band_geotiff(&src, 2, bounds, 0, &dst).unwrap();
        assert_eq!(info.size, [3, 3]);
        let out = Dataset::open(&dst).unwrap();
        assert_eq!(out.raster_count(), 1);
        let band = out.rasterband(1).unwrap();
        assert_eq!(band.scale(), Some(0.1));
        assert_eq!(band.offset(), Some(500.0));
        assert_eq!(band.no_data_value(), Some(-32768.0));
        let got = band.read_as::<f32>((0, 0), (3, 3), (3, 3), None).unwrap();
        let want: Vec<f32> = [1, 2, 3]
            .iter()
            .flat_map(|r| (2..5).map(move |c| ((r * 8 + c) * 10 - 5) as f32))
            .collect();
        assert_eq!(got.data(), want.as_slice());
        // A band the raster lacks is refused.
        assert!(crop_band_geotiff(&src, 3, bounds, 0, &dir.path().join("x.tif")).is_err());
        assert!(crop_band_geotiff(&src, 0, bounds, 0, &dir.path().join("x.tif")).is_err());
    }
}
