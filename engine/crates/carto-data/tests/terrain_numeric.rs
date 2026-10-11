//! Raw numeric fixtures: expectations derive from literal source samples, never
//! from a production resampler or GDAL's approximate statistics cache.
use carto_core::terrain::{TerrainNodata, VerticalReference, VerticalUnit};
use carto_data::terrain::{
    StatsMode, TerrainResolver, TerrainSourceRequest, inspect_elevation_source,
};
use carto_terrain::TerrainReadControl;
use gdal::DriverManager;
use gdal::raster::{Buffer, GdalType};
use gdal::spatial_ref::SpatialRef;
use std::path::Path;

fn raster<T: GdalType + Copy>(path: &Path, values: Vec<T>) -> gdal::Dataset {
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<T, _>(path, values.len(), 1, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000.0, 10.0, 0.0, 1_200_000.0, 0.0, -10.0])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (values.len(), 1),
            &mut Buffer::new((values.len(), 1), values),
        )
        .unwrap();
    ds
}
fn request(path: &Path, unit: VerticalUnit) -> TerrainSourceRequest {
    let mut r = TerrainSourceRequest::linked(path.to_str().unwrap());
    r.vertical_unit = Some(unit);
    r
}
fn inspect(r: &TerrainSourceRequest) -> carto_data::terrain::TerrainSourceInfo {
    inspect_elevation_source(
        r,
        &TerrainResolver::default(),
        StatsMode::Full,
        &TerrainReadControl::new(16 * 1024 * 1024).unwrap(),
    )
    .unwrap()
}

#[test]
fn raw_nodata_precedes_scale_offset_then_vertical_units_without_datum_claim() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("feet.tif");
    let ds = raster(&path, vec![-9999_i16, -2, 0, 4]);
    {
        let mut band = ds.rasterband(1).unwrap();
        band.set_no_data_value(Some(-9999.0)).unwrap();
        band.set_scale(2.5).unwrap();
        band.set_offset(100.0).unwrap();
    }
    ds.close().unwrap();
    let info = inspect(&request(&path, VerticalUnit::InternationalFeet));
    assert_eq!(info.source.band.nodata, TerrainNodata::Value(-9999.0));
    assert_eq!(info.source.band.scale, 2.5);
    assert_eq!(info.source.band.offset, 100.0);
    assert_eq!(
        info.source.band.vertical_reference,
        VerticalReference::Unknown
    );
    let stats = info.statistics.unwrap();
    assert_eq!(stats.sampled_positions, 4);
    assert_eq!(stats.valid_samples, 3);
    assert!((stats.minimum_metres.unwrap() - 28.956).abs() < 1e-10);
    assert!((stats.maximum_metres.unwrap() - 33.528).abs() < 1e-10);
    assert!((stats.mean_metres.unwrap() - 30.988).abs() < 1e-10);
    let survey = inspect(&request(&path, VerticalUnit::UsSurveyFeet))
        .statistics
        .unwrap();
    assert!((survey.minimum_metres.unwrap() - 95.0 * 1200.0 / 3937.0).abs() < 1e-10);
    assert_ne!(survey.minimum_metres, Some(28.956));
}

#[test]
fn exact_unsigned_64_bit_nodata_does_not_erase_adjacent_valid_integer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("uint64.tif");
    let ds = raster(&path, vec![u64::MAX, u64::MAX - 1, 0, 1]);
    ds.rasterband(1)
        .unwrap()
        .set_no_data_value_u64(Some(u64::MAX))
        .unwrap();
    ds.close().unwrap();
    let info = inspect(&request(&path, VerticalUnit::Metres));
    assert_eq!(info.source.band.nodata, TerrainNodata::UInt64(u64::MAX));
    let stats = info.statistics.unwrap();
    assert_eq!(
        stats.valid_samples, 3,
        "converting raw u64 to f64 before nodata comparison loses MAX-1"
    );
    assert_eq!(stats.minimum_metres, Some(0.0));
    assert_eq!(stats.maximum_metres, Some((u64::MAX - 1) as f64));
}

#[test]
fn exact_signed_64_bit_nodata_does_not_erase_adjacent_valid_integer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("int64.tif");
    let ds = raster(&path, vec![i64::MIN, i64::MIN + 1, 0, -1]);
    ds.rasterband(1)
        .unwrap()
        .set_no_data_value_i64(Some(i64::MIN))
        .unwrap();
    ds.close().unwrap();
    let info = inspect(&request(&path, VerticalUnit::Metres));
    assert_eq!(info.source.band.nodata, TerrainNodata::Int64(i64::MIN));
    let stats = info.statistics.unwrap();
    assert_eq!(
        stats.valid_samples, 3,
        "converting raw i64 to f64 before nodata comparison loses MIN+1"
    );
    assert_eq!(stats.minimum_metres, Some((i64::MIN + 1) as f64));
    assert_eq!(stats.maximum_metres, Some(0.0));
}

