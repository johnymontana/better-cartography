//! Zoom/export-all fitting uses stored terrain grid metadata, not elevation I/O.
use super::tests::authorable_setup;
use super::*;
use carto_core::{Bbox, RasterSource, VectorSource, VectorStyle};
use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};

fn grid(session: &Session, id: LayerId) -> ProcessingGrid {
    session
        .terrain_document(&id.to_string())
        .unwrap()
        .processing
        .unwrap()
        .grid
}
fn history(session: &Session) -> (Option<String>, Option<String>) {
    (
        session.undo_label().map(str::to_owned),
        session.redo_label().map(str::to_owned),
    )
}
fn remove_test_assets(session: &Session, id: LayerId) {
    let files = session
        .terrain_document(&id.to_string())
        .unwrap()
        .managed_files;
    assert!(!files.is_empty());
    for lease in session.terrain_assets.require(&files).unwrap() {
        std::fs::remove_file(lease.path()).unwrap();
        assert!(!lease.path().exists());
    }
}
#[track_caller]
fn close_bounds(actual: Bbox, expected: Bbox, tolerance: f64) {
    for (a, e) in [actual.min_x, actual.min_y, actual.max_x, actual.max_y]
        .into_iter()
        .zip([
            expected.min_x,
            expected.min_y,
            expected.max_x,
            expected.max_y,
        ])
    {
        assert!((a - e).abs() <= tolerance, "{actual:?} != {expected:?}");
    }
}
// Independent dense GDAL coordinate oracle: no production bounds helper,
// transform_bounds, source opening or terrain display transform is involved.
fn perimeter(grid: &ProcessingGrid, target: u32) -> Vec<[f64; 2]> {
    let mut from = SpatialRef::from_definition(&grid.crs.to_auth_string()).unwrap();
    let mut to = SpatialRef::from_epsg(target).unwrap();
    from.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    to.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let transform = CoordTransform::new(&from, &to).unwrap();
    let width = grid.width as f64 * grid.resolution_m;
    let height = grid.height as f64 * grid.resolution_m;
    let mut points = Vec::new();
    for i in 0..=256 {
        let t = f64::from(i) / 256.;
        for [column, row] in [[t, 0.], [1., t], [1. - t, 1.], [0., 1. - t]] {
            let mut x = [grid.origin[0] + column * width];
            let mut y = [grid.origin[1] - row * height];
            transform.transform_coords(&mut x, &mut y, &mut []).unwrap();
            assert!(x[0].is_finite() && y[0].is_finite());
            points.push([x[0], y[0]]);
        }
    }
    points
}
fn oracle_bounds(points: &[[f64; 2]]) -> Bbox {
    let mut b = Bbox::new(points[0][0], points[0][1], points[0][0], points[0][1]);
    for &[x, y] in points {
        b.min_x = b.min_x.min(x);
        b.min_y = b.min_y.min(y);
        b.max_x = b.max_x.max(x);
        b.max_y = b.max_y.max(y);
    }
    b
}

#[test]
fn terrain_only_deleted_sources_fit_exact_metadata_and_zoom_is_one_undo_step() {
    let (directory, mut session, _controller, id) = authorable_setup();
    session.project.crs = Crs::Epsg { code: 2056 };
    let grid = grid(&session, id);
    assert_eq!(grid.origin, [2_600_000., 1_200_000.]);
    assert_eq!((grid.width, grid.height, grid.resolution_m), (16, 16, 10.));
    remove_test_assets(&session, id);
    drop(directory); // Neither private managed copy nor original DEM remains.
    assert!(session.db.is_none());
    let original = Bbox::new(0., 0., 1., 1.);
    session.set_view_extent(original).unwrap();
    let previous_history = history(&session);
    let previous_project = session.project_json().unwrap();
    // Literal 160 m footprint; padding is 5% of the larger side on each edge.
    let expected = Bbox::new(2_599_992., 1_199_832., 2_600_168., 1_200_008.);
    assert_eq!(session.data_extent().unwrap(), Some(expected));
    assert_eq!(session.project_json().unwrap(), previous_project);
    assert_eq!(history(&session), previous_history);
    assert!(session.zoom_to_all().unwrap());
    assert_eq!(session.view_extent(), expected);
    session.undo().unwrap().unwrap();
    assert_eq!(
        crate::revision::content_json(&session.project_json().unwrap()),
        crate::revision::content_json(&previous_project)
    );
    assert_eq!(session.undo_label(), previous_history.0.as_deref());
    session.redo().unwrap().unwrap();
    assert_eq!(session.view_extent(), expected);
    assert!(session.db.is_none());
}

