// Shared real managed-source fixture for CLI/FFI export adapters. This helper
// prepares through Session, then saves the same durable package each adapter
// opens. No adapter-side pipeline, coordinate or color implementation exists.
use carto_session::{
    Session, TerrainSourceOwnership,
    terrain::{
        Crs, PIPELINE_VERSION, TerrainGridRequest, TerrainImportSpec, TerrainInput, TerrainNode,
        TerrainNodeId, TerrainOperation, TerrainPipeline, TerrainReadControl, TerrainSourceRequest,
        TerrainTintStop, VerticalUnit, initial_preprocessing,
    },
};
use std::path::Path;

pub fn create(package: &Path, raster: &Path) -> (Session, String) {
    carto_data::raster::test_rasters::write_gradient(raster);
    let mut session = Session::new("Export adapters");
    session.set_crs("EPSG:3857").unwrap();
    let mut source = TerrainSourceRequest::linked(raster.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let prepared = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: TerrainSourceOwnership::ManagedCopy,
                processing: TerrainGridRequest::SourceExtent {
                    crs: Crs::Epsg { code: 3857 },
                    resolution_m: 20_000.,
                },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: 25_000.,
                pipeline: None,
                parent: None,
                index: None,
            },
            TerrainReadControl::new(256 << 20).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = session
        .commit_terrain_import(prepared, "Managed relief")
        .unwrap()
        .id;
    let node = TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation: TerrainOperation::TintV1 {
            elevation: TerrainInput::OriginalElevation,
            reference_m: 0.,
            stepped: false,
            stops: vec![
                TerrainTintStop {
                    elevation_m: 0.,
                    srgb: [1., 0., 0., 0.5],
                },
                TerrainTintStop {
                    elevation_m: 512.,
                    srgb: [0., 0., 1., 1.],
                },
            ],
        },
    };
    session
        .set_terrain_pipeline(
            &id,
            TerrainPipeline {
                version: PIPELINE_VERSION,
                output: TerrainInput::Node { id: node.id },
                nodes: vec![node],
            },
        )
        .unwrap();
    session.set_layer_opacity(&id, 0.65).unwrap();
    session.zoom_to_all().unwrap();
    session.save_package(package).unwrap();
    std::fs::remove_file(raster).unwrap();
    (session, id)
}

pub fn raster_options() -> carto_session::RasterExportOptions {
    carto_session::RasterExportOptions {
        format: carto_session::RasterFormat::Png,
        size: carto_session::ExportSize::Pixels {
            width: 65,
            height: 67,
            dpi: 150.,
        },
        bits: 8,
        background: None,
        world_file: true,
        extent: None,
    }
}

pub fn shared_png(session: &Session, path: &Path) {
    use carto_session::map_export::{ExportCommitState, MapExportControl};
    let control = MapExportControl::new().unwrap();
    let prepared = session
        .capture_map_export(raster_options().into(), &control)
        .unwrap()
        .prepare()
        .unwrap();
    let result = session
        .finish_map_export(prepared)
        .unwrap()
        .run(path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
}
