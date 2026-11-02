use super::*;
use carto_core::Bbox;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

fn control() -> TerrainReadControl {
    TerrainReadControl::new(256 * 1024 * 1024).unwrap()
}
fn grid(extent: [f64; 4], resolution: [f64; 2]) -> RasterGrid {
    RasterGrid {
        crs: Crs::WEB_MERCATOR,
        origin: [extent[0], extent[3]],
        resolution,
        extent: Bbox::new(extent[0], extent[1], extent[2], extent[3]),
    }
}
fn recipe() -> RasterPreparation {
    RasterPreparation {
        grid: grid([0., 0., 4., 4.], [1., 1.]),
        bands: vec![1],
        meaning: RasterMeaning::Categorical,
        resampling: None,
        output_type: RasterSampleType::Float64,
        output_nodata: RasterMissing::Nan,
        values: RasterValueMode::PreserveRaw,
        alpha: RasterAlphaPolicy::Separate,
        allow_rounding: false,
        polygon_wkt: None,
    }
}
fn source(path: &Path, void: bool) {
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<i16, _>(path, 4, 4, 2)
        .unwrap();
    ds.set_geo_transform(&[0., 1., 0., 4., 0., -1.]).unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
        .unwrap();
    let mut data: Vec<_> = (-3..13).collect();
    if void {
        data[9] = -9999;
    }
    for (n, values) in [data, (0..16).map(|i| i % 4).collect()]
        .into_iter()
        .enumerate()
    {
        let mut band = ds.rasterband(n + 1).unwrap();
        band.write((0, 0), (4, 4), &mut Buffer::new((4, 4), values))
            .unwrap();
        band.set_no_data_value(Some(-9999.)).unwrap();
        if n == 0 {
            band.set_scale(2.).unwrap();
            band.set_offset(-10.).unwrap();
            band.set_description("scaled heights").unwrap();
        }
    }
    ds.close().unwrap();
}
fn pixels(file: &Path, n: usize) -> Vec<f64> {
    Dataset::open(file)
        .unwrap()
        .rasterband(n)
        .unwrap()
        .read_band_as::<f64>()
        .unwrap()
        .into_shape_and_vec()
        .1
}

#[test]
fn raster_preparation_keeps_ordered_scaled_bands_zero_negative_and_mask_holes() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.tif");
    source(&src, true);
    let mut spec = recipe();
    spec.bands = vec![2, 1];
    spec.grid = grid([1., 1., 4., 4.], [1., 1.]);
    spec.polygon_wkt = Some("POLYGON ((1 1,4 1,4 4,1 4,1 1),(2 2,2 3,3 3,3 2,2 2))".into());
    let c = control();
    let p = RasterPreparationPlan::inspect(&src, spec, &c).unwrap();
    let file = p.execute(dir.path(), u64::MAX, &c, &|_| {}).unwrap();
    assert_eq!(file.samples[0].valid, 8);
    assert_eq!(file.samples[1].valid, 7);
    let a = pixels(&file.file, 1);
    let b = pixels(&file.file, 2);
    for (given, want) in a.iter().zip([1., 2., 3., 1., f64::NAN, 3., 1., 2., 3.]) {
        assert!(*given == want || given.is_nan() && want.is_nan());
    }
    for (given, want) in b
        .iter()
        .zip([-2., -1., 0., 2., f64::NAN, 4., f64::NAN, 7., 8.])
    {
        assert!(*given == want || given.is_nan() && want.is_nan());
    }
    let ds = Dataset::open(&file.file).unwrap();
    assert_eq!(ds.geo_transform().unwrap(), [1., 1., 0., 4., 0., -1.]);
    assert_eq!(ds.spatial_ref().unwrap().auth_code().unwrap(), 3857);
    let band = ds.rasterband(2).unwrap();
    assert_eq!(band.scale(), Some(2.));
    assert_eq!(band.offset(), Some(-10.));
    assert_eq!(band.description().unwrap(), "scaled heights");
    assert!(band.no_data_value().unwrap().is_nan());
}

