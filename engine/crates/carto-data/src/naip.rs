//! Copy one native-resolution NAIP window. A fourth data band must never
//! become an opacity channel, even on reopening the managed GeoTIFF.
use crate::DataError;
use gdal::raster::{Buffer, ColorInterpretation as CI, RasterCreationOptions};
use gdal::{DriverManager, spatial_ref::SpatialRef};
use std::path::Path;

pub type Channels = [Vec<u8>; 4];
const RGBIR: [CI; 4] = [CI::RedBand, CI::GreenBand, CI::BlueBand, CI::Undefined];
const MAX: usize = 4_194_304;

// GDAL 3.10 added GCI_NIRBand. The pinned Rust wrapper unwraps unknown
// colour roles, and older GDAL headers do not expose the constant.
const NIR: gdal_sys::GDALColorInterp::Type = 20;

fn color_role(band: &gdal::raster::RasterBand<'_>) -> gdal_sys::GDALColorInterp::Type {
    // SAFETY: the borrowed band keeps its dataset alive for this call.
    unsafe { gdal_sys::GDALGetRasterColorInterpretation(band.c_rasterband()) }
}

fn matches_role(index: usize, role: gdal_sys::GDALColorInterp::Type) -> bool {
    role == CI::Undefined.c_int() || role == RGBIR[index].c_int() || (index == 3 && role == NIR)
}

pub fn read(
    path: &Path,
    expected_size: [usize; 2],
    expected_transform: [f64; 6],
    offset: [usize; 2],
    size: [usize; 2],
) -> Result<Channels, DataError> {
    let ds = crate::raster::open_geotiff_only(path)?;
    let invalid = || {
        DataError::Other("Expected a reviewed RGBIR tile on its native NAD83 grid. Rendered RGB and RGBA previews cannot supply near infrared.".into())
    };
    let [w, h] = size;
    let srs = ds.spatial_ref()?;
    if w == 0
        || h == 0
        || w.saturating_mul(h) > MAX
        || (0..2).any(|i| offset[i].saturating_add(size[i]) > expected_size[i])
        || ds.raster_count() != 4
        || ds.raster_size() != (expected_size[0], expected_size[1])
        || srs.auth_code()? != 26913
        || srs.auth_name().as_deref() != Some("EPSG")
        || !ds
            .geo_transform()?
            .iter()
            .zip(expected_transform)
            .all(|(a, b)| (a - b).abs() < 1e-6)
    {
        return Err(invalid());
    }
    let mut channels = Channels::default();
    for (index, channel) in channels.iter_mut().enumerate() {
        let band = ds.rasterband(index + 1)?;
        let (x, y) = band.block_size();
        if !matches!(band.band_type().name().as_str(), "Byte" | "UInt8")
            || x.saturating_mul(y) > 4_194_304
            || band.scale().unwrap_or(1.) != 1.
            || band.offset().unwrap_or(0.) != 0.
            || band.no_data_value().is_some_and(|v| v != 0.)
            || !matches_role(index, color_role(&band))
        {
            return Err(invalid());
        }
        // Raw reads ignore separate validity masks. A masked, nonzero
        // sample could otherwise win a seam over a valid neighbouring tile.
        let mask = band.mask_flags()?;
        if !mask.is_all_valid() && !mask.is_nodata() {
            return Err(DataError::Other(
                "This NAIP tile has an unsupported validity mask. Only zero marks missing data in the reviewed surveys.".into(),
            ));
        }
        let pixels = band.read_as::<u8>(
            (offset[0] as isize, offset[1] as isize),
            (w, h),
            (w, h),
            None,
        )?;
        *channel = pixels.into_shape_and_vec().1;
    }
    Ok(channels)
}

