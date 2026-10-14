//! Shared terrain fixtures for the crate's tests (#328): the 16 × 16
//! EPSG:2056 gradient GeoTIFF the terrain tests import, its import spec, a
//! small read budget and a session holding one imported terrain layer.
use super::*;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::path::Path;

/// A 16 × 16 Float32 GeoTIFF in EPSG:2056 at 10 m: heights -50 to 205
/// metres, rising row by row.
pub(crate) fn gradient_geotiff(path: &Path) {
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(path, 16, 16, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (16, 16),
            &mut Buffer::new((16, 16), (0..256).map(|i| i as f32 - 50.).collect()),
        )
        .unwrap();
    ds.close().unwrap();
}

/// A managed-copy import of `path` in metres onto its own extent at 10 m.
pub(crate) fn import_spec(path: &Path) -> TerrainImportSpec {
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    TerrainImportSpec {
        sources: vec![source],
        ownership: TerrainSourceOwnership::ManagedCopy,
        processing: TerrainGridRequest::SourceExtent {
            crs: Crs::Epsg { code: 2056 },
            resolution_m: 10.,
        },
        preprocessing: initial_preprocessing(),
        map_scale_denominator: INITIAL_MAP_SCALE_DENOMINATOR,
        pipeline: None,
        parent: None,
        index: None,
    }
}

/// A 32 MiB read control.
pub(crate) fn read_control() -> TerrainReadControl {
    TerrainReadControl::new(32 * 1024 * 1024).unwrap()
}

/// A session with the gradient imported as terrain layer "Relief", the
/// directory holding the source, and the layer's id.
pub(crate) fn terrain_session() -> (tempfile::TempDir, Session, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    let mut s = Session::new("terrain");
    let prepared = s
        .snapshot_terrain_import(import_spec(&path), read_control())
        .unwrap()
        .prepare()
        .unwrap();
    let layer = s.commit_terrain_import(prepared, "Relief").unwrap();
    (dir, s, layer.id)
}
