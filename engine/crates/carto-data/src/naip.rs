//! Copy one native-resolution NAIP window. A fourth data band must never
//! become an opacity channel, even on reopening the managed GeoTIFF.
use crate::DataError;
use gdal::raster::{Buffer, ColorInterpretation as CI, RasterCreationOptions};
use gdal::{DriverManager, spatial_ref::SpatialRef};
use std::path::Path;

pub type Channels = [Vec<u8>; 4];
const MAX: usize = 4_194_304;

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
            || !matches!(band.color_interpretation(), CI::Undefined)
                && band.color_interpretation()
                    != [CI::RedBand, CI::GreenBand, CI::BlueBand, CI::Undefined][index]
        {
            return Err(invalid());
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
    for (i, pixels) in channels.into_iter().enumerate() {
        let mut band = ds.rasterband(i + 1)?;
        band.set_color_interpretation(
            [CI::RedBand, CI::GreenBand, CI::BlueBand, CI::Undefined][i],
        )?;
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