#[test]
fn raster_preparation_explicit_bilinear_quantization_and_refusals_leave_private_staging_clean() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.tif");
    source(&src, false);
    let stage = dir.path().join("stage");
    fs::create_dir(&stage).unwrap();
    let mut spec = recipe();
    spec.meaning = RasterMeaning::Continuous;
    spec.grid = grid([1.5, 1.5, 2.5, 2.5], [1., 1.]);
    let c = control();
    assert!(RasterPreparationPlan::inspect(&src, spec.clone(), &c).is_err());
    spec.resampling = Some(RasterInterpolation::Bilinear);
    spec.output_type = RasterSampleType::Int16;
    spec.output_nodata = RasterMissing::Value { value: -9999. };
    let p = RasterPreparationPlan::inspect(&src, spec.clone(), &c).unwrap();
    assert!(p.execute(&stage, 0, &c, &|_| {}).is_err());
    assert!(p.execute(&stage, u64::MAX, &c, &|_| {}).is_err());
    assert_eq!(fs::read_dir(&stage).unwrap().count(), 0);
    spec.allow_rounding = true;
    let p = RasterPreparationPlan::inspect(&src, spec.clone(), &c).unwrap();
    let prepared = p.execute(&stage, u64::MAX, &c, &|_| {}).unwrap();
    // (source 2 + 3 + 6 + 7) / 4 = 4.5, explicitly rounded to 5.
    assert_eq!(pixels(&prepared.file, 1), vec![5.]);
    assert_eq!(
        (
            prepared.samples[0].rounded,
            prepared.samples[0].max_rounding_error
        ),
        (1, 0.5)
    );
    drop(prepared);
    spec.output_nodata = RasterMissing::Value { value: 5. };
    let collision = RasterPreparationPlan::inspect(&src, spec, &c).unwrap();
    assert!(
        collision
            .execute(&stage, u64::MAX, &c, &|_| {})
            .err()
            .unwrap()
            .to_string()
            .contains("collides")
    );
    assert_eq!(fs::read_dir(&stage).unwrap().count(), 0);
    let stopped = control();
    assert!(
        p.execute(&stage, u64::MAX, &stopped, &|_| stopped.cancel())
            .is_err()
    );
    assert_eq!(fs::read_dir(&stage).unwrap().count(), 0);
    fs::write(&src, b"new snapshot").unwrap();
    assert!(p.check_source(&c).is_err());
    assert!(p.execute(&stage, u64::MAX, &c, &|_| {}).is_err());
    assert_eq!(fs::read_dir(&stage).unwrap().count(), 0);
}

#[test]
fn raster_preparation_mixed_crs_matches_independent_mercator_and_existing_nodata_fixture() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/catalog-fixtures/raster/dem-nodata.tif");
    let x = |lon: f64| 6378137. * lon.to_radians();
    let y = |lat: f64| {
        6378137.
            * (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.)
                .tan()
                .ln()
    };
    let mut spec = recipe();
    let bounds = [x(10.01), y(50.01), x(10.04), y(50.04)];
    spec.grid = grid(
        bounds,
        [(bounds[2] - bounds[0]) / 3., (bounds[3] - bounds[1]) / 3.],
    );
    let c = control();
    let p = RasterPreparationPlan::inspect(&src, spec, &c).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = p.execute(dir.path(), u64::MAX, &c, &|_| {}).unwrap();
    for (got, want) in pixels(&out.file, 1).into_iter().zip([
        141.,
        142.,
        143.,
        151.,
        f64::NAN,
        153.,
        161.,
        162.,
        163.,
    ]) {
        assert!(
            got == want || got.is_nan() && want.is_nan(),
            "{got} expected {want}"
        );
    }
    assert_eq!(p.info.bands[0].units, "metre");
    assert_eq!(out.samples[0].missing, 1);
}

