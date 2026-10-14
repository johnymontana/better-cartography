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
