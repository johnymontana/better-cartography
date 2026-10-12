//! Raster archives are generated in the test and checked underneath a
//! vector tile boundary in both the native and a curved map projection.
use carto_core::{
    Bbox, Color, Crs, Layer, Project, RasterSource, RasterStyle, VectorSource, VectorStyle,
};
use carto_data::{
    Database,
    pmtiles::{TileType, test_archives},
    tiles::MERCATOR_WIDTH,
};
use carto_render::{SceneOptions, Viewport, build_scene_with, render_rgba};
use carto_testkit::{golden, tiles};
use std::path::Path;
fn check(crs: &str, extent: Bbox, name: &str) {
    let mut images = Vec::new();
    for z in 0..=3 {
        for x in 0..1 << z {
            for y in 0..1 << z {
                images.push((z, x, y, tiles::png(u32::from(z), x, y, 256)));
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("raster.pmtiles");
    std::fs::write(
        &path,
        test_archives::archive(
            TileType::Png,
            &images,
            serde_json::json!({"attribution":"Fixture"}),
        ),
    )
    .unwrap();
    let db = Database::open_in_memory().unwrap();
    let half_tile = MERCATOR_WIDTH / 4.0;
    db.execute_batch(&format!("CREATE TABLE outline AS SELECT ST_GeomFromText('POLYGON ((-{half_tile} 0, 0 0, 0 {half_tile}, -{half_tile} {half_tile}, -{half_tile} 0))')::GEOMETRY('EPSG:3857') AS geom")).unwrap();
    let mut project = Project::new("PMTiles raster golden");
    project.crs = Crs::parse_auth_string(crs);
    project.layers.push(Layer::raster(
        "PMTiles",
        RasterSource::Pmtiles {
            path_or_url: path.to_string_lossy().into_owned(),
            attribution: Some("Fixture".into()),
        },
        RasterStyle::default_for(4, Some(4)),
    ));
    project.layers.push(Layer::vector("Tile boundary",VectorSource::Table{derived:None,table:"outline".into(),geometry_column:"geom".into(),crs:Crs::parse_auth_string("EPSG:3857")},VectorStyle::from_json(r##"{"rules":[{"name":"outline","symbol":{"layers":[{"type":"stroke","color":"#ffffff","width":2}]}}]}"##).unwrap()));
    let vp = Viewport::fit(extent, 320, 200);
    let scene = build_scene_with(&db, &project, &vp, SceneOptions::default()).unwrap();
    assert!(scene.warnings.is_empty(), "{:?}", scene.warnings);
    let rgba = render_rgba(&scene, 320, 200, Some(Color::WHITE)).unwrap();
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
fn pmtiles_raster_3857_aligns_with_vector_boundary() {
    let h = MERCATOR_WIDTH / 2.0;
    check("EPSG:3857", Bbox::new(-h, -h, h, h), "pmtiles-raster-3857");
}
#[test]
fn pmtiles_raster_8857_warps_with_vector_boundary() {
    check(
        "EPSG:8857",
        Bbox::new(-18e6, -8.5e6, 18e6, 8.5e6),
        "pmtiles-raster-8857",
    );
}
