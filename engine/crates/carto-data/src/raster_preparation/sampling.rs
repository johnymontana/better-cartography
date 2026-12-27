//! Inspect authoritative vector point coordinates. Unlike image resampling,
//! any missing neighbour with positive bilinear weight breaks a measurement.
use super::*;
use carto_core::{
    Bbox,
    raster_sampling::{MAX_SAMPLE_ROWS, MissingSample, SampleOptions},
};
use gdal::raster::RasterBand;

pub type Reading = std::result::Result<f64, MissingSample>;
pub struct Readings {
    pub input: RasterSourceFacts,
    pub operation: Option<ResolvedHorizontalOperation>,
    pub values: Vec<Reading>,
}

pub fn sample_points(
    path: &Path,
    options: &SampleOptions,
    point_crs: &Crs,
    points: &[Option<[f64; 2]>],
    control: &TerrainReadControl,
) -> Result<Readings> {
    if points.len() > MAX_SAMPLE_ROWS {
        return Err(invalid("Sample at most 4096 points at once"));
    }
    options.validate().map_err(invalid)?;
    let _reservation = control.reserve_bytes(WORKING_BYTES).map_err(invalid)?;
    let _single = ThreadConfig::set("GDAL_NUM_THREADS", "1");
    let ds = open(path)?;
    let input = facts(&ds)?;
    let band = input
        .bands
        .get(options.band as usize - 1)
        .filter(|b| !b.alpha)
        .ok_or_else(|| invalid("Choose an existing non-alpha band"))?;
    let source = Crs::Epsg { code: input.epsg };
    let gt = input.affine;
    let operation = if point_crs == &source {
        None
    } else {
        let coverage = Bbox::new(
            gt[0],
            gt[3] + gt[5] * f64::from(input.size[1]),
            gt[0] + gt[1] * f64::from(input.size[0]),
            gt[3],
        );
        let area = projection::locate_bounds(&source, coverage).map_err(invalid)?;
        Some(
            projection::resolve_in_area(
                point_crs,
                &source,
                control,
                area,
                projection::Selection::WholeExtent,
            )
            .map_err(invalid)?
            .0,
        )
    };
    let projection = operation
        .as_ref()
        .map(|op| projection::Projection::open(op, input.affine, control))
        .transpose()
        .map_err(invalid)?;
    let bands = [options.band];
    let mut tiles = windows::Windows::for_bands(&ds, &input, &bands, Some(options.sampling));
    let raw_band = ds.rasterband(options.band as usize)?;
    let mut values = Vec::with_capacity(points.len());
    for point in points {
        control.check_cancelled().map_err(invalid)?;
        let value = (|| {
            let [x, y] = point.ok_or(MissingSample::MissingGeometry)?;
            if !x.is_finite()
                || !y.is_finite()
                || (*point_crs == Crs::WGS84 && (x.abs() > 180. || y.abs() > 90.))
            {
                return Err(MissingSample::TransformFailure);
            }
            let raster = if let Some(projection) = &projection {
                projection
                    .processing_to_source([x, y])
                    .map_err(|_| MissingSample::TransformFailure)?
            } else {
                [(x - gt[0]) / gt[1], (y - gt[3]) / gt[5]]
            };
            if !raster.iter().all(|v| v.is_finite()) {
                return Err(MissingSample::TransformFailure);
            }
            let raw = read(&mut tiles, &raw_band, input.size, raster, options.sampling)?;
            let result = if options.scaling == RasterScaling::Apply {
                raw * band.scale + band.offset
            } else {
                raw
            };
            if !result.is_finite() {
                return Err(MissingSample::NonFinite);
            }
            Ok(result)
        })();
        values.push(value);
    }
    Ok(Readings {
        input,
        operation,
        values,
    })
}

