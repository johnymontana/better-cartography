//! tetons-fixture-pack@1: run docs/qa/tetons-fixture/recipe.sh against the
//! actual `carto` binary and compare its PNG with the golden the `Session`
//! builder (carto-session tests/tetons_map.rs) is held to. Skips (and passes)
//! when the DEM window has not been fetched.
use std::{
    path::{Path, PathBuf},
    process::Command,
};

use carto_testkit::golden;

const WIDTH: u32 = 800;
const HEIGHT: u32 = 1000;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

#[test]
fn cli_recipe_renders_the_labelled_relief_map_golden() {
    if !repo()
        .join("testdata/downloads/tetons/tetons-n44w111.tif")
        .is_file()
    {
        eprintln!(
            "skipped tetons recipe: run `python3 testdata/tetons/fetch.py --fetch tetons-n44w111`"
        );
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
    let out = tempfile::tempdir().unwrap();
    let run = Command::new("bash")
        .arg(repo().join("docs/qa/tetons-fixture/recipe.sh"))
        .arg(out.path())
        .env("CARTO", env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .output()
        .expect("run the recipe");
    assert!(
        run.status.success(),
        "recipe failed:\n{}\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let receipt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.path().join("receipt.json")).unwrap()).unwrap();
    let steps = receipt["steps"].as_array().unwrap();
    assert!(steps.iter().all(|step| step["exit"] == 0));
    let argv = |step: &serde_json::Value| -> Vec<String> {
        step["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_owned())
            .collect()
    };
    // Only existing subcommands; nothing edits project.json.
    for step in steps {
        let argv = argv(step);
        assert!(
            argv.iter().all(|a| !a.ends_with("project.json")),
            "{argv:?}"
        );
    }
    let layers: Vec<_> = receipt["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap().split_whitespace().nth(1).unwrap())
        .collect();
    assert_eq!(layers, ["Relief", "Lakes", "Rivers", "Towns"]);
    let grid = &receipt["observed_grid"];
    assert_eq!(grid["crs"]["code"], 26912);
    assert_eq!(grid["resolution_m"], 30.0);

    let png = golden::read_png(&out.path().join("tetons-relief.png")).unwrap();
    assert_eq!((png.width, png.height), (WIDTH, HEIGHT));
    golden::assert_png(
        &repo().join("engine/crates/carto-render/tests/golden"),
        "tetons-relief",
        &png.rgba,
        WIDTH,
        HEIGHT,
    );

    let svg = std::fs::read_to_string(out.path().join("tetons-relief.svg")).unwrap();
    for name in ["Relief", "Lakes", "Rivers", "Towns"] {
        assert!(
            svg.contains(&format!("id=\"{name}\""))
                || svg.contains(&format!("data-name=\"{name}\"")),
            "one Illustrator layer group for {name}"
        );
    }
    for town in ["Jackson", "Colter Bay Village", "Moose"] {
        assert!(svg.contains(&format!(">{town}<")), "editable label {town}");
    }
}
