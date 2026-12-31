//! tetons-fixture-pack@1: the labelled Swiss-style relief map built through
//! `Session` matches the committed golden. Skips (and passes) when the DEM
//! window has not been fetched; see docs/qa/tetons-fixture/README.md.
#[path = "../examples/support/tetons_map.rs"]
mod tetons_map;

use carto_testkit::golden;
use tetons_map::{GOLDEN, HEIGHT, LAYERS, SKIP, WIDTH};

#[test]
fn tetons_relief_map_matches_its_golden() {
    if !tetons_map::dem_path().is_file() {
        eprintln!("{SKIP}");
        return;
    }
    let gpu = carto_terrain::executor::TerrainExecutor::new(
        carto_terrain::executor::Backend::RequireMetal,
        0,
    );
    if !gpu.metal_available() {
        assert!(
            std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|value| value != "1"),
            "Metal required for Tetons golden: {:?}",
            gpu.metal_unavailable_reason()
        );
        eprintln!("skipped Tetons Metal golden: no usable Metal device; CPU parity remains #513");
        return;
    }
    let Some(session) = tetons_map::build().unwrap() else {
        eprintln!("{SKIP}");
        return;
    };
    let layers = session.list_layers();
    let names: Vec<_> = layers.iter().map(|layer| layer.name.as_str()).collect();
    assert_eq!(names, LAYERS.map(|(name, _)| name), "drawing order");
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("tetons-relief.png");
    let written = tetons_map::export(&session, &path, false).unwrap();
    assert_eq!(
        (written.layout.width, written.layout.height),
        (WIDTH, HEIGHT)
    );
    assert!(
        written
            .warnings
            .iter()
            .all(|warning| warning.contains("found no room")),
        "unexpected export warnings: {:?}",
        written.warnings
    );
    let actual = golden::read_png(&path).unwrap();
    golden::assert_png(
        &tetons_map::golden_dir(),
        GOLDEN,
        &actual.rgba,
        WIDTH,
        HEIGHT,
    );
}

#[test]
fn jenny_lake_matches_an_independently_projected_dem_control() {
    use carto_session::scene_surface::SceneWindow;
    use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};

    let Some(mut session) = tetons_map::build().unwrap() else {
        eprintln!("{SKIP}");
        return;
    };
    let layer = session.terrain_scenes().sources[0].layer_id.clone();
    let scene = session
        .create_terrain_scene(&layer, "Jenny Lake", None, None, session.revision())
        .unwrap();
    let revision = session.revision();
    let overview = session
        .inspect_scene_surface(&scene.scene_id, None, revision)
        .unwrap();
    assert_eq!(
        (overview.grid_crs.as_str(), overview.resolution_m),
        ("EPSG:26912", 30.)
    );
    assert!(overview.width <= 257 && overview.height <= 257 && overview.stride > 1);

    // Independent native transform and nearest source pixel on the flat
    // water surface. Compare a retained overview point and its native cell.
    let src = gdal::Dataset::open(tetons_map::dem_path()).unwrap();
    let mut utm = SpatialRef::from_epsg(26912).unwrap();
    let mut nad = src.spatial_ref().unwrap();
    for crs in [&mut utm, &mut nad] {
        crs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    }
    let mut x = [-110.728];
    let mut y = [43.765];
    CoordTransform::new(&nad, &utm)
        .unwrap()
        .transform_coords(&mut x, &mut y, &mut [])
        .unwrap();
    let step = overview.resolution_m * f64::from(overview.stride);
    let col = ((x[0] - overview.easting_m) / step).round() as u32;
    let row = ((overview.northing_m - y[0]) / step).round() as u32;
    let sample = SceneWindow {
        x: overview.x + col * overview.stride,
        y: overview.y + row * overview.stride,
        width: 1,
        height: 1,
    };
    let detail = session
        .inspect_scene_surface(&scene.scene_id, Some(sample), revision)
        .unwrap();
    let i = (row * overview.width + col) as usize;
    assert_eq!(detail.heights_m[0], overview.heights_m[i]);
    assert_eq!(&detail.rgba[..], &overview.rgba[i * 4..i * 4 + 4]);
    x[0] = detail.easting_m;
    y[0] = detail.northing_m;
    CoordTransform::new(&utm, &nad)
        .unwrap()
        .transform_coords(&mut x, &mut y, &mut [])
        .unwrap();
    let t = src.geo_transform().unwrap();
    let pixel = (
        ((x[0] - t[0]) / t[1]).floor() as isize,
        ((y[0] - t[3]) / t[5]).floor() as isize,
    );
    let point = src
        .rasterband(1)
        .unwrap()
        .read_as::<f32>(pixel, (1, 1), (1, 1), None)
        .unwrap();
    assert!((point.data()[0] - detail.heights_m[0].unwrap()).abs() < 0.1);
    assert_eq!(session.revision(), revision);
}
