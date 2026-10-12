//! Deterministic loopback tiles underneath a vector tile outline, including
//! reprojection. No public tile service is contacted by these goldens.
use std::path::Path;

use carto_core::{
    Bbox, Color, Crs, Layer, Project, RasterSource, RasterStyle, VectorSource, VectorStyle,
};
use carto_data::{Database, xyz::WEB_MERCATOR_HALF_WORLD};
use carto_render::{SceneOptions, Viewport, build_scene_with, render_rgba};
use carto_testkit::{golden, tiles};

fn check(crs: &str, extent: Bbox, name: &str) {
    let server = tiles::TileServer::start(|path| {
        let (z, x, y) = tiles::coordinates(path)?;
        (z <= 4 && x < 1 << z && y < 1 << z).then(|| ("image/png", tiles::png(z, x, y, 256)))
    });
    let db = Database::open_in_memory().unwrap();
    let half_tile = WEB_MERCATOR_HALF_WORLD / 2.0;
    db.execute_batch(&format!(
        "CREATE TABLE outline AS SELECT ST_GeomFromText('POLYGON ((-{half_tile} 0, 0 0, 0 {half_tile}, -{half_tile} {half_tile}, -{half_tile} 0))')::GEOMETRY('EPSG:3857') AS geom"
    )).unwrap();
    let mut project = Project::new("XYZ golden");
    project.crs = Crs::parse_auth_string(crs);
    project.layers.push(Layer::raster(
        "XYZ",
        RasterSource::Xyz {
            url: server.url("/{z}/{x}/{y}.png"),
            min_zoom: 0,
            max_zoom: 4,
            tile_size: 256,
            subdomains: vec![],
            attribution: Some("Fixture".into()),
        },
        RasterStyle::default_for(4, Some(4)),
    ));
    project.layers.push(Layer::vector("Tile boundary", VectorSource::Table {
        table: "outline".into(), geometry_column: "geom".into(), crs: Crs::parse_auth_string("EPSG:3857"),
        derived: None,
    }, VectorStyle::from_json(r##"{"rules":[{"name":"outline","symbol":{"layers":[{"type":"stroke","color":"#ffffff","width":2}]}}]}"##).unwrap()));
    let viewport = Viewport::fit(extent, 320, 200);
    let cache = tempfile::tempdir().unwrap();
    let scene = build_scene_with(
        &db,
        &project,
        &viewport,
        SceneOptions {
            package_dir: Some(cache.path().to_path_buf()),
            ..SceneOptions::default()
        },
    )
    .unwrap();
    let rgba = render_rgba(&scene, 320, 200, Some(Color::WHITE)).unwrap();
    assert!(!server.requests().is_empty());
    assert!(rgba.chunks_exact(4).any(|p| p[0] != p[1]));
    golden::assert_png(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden"),
        name,
        &rgba,
        320,
        200,
    );
}

#[test]
fn xyz_3857_aligns_with_vector_tile_boundary() {
    let half = WEB_MERCATOR_HALF_WORLD;
    check("EPSG:3857", Bbox::new(-half, -half, half, half), "xyz-3857");
}

#[test]
fn xyz_8857_warps_basemap_and_vector_together() {
    check(
        "EPSG:8857",
        Bbox::new(-18_000_000.0, -8_500_000.0, 18_000_000.0, 8_500_000.0),
        "xyz-8857",
    );
}