pub fn write(
    path: &Path,
    transform: [f64; 6],
    size: [usize; 2],
    channels: Channels,
) -> Result<(), DataError> {
    let [w, h] = size;
    if w == 0 || h == 0 || w.saturating_mul(h) > MAX || channels.iter().any(|c| c.len() != w * h) {
        return Err(DataError::Other("Invalid RGBIR grid.".into()));
    }
    let opts = RasterCreationOptions::from_iter([
        "TILED=YES",
        "PHOTOMETRIC=RGB",
        "ALPHA=NO",
        "COMPRESS=DEFLATE",
    ]);
    let mut ds = DriverManager::get_driver_by_name("GTiff")?
        .create_with_band_type_with_options::<u8, _>(path, w, h, 4, &opts)?;
    ds.set_geo_transform(&transform)?;
    ds.set_spatial_ref(&SpatialRef::from_epsg(26913)?)?;
    use gdal::Metadata;
    for (i, (pixels, color)) in channels.into_iter().zip(RGBIR).enumerate() {
        let mut band = ds.rasterband(i + 1)?;
        band.set_color_interpretation(color)?;
        band.set_description(["Red", "Green", "Blue", "Near infrared"][i])?;
        band.set_no_data_value(Some(0.))?;
        band.write((0, 0), (w, h), &mut Buffer::new((w, h), pixels))?;
    }
    ds.flush_cache()?;
    ds.close()?;
    Ok(())
}

#[test]
fn naip_fourth_channel_round_trip_and_rgba_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("analytic.tif");
    let gt = [473025., 0.3, 0., 4435041., 0., -0.3];
    let values = [vec![12, 13], vec![23, 24], vec![34, 35], vec![177, 211]];
    write(&file, gt, [2, 1], values.clone()).unwrap();
    assert_eq!(read(&file, [2, 1], gt, [0, 0], [2, 1]).unwrap(), values);
    let p = dir.path().join("preview.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<u8, _>(&p, 2, 1, 4)
        .unwrap();
    ds.set_geo_transform(&gt).unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(26913).unwrap())
        .unwrap();
    ds.rasterband(4)
        .unwrap()
        .set_color_interpretation(CI::AlphaBand)
        .unwrap();
    ds.close().unwrap();
    assert!(read(&p, [2, 1], gt, [0, 0], [2, 1]).is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRID: [f64; 6] = [473025., 0.3, 0., 4435041., 0., -0.3];

    fn source(file: &Path) -> gdal::Dataset {
        let values = [vec![12, 13], vec![23, 24], vec![34, 35], vec![177, 211]];
        write(file, GRID, [2, 1], values).unwrap();
        gdal::Dataset::open_ex(
            file,
            gdal::DatasetOptions {
                open_flags: gdal::GdalOpenFlags::GDAL_OF_UPDATE,
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn naip_refuses_an_independent_mask_over_nonzero_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("masked.tif");
        let _internal = crate::raster::ThreadConfig::set("GDAL_TIFF_INTERNAL_MASK", "YES");
        let ds = source(&file);
        let mut band = ds.rasterband(1).unwrap();
        band.create_mask_band(true).unwrap();
        band.open_mask_band()
            .unwrap()
            .write((0, 0), (2, 1), &mut Buffer::new((2, 1), vec![255u8, 0]))
            .unwrap();
        ds.close().unwrap();
        let result = read(&file, [2, 1], GRID, [1, 0], [1, 1]);
        assert!(matches!(result, Err(DataError::Other(reason)) if reason.contains("mask")));
    }

    #[test]
    fn naip_extended_roles_are_limited_to_band_four_nir() {
        for i in 0..4 {
            assert_eq!(matches_role(i, 20), i == 3);
            assert!(!matches_role(i, 21));
            assert!(!matches_role(i, gdal_sys::GDALColorInterp::Type::MAX));
        }
    }

    #[test]
    fn naip_accepts_tagged_nir_and_rejects_swir() {
        // Older GDAL releases cannot persist the extended colour roles.
        if gdal::version::version_info("VERSION_NUM")
            .parse::<u32>()
            .unwrap()
            < 3_100_000
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for role in [20, 21] {
            // GCI_NIRBand, GCI_SWIRBand
            let file = dir.path().join(format!("role-{role}.tif"));
            let ds = source(&file);
            let band = ds.rasterband(4).unwrap();
            // SAFETY: this band belongs to the open, writable dataset.
            let status =
                unsafe { gdal_sys::GDALSetRasterColorInterpretation(band.c_rasterband(), role) };
            assert_eq!(status, gdal_sys::CPLErr::CE_None);
            ds.close().unwrap();
            let ds = crate::raster::open_geotiff_only(&file).unwrap();
            let band = ds.rasterband(4).unwrap();
            assert_eq!(color_role(&band), role);
            ds.close().unwrap();
            let result = read(&file, [2, 1], GRID, [1, 0], [1, 1]);
            if role == 20 {
                assert_eq!(result.unwrap(), [vec![13], vec![24], vec![35], vec![211]]);
            } else {
                assert!(result.is_err());
            }
        }
    }
}
