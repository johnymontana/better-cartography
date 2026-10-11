//! Native CRS serialization must not erase the metadata used by preparation's
//! dynamic-frame/epoch guard. These are actual saved/reopened GeoTIFFs, not
//! SpatialRef-only tests that bypass the source inspection boundary.
mod terrain_support;

use carto_core::{
    Crs,
    terrain::{ProcessingGrid, VerticalUnit},
};
use carto_data::terrain::{
    StatsMode, TerrainPrepareRequest, TerrainResolver, TerrainSourceRequest,
    inspect_elevation_source, prepare_elevation_sources,
};
use carto_terrain::{TerrainReadControl, TerrainReadError};
use gdal::{Dataset, DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::path::Path;

fn raster(path: &Path, epsg: u32, epoch: Option<f64>) {
    let srs = SpatialRef::from_epsg(epsg).unwrap();
    if let Some(epoch) = epoch {
        unsafe { gdal_sys::OSRSetCoordinateEpoch(srs.to_c_hsrs(), epoch) };
    }
    let mut dataset = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(path, 8, 8, 1)
        .unwrap();
    dataset.set_spatial_ref(&srs).unwrap();
    dataset
        .set_geo_transform(&if epsg == 32631 {
            [500_000.0, 10.0, 0.0, 5_200_000.0, 0.0, -10.0]
        } else {
            [2.99, 0.01, 0.0, 47.0, 0.0, -0.01]
        })
        .unwrap();
    dataset
        .rasterband(1)
        .unwrap()
        .write((0, 0), (8, 8), &mut Buffer::new((8, 8), vec![10.0f32; 64]))
        .unwrap();
    dataset.close().unwrap();
    let reopened = Dataset::open(path).unwrap().spatial_ref().unwrap();
    assert_eq!(
        unsafe { gdal_sys::OSRGetCoordinateEpoch(reopened.to_c_hsrs()) },
        epoch.unwrap_or(0.0),
        "fixture must retain its coordinate epoch across native file I/O"
    );
}

fn request(path: &Path) -> TerrainSourceRequest {
    let mut request = TerrainSourceRequest::linked(path.to_str().unwrap());
    request.vertical_unit = Some(VerticalUnit::Metres);
    request
}

fn preparation(request: TerrainSourceRequest) -> TerrainPrepareRequest {
    TerrainPrepareRequest {
        sources: vec![request],
        grid: ProcessingGrid {
            crs: Crs::Epsg { code: 32631 },
            origin: [500_000.0, 5_200_000.0],
            resolution_m: 10.0,
            width: 4,
            height: 4,
        },
        preprocessing: terrain_support::preprocessing(),
    }
}

#[test]
fn native_dynamic_frame_survives_inspection_and_preparation_refuses_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("itrf2014.tif");
    raster(&path, 7912, None);
    let original = std::fs::read(&path).unwrap();
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let resolver = TerrainResolver::default();
    let info =
        inspect_elevation_source(&request(&path), &resolver, StatsMode::None, &control).unwrap();
    let definition = info.source.horizontal_crs.unwrap().to_auth_string();
    assert!(definition.starts_with("GEOGCRS["));
    assert!(definition.contains("DYNAMIC[FRAMEEPOCH[2010]]"));
    let error =
        prepare_elevation_sources(&preparation(request(&path)), &resolver, &control).unwrap_err();
    assert!(matches!(&error, TerrainReadError::InvalidTransform(_)));
    assert!(error.to_string().contains("dynamic"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn native_coordinate_epoch_is_rejected_before_wkt_export_or_crs_override() {
    let directory = tempfile::tempdir().unwrap();
    for epsg in [4326, 32631] {
        let path = directory.path().join(format!("epoch-{epsg}.tif"));
        raster(&path, epsg, Some(2020.0));
        let original = std::fs::read(&path).unwrap();
        for override_crs in [None, Some(Crs::Epsg { code: epsg })] {
            let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
            let resolver = TerrainResolver::default();
            let mut request = request(&path);
            request.horizontal_crs = override_crs;
            let inspect_error =
                inspect_elevation_source(&request, &resolver, StatsMode::None, &control)
                    .unwrap_err();
            let prepare_error =
                prepare_elevation_sources(&preparation(request), &resolver, &control).unwrap_err();
            for error in [inspect_error, prepare_error] {
                assert!(matches!(&error, TerrainReadError::InvalidTransform(_)));
                assert!(error.to_string().contains("epoch-tagged"), "{error}");
            }
            assert_eq!(control.used_bytes(), 0);
        }
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }
}

#[test]
fn native_untagged_wgs84_ensemble_is_retained_and_can_be_prepared() {
    let directory = tempfile::tempdir().unwrap();
    for epsg in [4326, 32631] {
        let path = directory.path().join(format!("wgs84-{epsg}.tif"));
        raster(&path, epsg, None);
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let resolver = TerrainResolver::default();
        let info = inspect_elevation_source(&request(&path), &resolver, StatsMode::None, &control)
            .unwrap();
        let definition = info.source.horizontal_crs.unwrap().to_auth_string();
        assert!(definition.contains("ENSEMBLE["), "{definition}");
        assert!(!definition.contains("DYNAMIC["), "{definition}");
        let prepared =
            prepare_elevation_sources(&preparation(request(&path)), &resolver, &control).unwrap();
        let operation = &prepared.sources()[0]
            .source
            .preparation
            .as_ref()
            .unwrap()
            .horizontal_operation;
        assert!(operation.source_crs.to_auth_string().contains("ENSEMBLE["));
        assert_eq!(operation.source_epoch, None);
        drop(prepared);
        assert_eq!(control.used_bytes(), 0);
    }
}