#[test]
fn nested_terrain_and_real_vector_table_contribute_to_one_all_layer_union() {
    let (_directory, mut session, _controller, id) = authorable_setup();
    session.project.crs = Crs::Epsg { code: 2056 };
    let inner = session.group_layers(&[id.to_string()], "Inner").unwrap();
    let outer = session.group_layers(&[inner.id], "Outer").unwrap();
    // Existing All semantics include hidden layers, including hidden ancestors.
    session.set_layer_visibility(&outer.id, false).unwrap();
    let database = carto_data::Database::open_in_memory().unwrap();
    database
        .execute_batch(
            "CREATE TABLE zoom_control(geom GEOMETRY('EPSG:2056'));\
             INSERT INTO zoom_control VALUES\
             (ST_GeomFromText('POINT(2599800 1199900)')),\
             (ST_GeomFromText('POINT(2599900 1199950)'));",
        )
        .unwrap();
    session.data.set(database.try_clone().unwrap());
    session.db = Some(database);
    session.project.layers.push(Layer::new(
        "Control points",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "zoom_control".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    ));
    // Terrain supplies east/north/south; vectors supply west. The union is
    // 360 by 160 m, so the larger-side 5% pad is 18 m.
    let expected = Bbox::new(2_599_782., 1_199_822., 2_600_178., 1_200_018.);
    assert_eq!(session.data_extent().unwrap(), Some(expected));
    assert!(session.zoom_to_all().unwrap());
    assert_eq!(session.view_extent(), expected);
}

#[test]
fn transformed_terrain_bounds_contain_dense_swiss_perimeter_without_source_reads() {
    let (directory, mut session, _controller, id) = authorable_setup();
    let grid = grid(&session, id);
    remove_test_assets(&session, id);
    drop(directory);
    for code in [3857, 4326] {
        let points = perimeter(&grid, code);
        let expected = oracle_bounds(&points).padded(0.05);
        session.project.crs = Crs::Epsg { code };
        let before = session.project_json().unwrap();
        let before_history = history(&session);
        let actual = session.data_extent().unwrap().unwrap();
        close_bounds(actual, expected, if code == 4326 { 1e-7 } else { 0.01 });
        for [x, y] in points {
            assert!(actual.min_x <= x && x <= actual.max_x);
            assert!(actual.min_y <= y && y <= actual.max_y);
        }
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(history(&session), before_history);
        assert!(session.zoom_to_all().unwrap());
        assert_eq!(session.view_extent(), actual);
        assert!(session.db.is_none());
    }
}

#[test]
fn invalid_or_unresolved_grid_refuses_before_view_or_history_changes() {
    for invalid in ["zero_width", "nonfinite_resolution", "unresolved_legacy"] {
        let (_directory, mut session, _controller, id) = authorable_setup();
        session.project.crs = Crs::Epsg { code: 2056 };
        session
            .set_view_extent(Bbox::new(10., 20., 30., 40.))
            .unwrap();
        let LayerKind::Terrain { document } = &mut session.project.layer_mut(id).unwrap().kind
        else {
            unreachable!()
        };
        match invalid {
            "zero_width" => document.processing.as_mut().unwrap().grid.width = 0,
            "nonfinite_resolution" => {
                document.processing.as_mut().unwrap().grid.resolution_m = f64::INFINITY;
            }
            "unresolved_legacy" => {
                *document = TerrainDocument::from_legacy(
                    RasterSource::File {
                        path: "missing-unresolved-dem.tif".into(),
                        managed: None,
                    },
                    LegacyTerrainPipeline::default(),
                );
                assert!(document.processing.is_none());
            }
            _ => unreachable!(),
        }
        let before = session.view_extent();
        let before_history = history(&session);
        assert!(session.data_extent().is_err(), "{invalid}");
        assert!(session.zoom_to_all().is_err(), "{invalid}");
        assert_eq!(session.view_extent(), before, "{invalid}");
        assert_eq!(history(&session), before_history, "{invalid}");
        assert!(session.db.is_none());
    }
}

#[test]
fn an_empty_document_needs_neither_a_database_nor_a_history_entry_to_fit() {
    let mut session = Session::new("empty bounds");
    let before = session.project_json().unwrap();
    assert_eq!(session.data_extent().unwrap(), None);
    assert!(!session.zoom_to_all().unwrap());
    assert_eq!(session.project_json().unwrap(), before);
    assert!(!session.can_undo());
    assert!(session.db.is_none());
}