#[test]
fn raster_preparation_separates_presentation_alpha_and_preserves_internal_validity_masks() {
    let dir = tempfile::tempdir().unwrap();
    let c = control();
    for has_alpha in [false, true] {
        let src = dir
            .path()
            .join(if has_alpha { "alpha.tif" } else { "mask.tif" });
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<u8, _>(&src, 3, 1, if has_alpha { 2 } else { 1 })
            .unwrap();
        ds.set_geo_transform(&[0., 1., 0., 1., 0., -1.]).unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
            .unwrap();
        let mut values = ds.rasterband(1).unwrap();
        values
            .write((0, 0), (3, 1), &mut Buffer::new((3, 1), vec![0, 10, 20]))
            .unwrap();
        if has_alpha {
            let mut a = ds.rasterband(2).unwrap();
            a.set_color_interpretation(ColorInterpretation::AlphaBand)
                .unwrap();
            a.write(
                (0, 0),
                (3, 1),
                &mut Buffer::new((3, 1), vec![255u8, 0, 128]),
            )
            .unwrap();
        } else {
            values.create_mask_band(true).unwrap();
            values
                .open_mask_band()
                .unwrap()
                .write(
                    (0, 0),
                    (3, 1),
                    &mut Buffer::new((3, 1), vec![255u8, 0, 255]),
                )
                .unwrap();
        }
        ds.close().unwrap();
        let mut spec = recipe();
        spec.grid = grid([0., 0., 3., 1.], [1., 1.]);
        for policy in [RasterAlphaPolicy::Separate, RasterAlphaPolicy::Coverage] {
            spec.alpha = policy;
            let p = RasterPreparationPlan::inspect(&src, spec.clone(), &c);
            if !has_alpha && policy == RasterAlphaPolicy::Coverage {
                assert!(p.is_err());
                continue;
            }
            let p = p.unwrap();
            let out = p.execute(dir.path(), u64::MAX, &c, &|_| {}).unwrap();
            let samples = pixels(&out.file, 1);
            assert_eq!(samples[0], 0.);
            assert_eq!(samples[2], 20.);
            if has_alpha && policy == RasterAlphaPolicy::Separate {
                assert_eq!(samples[1], 10.);
            } else {
                assert!(samples[1].is_nan(), "{samples:?}");
            }
        }
    }
}

#[test]
fn raster_preparation_applies_scale_once_and_refuses_mixed_snapshot_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("scale.tif");
    source(&src, true);
    let mut spec = recipe();
    spec.values = RasterValueMode::ApplyScaleOffset;
    let c = control();
    let mut p = RasterPreparationPlan::inspect(&src, spec, &c).unwrap();
    let out = p.execute(dir.path(), u64::MAX, &c, &|_| {}).unwrap();
    let a = pixels(&out.file, 1);
    assert_eq!(&a[..4], &[-16., -14., -12., -10.]);
    assert!(a[9].is_nan());
    let ds = Dataset::open(&out.file).unwrap();
    let band = ds.rasterband(1).unwrap();
    assert_eq!(band.scale().unwrap_or(1.), 1.);
    assert_eq!(band.offset().unwrap_or(0.), 0.);
    p.info.source_affine[0] += 1.;
    let err = p
        .execute(dir.path(), u64::MAX, &c, &|_| {})
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("differs from the reviewed plan"), "{err}");
    fs::write(src.with_extension("tif.aux.xml"), "<PAMDataset/>").unwrap();
    assert!(p.check_source(&c).is_err());
}

#[test]
fn raster_preparation_cancels_a_large_active_warp_and_refuses_missing_transform_resources() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.tif");
    source(&src, false);
    let stage = dir.path().join("stage");
    fs::create_dir(&stage).unwrap();
    let mut spec = recipe();
    spec.grid = grid([0., 0., 4., 4.], [1. / 1024., 1. / 1024.]);
    let ctl = control();
    let mut p = RasterPreparationPlan::inspect(&src, spec, &ctl).unwrap();
    assert_eq!(p.info.grid.size, [4096, 4096]);
    let progressed = std::cell::Cell::new(false);
    let result = p.execute(&stage, u64::MAX, &ctl, &|fraction| {
        if fraction > 0.01 && fraction < 0.7 {
            progressed.set(true);
            ctl.cancel();
        }
    });
    assert!(progressed.get() && result.is_err());
    assert_eq!(fs::read_dir(&stage).unwrap().count(), 0);

    // A recorded mandatory transformation grid is unavailable locally. No alternative
    // operation, zero fill or network download can publish the requested raster.
    p.info
        .operation
        .grids
        .push(carto_core::terrain::TerrainProjectionResource {
            name: "unavailable-analytical-grid.tif".into(),
            sha256: "0".repeat(64),
            managed_file: None,
        });
    let e = p
        .execute(&stage, u64::MAX, &control(), &|_| {})
        .err()
        .unwrap();
    assert!(e.to_string().contains("unavailable"), "{e}");
    assert_eq!(fs::read_dir(stage).unwrap().count(), 0);
}