#[test]
fn nonfinite_raw_values_are_invalid_but_zero_and_negative_heights_are_valid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("float64.tif");
    let ds = raster(
        &path,
        vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -42.0, 0.0, 42.0],
    );
    ds.rasterband(1)
        .unwrap()
        .set_no_data_value(Some(f64::NAN))
        .unwrap();
    ds.close().unwrap();
    let info = inspect(&request(&path, VerticalUnit::Metres));
    assert_eq!(info.source.band.nodata, TerrainNodata::Nan);
    let stats = info.statistics.unwrap();
    assert_eq!(stats.valid_samples, 3);
    assert_eq!(
        (stats.minimum_metres, stats.maximum_metres),
        (Some(-42.0), Some(42.0))
    );
    // A stable streaming mean may round during normalization; use a bound
    // scaled to the largest input rather than require one summation order.
    assert!(stats.mean_metres.unwrap().abs() <= 42.0 * f64::EPSILON);
}

#[test]
fn gdal_mask_is_validity_and_not_a_special_zero_height() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mask.tif");
    let previous =
        gdal::config::get_thread_local_config_option("GDAL_TIFF_INTERNAL_MASK", "__unset__")
            .unwrap();
    gdal::config::set_thread_local_config_option("GDAL_TIFF_INTERNAL_MASK", "YES").unwrap();
    let ds = raster(&path, vec![1000_i16, -3, 0, 4]);
    {
        let mut band = ds.rasterband(1).unwrap();
        band.create_mask_band(true).unwrap();
        band.open_mask_band()
            .unwrap()
            .write(
                (0, 0),
                (4, 1),
                &mut Buffer::new((4, 1), vec![0_u8, 255, 255, 255]),
            )
            .unwrap();
    }
    ds.close().unwrap();
    if previous == "__unset__" {
        gdal::config::clear_thread_local_config_option("GDAL_TIFF_INTERNAL_MASK").unwrap();
    } else {
        gdal::config::set_thread_local_config_option("GDAL_TIFF_INTERNAL_MASK", &previous).unwrap();
    }
    assert!(
        !dir.path().join("mask.tif.msk").exists(),
        "numeric validity fixture must use a pinned internal mask"
    );
    let stats = inspect(&request(&path, VerticalUnit::Metres))
        .statistics
        .unwrap();
    assert_eq!(stats.valid_samples, 3);
    assert_eq!(stats.minimum_metres, Some(-3.0));
    assert_eq!(stats.maximum_metres, Some(4.0));
    assert!((stats.mean_metres.unwrap() - 1.0 / 3.0).abs() < 1e-12);
}

#[test]
fn all_missing_source_has_no_invented_statistics_or_height_range() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.tif");
    let ds = raster(&path, vec![-9999_i16; 4]);
    ds.rasterband(1)
        .unwrap()
        .set_no_data_value(Some(-9999.0))
        .unwrap();
    ds.close().unwrap();
    let stats = inspect(&request(&path, VerticalUnit::Metres))
        .statistics
        .unwrap();
    assert_eq!(stats.valid_samples, 0);
    assert_eq!(
        (
            stats.minimum_metres,
            stats.maximum_metres,
            stats.mean_metres
        ),
        (None, None, None)
    );
}

#[test]
fn missing_units_and_crs_remain_unresolved_until_explicitly_supplied() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unreferenced.tif");
    let ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 4, 4, 1)
        .unwrap();
    ds.close().unwrap();
    let request = TerrainSourceRequest::linked(path.to_str().unwrap());
    let info = inspect(&request);
    assert_eq!(info.source.horizontal_crs, None);
    assert_eq!(info.source.band.vertical_unit, VerticalUnit::Unknown);
    assert_eq!(info.statistics, None);
    assert!(!info.warnings.is_empty());
}

#[test]
fn explicit_band_selection_and_sample_count_are_not_silently_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bands.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<i16, _>(&path, 4, 4, 2)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000.0, 10.0, 0.0, 1_200_000.0, 0.0, -10.0])
        .unwrap();
    for (number, value) in [(1, 11), (2, -17)] {
        ds.rasterband(number)
            .unwrap()
            .write((0, 0), (4, 4), &mut Buffer::new((4, 4), vec![value; 16]))
            .unwrap();
    }
    ds.close().unwrap();
    let mut r = request(&path, VerticalUnit::Metres);
    r.band = 2;
    let info = inspect_elevation_source(
        &r,
        &TerrainResolver::default(),
        StatsMode::Sampled { max_samples: 3 },
        &TerrainReadControl::new(16 * 1024 * 1024).unwrap(),
    )
    .unwrap();
    let stats = info.statistics.unwrap();
    assert_eq!(stats.sampled_positions, 3);
    assert_eq!(stats.mean_metres, Some(-17.0));
    r.band = 3;
    assert!(
        inspect_elevation_source(
            &r,
            &TerrainResolver::default(),
            StatsMode::None,
            &TerrainReadControl::new(16 * 1024 * 1024).unwrap()
        )
        .is_err()
    );
}
