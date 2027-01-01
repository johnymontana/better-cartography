//! Guarded single-band import of an explicitly selected local chip. Preserve
//! the grid and unsigned values. Never carry executable drivers, external
//! overviews or an upstream palette into the managed package.
use super::*;
use carto_core::Bbox;

pub struct CoverGrid {
    pub extent: Bbox,
    pub lonlat: Bbox,
    pub epsg: u32,
    pub valid: u64,
    pub zero: u64,
    pub missing: u64,
}

pub fn import_cover(
    src: &Path,
    dst: &Path,
    valid: &[bool],
    control: &TerrainReadControl,
) -> Result<CoverGrid> {
    import_grid(src, dst, valid, control, false)
}

/// Digital Earth Africa count_clear uses signed Int16, with -999 as
/// NoData. Preserve every valid count, including zero, in the managed
/// unsigned chip and reserve 65535 exclusively for missing data.
pub fn import_clear_observations(
    src: &Path,
    dst: &Path,
    valid: &[bool],
    control: &TerrainReadControl,
) -> Result<CoverGrid> {
    import_grid(src, dst, valid, control, true)
}

fn import_grid(
    src: &Path,
    dst: &Path,
    valid: &[bool],
    control: &TerrainReadControl,
    clear: bool,
) -> Result<CoverGrid> {
    let _hold = control.reserve_bytes(WORKING_BYTES).map_err(invalid)?;
    let ds = open(src)?;
    let (width, height) = ds.raster_size();
    let gt = ds.geo_transform()?;
    let mut srs = ds.spatial_ref()?;
    let epsg = srs.auth_code()?;
    let band = ds.rasterband(1)?;
    let mask = band.mask_flags()?;
    let (bw, bh) = band.block_size();
    let nodata = band.no_data_value();
    if valid.len() != 65536
        || ds.raster_count() != 1
        || width.saturating_mul(height) > 16_777_216
        || !(1..=16384).contains(&width)
        || !(1..=16384).contains(&height)
        || if clear {
            band.band_type().name() != "Int16"
                || nodata != Some(-999.0)
                || epsg != 6933
                || (gt[1] - 30.).abs() > 1e-8
                || (gt[5] + 30.).abs() > 1e-8
        } else {
            !matches!(
                band.band_type().name().as_str(),
                "Byte" | "UInt8" | "UInt16"
            )
        }
        || band.scale().unwrap_or(1.) != 1.
        || band.offset().unwrap_or(0.) != 0.
        || !gt.iter().all(|x| x.is_finite())
        || gt[1] <= 0.
        || gt[5] >= 0.
        || gt[2] != 0.
        || gt[4] != 0.
        || epsg <= 0
        || srs.auth_name().as_deref() != Some("EPSG")
        || srs.axes_count() != 2
        || !(srs.is_projected() || srs.is_geographic())
        || (!mask.is_all_valid() && !mask.is_nodata())
        || bw.saturating_mul(bh) > 4_194_304
        || !clear
            && nodata.is_some_and(|n| {
                !n.is_finite()
                    || n.fract() != 0.
                    || !(0.0..=65535.).contains(&n)
                    || valid[n as usize]
            })
    {
        return Err(invalid(if clear {
            "Select a 30 m EPSG:6933 Int16 count_clear chip with -999 NoData."
        } else {
            "Select a north-up EPSG GeoTIFF with one raw unsigned band, up to 16 million cells and a NoData value outside the selected domain."
        }));
    }
    projection::reject_dynamic(&srs).map_err(invalid)?;
    let extent = Bbox::new(
        gt[0],
        gt[3] + height as f64 * gt[5],
        gt[0] + width as f64 * gt[1],
        gt[3],
    );
    // Use the unpadded footprint for source evidence. A render-query
    // window deliberately overestimates the grid and can clamp the edges.
    use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform};
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let mut claimed = SpatialRef::from_epsg(epsg as u32)?;
    claimed.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    if claimed != srs || !extent.is_valid() {
        return Err(invalid(
            "The chip's grid does not match its declared EPSG reference.",
        ));
    }
    let mut wgs = SpatialRef::from_epsg(4326)?;
    wgs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let [west, south, east, north] = CoordTransform::new(&srs, &wgs)?.transform_bounds(
        &[extent.min_x, extent.min_y, extent.max_x, extent.max_y],
        63,
    )?;
    let lonlat = Bbox::new(west, south, east, north);
    if !lonlat.is_valid() || west < -180. || east > 180. || south < -90. || north > 90. {
        return Err(invalid(
            "Select a chip wholly inside the longitude and latitude limits.",
        ));
    }
    let mut stats = CoverGrid {
        lonlat,
        extent,
        epsg: epsg as u32,
        zero: 0,
        valid: 0,
        missing: 0,
    };
    let opts = RasterCreationOptions::from_iter(["TILED=YES", "COMPRESS=DEFLATE"]);
    let mut out = DriverManager::get_driver_by_name("GTiff")?
        .create_with_band_type_with_options::<u16, _>(dst, width, height, 1, &opts)?;
    out.set_spatial_ref(&srs)?;
    out.set_geo_transform(&gt)?;
    let mut target = out.rasterband(1)?;
    let nodata = if clear { Some(65535.) } else { nodata };
    target.set_no_data_value(nodata)?;
    for row in (0..height).step_by(64) {
        control.check_cancelled().map_err(invalid)?;
        let pos = (0, row as isize);
        let size = (width, (height - row).min(64));
        let mut data = if clear {
            let values = band.read_as::<i16>(pos, size, size, None)?;
            let pixels = values
                .data()
                .iter()
                .map(|&v| match v {
                    -999 => Ok(u16::MAX),
                    n if n >= 0 => Ok(n as u16),
                    _ => Err(invalid("Unexpected negative clear observation count.")),
                })
                .collect::<Result<Vec<_>>>()?;
            gdal::raster::Buffer::new(size, pixels)
        } else {
            band.read_as::<u16>(pos, size, size, None)?
        };
        for &v in data.data() {
            if Some(f64::from(v)) == nodata {
                stats.missing += 1;
                continue;
            }
            if !valid[usize::from(v)] {
                return Err(invalid(format!(
                    "Value {v} is outside the selected product legend. Check the edition and band."
                )));
            }
            stats.valid += 1;
            stats.zero += u64::from(v == 0);
        }
        target.write(pos, size, &mut data)?;
    }
    if stats.valid == 0 {
        return Err(invalid("The selected band contains only NoData."));
    }
    out.flush_cache()?;
    out.close()?;
    Ok(stats)
}

