use super::*;
use carto_core::LayerId;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn fixture(path: &Path) -> RasterRequest {
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<i16, _>(path, 3, 2, 2)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
        .unwrap();
    ds.set_geo_transform(&[0., 1., 0., 2., 0., -1.]).unwrap();
    for (i, values) in [vec![0i16, 2, -9999, -2, 8, 10], vec![5, 6, 7, 8, 9, 10]]
        .into_iter()
        .enumerate()
    {
        let mut b = ds.rasterband(i + 1).unwrap();
        b.set_no_data_value(Some(-9999.)).unwrap();
        if i == 0 {
            b.set_scale(0.5).unwrap();
            b.set_offset(10.).unwrap();
        }
        b.write((0, 0), (3, 2), &mut Buffer::new((3, 2), values))
            .unwrap();
    }
    ds.close().unwrap();
    RasterRequest {
        source: LayerId::new(),
        name: "Cutout".into(),
        bands: vec![2, 1],
        target_epsg: 4326,
        origin: [0., 2.],
        resolution: [1., 1.],
        size: [3, 2],
        polygon: None,
        categorical: true,
        resampling: None,
        datatype: RasterPrecision::Int16,
        scaling: RasterScaling::Preserve,
        nodata: -1.,
        write_mask: true,
    }
}
fn control() -> TerrainReadControl {
    TerrainReadControl::with_cancellation(64 << 20, Arc::new(AtomicBool::new(false))).unwrap()
}

#[test]
fn raster_mask_keeps_zero_negative_order_and_georeferencing() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("input.tif"), dir.path().join("crop.tif"));
    let mut r = fixture(&src);
    r.polygon = Some(vec![[0., 0.], [2., 0.], [3., 2.], [0., 2.]]);
    let report = prepare(&src, &dst, &r, &control(), |_, _| {}).unwrap();
    assert_eq!(report.valid_pixels, 4);
    assert_eq!(report.ranges, [[5., 9.], [-2., 8.]]);
    let out = Dataset::open(dst).unwrap();
    assert_eq!(out.geo_transform().unwrap(), [0., 1., 0., 2., 0., -1.]);
    assert_eq!(out.spatial_ref().unwrap().auth_code().unwrap(), 4326);
    let first = out.rasterband(1).unwrap();
    let second = out.rasterband(2).unwrap();
    assert_eq!(
        first.read_band_as::<i16>().unwrap().data(),
        &[5, 6, -1, 8, 9, -1]
    );
    assert_eq!(
        second.read_band_as::<i16>().unwrap().data(),
        &[0, 2, -1, -2, 8, -1]
    );
    assert_eq!(second.scale(), Some(0.5));
    assert_eq!(second.offset(), Some(10.));
    assert!(first.mask_flags().unwrap().is_per_dataset());
    assert_eq!(
        first
            .open_mask_band()
            .unwrap()
            .read_band_as::<u8>()
            .unwrap()
            .data(),
        &[255, 255, 0, 255, 255, 0]
    );
}

#[test]
fn raster_interpolation_rounding_and_reprojection_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("input.tif");
    let mut r = fixture(&src);
    r.resampling = Some(RasterSampling::Bilinear);
    assert!(r.validate().is_err());
    r.categorical = false;
    r.scaling = RasterScaling::Apply;
    r.size = [1, 1];
    r.resolution = [2., 2.];
    let dst = dir.path().join("bilinear.tif");
    let out = prepare(&src, &dst, &r, &control(), |_, _| {}).unwrap();
    assert_eq!(out.ranges, [[7., 7.], [11., 11.]]);
    r.resolution = [2., 1.];
    let rounded = prepare(
        &src,
        &dir.path().join("quantized.tif"),
        &r,
        &control(),
        |_, _| {},
    )
    .unwrap();
    assert_eq!(rounded.rounded_samples, 2);
    assert_eq!(rounded.max_error, 0.5);
    r.target_epsg = 3857;
    r.origin = [0., 111_325.142_866_385_1];
    r.resolution = [111_319.490_793_273_57, 111_325.142_866_385_1];
    r.resampling = Some(RasterSampling::Nearest);
    let projected = prepare(
        &src,
        &dir.path().join("projected.tif"),
        &r,
        &control(),
        |_, _| {},
    )
    .unwrap();
    assert!(projected.operation.is_some());
    assert_eq!(projected.ranges, [[8., 8.], [9., 9.]]);
}

#[test]
fn raster_rejects_collisions_and_cancels_between_tiles() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("input.tif");
    let mut r = fixture(&src);
    r.nodata = 0.;
    assert!(
        prepare(&src, &dir.path().join("bad.tif"), &r, &control(), |_, _| {})
            .err()
            .unwrap()
            .to_string()
            .contains("collides")
    );
    r.nodata = -1.;
    r.size = [8192, 2048];
    r.resolution = [3. / 8192., 2. / 2048.];
    let stop = Arc::new(AtomicBool::new(false));
    let ctrl = TerrainReadControl::with_cancellation(64 << 20, stop.clone()).unwrap();
    let mut tiles = 0;
    assert!(
        prepare(&src, &dir.path().join("staged.tif"), &r, &ctrl, |_, _| {
            tiles += 1;
            stop.store(true, Ordering::Release);
        })
        .is_err()
    );
    assert_eq!(tiles, 1);
}

#[test]
fn alpha_masks_zero_without_overwriting_valid_zero() {
    let dir = tempfile::tempdir().unwrap();
    let mut r = fixture(&dir.path().join("base.tif"));
    let path = dir.path().join("alpha.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<u8, _>(&path, 3, 2, 2)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
        .unwrap();
    ds.set_geo_transform(&r.affine()).unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (3, 2),
            &mut Buffer::new((3, 2), vec![0u8, 3, 6, 8, 9, 11]),
        )
        .unwrap();
    {
        let mut alpha = ds.rasterband(2).unwrap();
        alpha
            .set_color_interpretation(ColorInterpretation::AlphaBand)
            .unwrap();
        alpha
            .write(
                (0, 0),
                (3, 2),
                &mut Buffer::new((3, 2), vec![255u8, 0, 128, 255, 255, 0]),
            )
            .unwrap();
    }
    ds.close().unwrap();
    assert!(validate_input(&inspect(&path).unwrap(), &r).is_err());
    r.bands = vec![1];
    r.write_mask = false;
    let dst = dir.path().join("alpha-output.tif");
    let report = prepare(&path, &dst, &r, &control(), |_, _| {}).unwrap();
    assert_eq!(report.valid_pixels, 4);
    let out = Dataset::open(dst).unwrap();
    assert_eq!(
        out.rasterband(1)
            .unwrap()
            .read_band_as::<i16>()
            .unwrap()
            .data(),
        &[0, -1, 6, 8, 9, -1]
    );
}