fn read(
    tiles: &mut windows::Windows<'_>,
    band: &RasterBand<'_>,
    [width, height]: [u32; 2],
    [x, y]: [f64; 2],
    method: RasterSampling,
) -> Reading {
    let mut pixel = |i: i64, j: i64| {
        if i < 0 || j < 0 || i >= i64::from(width) || j >= i64::from(height) {
            return Err(MissingSample::OutsideCoverage);
        }
        // Sparse TIFF blocks can be silently returned as zero by RasterIO.
        // Test physical coverage first. The selected GTiff band is live,
        // offsets are inside its i32 dimensions and the optional percentage
        // output pointer is null as permitted by GDALGetDataCoverageStatus.
        const EMPTY: i32 = 4;
        // SAFETY: see bounds and handle lifetime above.
        let coverage = unsafe {
            gdal_sys::GDALGetDataCoverageStatus(
                band.c_rasterband(),
                i as i32,
                j as i32,
                1,
                1,
                0,
                std::ptr::null_mut(),
            )
        };
        if coverage & EMPTY != 0 {
            return Err(MissingSample::MissingTile);
        }
        let samples = tiles
            .pixel(i, j)
            .map_err(|_| MissingSample::MissingTile)?
            .ok_or(MissingSample::Nodata)?;
        Ok(samples[0])
    };
    if x < 0. || y < 0. || x >= f64::from(width) || y >= f64::from(height) {
        return Err(MissingSample::OutsideCoverage);
    }
    if method == RasterSampling::Nearest {
        return pixel(x.floor() as i64, y.floor() as i64);
    }
    // Snap round-off at exactly co-located centres. In particular a valid
    // boundary centre must not acquire a 1e-14 contribution outside the tile.
    let centre = |v: f64| {
        let p = v - 0.5;
        if (p - p.round()).abs() <= 1e-10 {
            p.round()
        } else {
            p
        }
    };
    let (x, y) = (centre(x), centre(y));
    let (dx, dy) = (x - x.floor(), y - y.floor());
    let (x, y) = (x.floor() as i64, y.floor() as i64);
    let mut value = 0.;
    for (i, wx) in [(x, 1. - dx), (x + 1, dx)] {
        for (j, wy) in [(y, 1. - dy), (y + 1, dy)] {
            let weight = wx * wy;
            if weight > 0. {
                value += weight * pixel(i, j)?;
            }
        }
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{LayerId, raster_sampling::FieldCollision};
    use std::sync::Arc;
    fn fixture(path: &Path) -> SampleOptions {
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<i16, _>(path, 3, 2, 1)
            .unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
            .unwrap();
        ds.set_geo_transform(&[0., 1., 0., 2., 0., -1.]).unwrap();
        {
            let mut b = ds.rasterband(1).unwrap();
            b.set_no_data_value(Some(-9999.)).unwrap();
            b.set_scale(0.5).unwrap();
            b.set_offset(10.).unwrap();
            b.write(
                (0, 0),
                (3, 2),
                &mut Buffer::new((3, 2), vec![0i16, 2, -9999, -2, 8, 10]),
            )
            .unwrap();
        }
        ds.close().unwrap();
        SampleOptions {
            raster: LayerId::new(),
            band: 1,
            sampling: RasterSampling::Nearest,
            scaling: RasterScaling::Preserve,
            prefix: "dem".into(),
            collision: FieldCollision::Reject,
        }
    }
    fn control() -> TerrainReadControl {
        TerrainReadControl::with_cancellation(64 << 20, Arc::default()).unwrap()
    }

    #[test]
    fn points_keep_valid_zero_and_distinguish_gaps() {
        use MissingSample::*;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("samples.tif");
        let mut options = fixture(&src);
        let points = [
            Some([0., 2.]),
            Some([1.5, 1.5]),
            Some([2.5, 1.5]),
            Some([0.5, 0.5]),
            Some([3., 1.]),
            Some([0., 0.]),
            None,
            Some([1., 99.]),
        ];
        let result = sample_points(&src, &options, &Crs::WGS84, &points, &control()).unwrap();
        assert_eq!(
            result.values,
            [
                Ok(0.),
                Ok(2.),
                Err(Nodata),
                Ok(-2.),
                Err(OutsideCoverage),
                Err(OutsideCoverage),
                Err(MissingGeometry),
                Err(TransformFailure)
            ]
        );
        options.sampling = RasterSampling::Bilinear;
        options.scaling = RasterScaling::Apply;
        let points = [
            Some([0.5, 1.5]),
            Some([1., 1.]),
            Some([2., 1.]),
            Some([0.25, 0.5]),
            Some([2.5, 0.5]),
        ];
        let result = sample_points(&src, &options, &Crs::WGS84, &points, &control()).unwrap();
        assert_eq!(
            result.values,
            [Ok(10.), Ok(11.), Err(Nodata), Err(OutsideCoverage), Ok(15.)]
        );
        let projected = sample_points(
            &src,
            &options,
            &Crs::WEB_MERCATOR,
            &[Some([111_319.490_793_273_57, 111_325.142_866_385_1])],
            &control(),
        )
        .unwrap();
        assert!(projected.operation.is_some());
        assert!((projected.values[0].unwrap() - 11.).abs() < 1e-9);
    }

    #[test]
    fn missing_sparse_tile_never_becomes_valid_zero() {
        let dir = tempfile::tempdir().unwrap();
        let options = fixture(&dir.path().join("base.tif"));
        let src = dir.path().join("sparse.tif");
        let creation = RasterCreationOptions::from_iter([
            "TILED=YES",
            "BLOCKXSIZE=16",
            "BLOCKYSIZE=16",
            "SPARSE_OK=TRUE",
        ]);
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type_with_options::<u8, _>(&src, 32, 16, 1, &creation)
            .unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
            .unwrap();
        ds.set_geo_transform(&[0., 1., 0., 16., 0., -1.]).unwrap();
        ds.rasterband(1)
            .unwrap()
            .write((0, 0), (16, 16), &mut Buffer::new((16, 16), vec![3u8; 256]))
            .unwrap();
        ds.close().unwrap();
        let readings = sample_points(
            &src,
            &options,
            &Crs::WGS84,
            &[Some([8., 8.]), Some([24., 8.])],
            &control(),
        )
        .unwrap();
        assert_eq!(readings.values, [Ok(3.), Err(MissingSample::MissingTile)]);
    }
}