#[test]
fn land_cover_annual_water_keeps_zero_unobserved_dry_water_and_nodata_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("history.tif");
    let out = dir.path().join("copy.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<u8, _>(&src, 2, 2, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
        .unwrap();
    ds.set_geo_transform(&[0., 0.01, 0., 1., 0., -0.01])
        .unwrap();
    let mut b = ds.rasterband(1).unwrap();
    b.set_no_data_value(Some(255.)).unwrap();
    b.write(
        (0, 0),
        (2, 2),
        &mut Buffer::new((2, 2), vec![0u8, 1, 2, 255]),
    )
    .unwrap();
    ds.close().unwrap();
    let control =
        TerrainReadControl::with_cancellation(64 << 20, std::sync::Arc::default()).unwrap();
    let mut allowed = vec![false; 65536];
    allowed[..4].fill(true);
    let stats = import_cover(&src, &out, &allowed, &control).unwrap();
    assert_eq!((stats.valid, stats.zero, stats.missing), (3, 1, 1));
    let copy = open(&out).unwrap();
    let band = copy.rasterband(1).unwrap();
    assert_eq!(band.no_data_value(), Some(255.));
    assert_eq!(band.read_band_as::<u16>().unwrap().data(), &[0, 1, 2, 255]);
    allowed[255] = true;
    assert!(import_cover(&src, &dir.path().join("ambiguous.tif"), &allowed, &control).is_err());
}
