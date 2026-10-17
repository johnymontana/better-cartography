//! #328's scripted agent-tool sequence through the real binary: create a
//! terrain map, refine it, save a preset, reopen it in a new process and
//! export it through `carto capability invoke`: terrain rows followed by
//! `export.raster.run` and its exact file-write approval. Each invoke is its
//! own process, so every step after the first reads the package the previous
//! one saved. Export uses the shared Final map path, including terrain.
//!
//! The same sequence runs on the pinned Tetons DEM window when it has been
//! fetched (`python3 testdata/tetons/fetch.py --fetch tetons-n44w111`), and is skipped
//! otherwise.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

fn carto(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(args)
        .output()
        .expect("run the carto binary")
}

fn ok(output: Output) -> Output {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// `carto capability invoke <package> <row> --args <args>`: the outcome,
/// which must be `success`, and its result.
fn invoke(package: &Path, row: &str, args: Value) -> Value {
    let output = ok(carto(&[
        "capability",
        "invoke",
        package.to_str().unwrap(),
        row,
        "--args",
        &args.to_string(),
    ]));
    let outcome = outcome(row, &output);
    assert_eq!(outcome["outcome"], "success", "{row}: {outcome}");
    outcome["result"].clone()
}

fn outcome(row: &str, output: &Output) -> Value {
    let text = std::str::from_utf8(&output.stdout).unwrap();
    serde_json::from_str(text.lines().last().unwrap())
        .unwrap_or_else(|e| panic!("{row}: {e}: {text}"))
}

/// Approve only this fixture's exact export, using its real pending receipt.
fn invoke_export_approved(package: &Path, png: &Path) {
    const ROW: &str = "export.raster.run";
    let saved = std::fs::read(package.join("project.json")).unwrap();
    let project: Value = serde_json::from_slice(&saved).unwrap();
    let revision = project["revision"].as_u64().unwrap();
    let arguments = json!({"path":png,"format":"png","width":320,"height":200,
        "extent_mode":"all_layers"})
    .to_string();
    let call = [
        "capability",
        "invoke",
        package.to_str().unwrap(),
        ROW,
        "--args",
        &arguments,
    ];
    assert!(!png.exists(), "the fixture must start without an export");
    let pending = carto(&call);
    assert_eq!(pending.status.code(), Some(1));
    let pending = outcome(ROW, &pending);
    assert_eq!(pending["outcome"], "needs_approval", "{pending}");
    assert_eq!(pending["scope"], ROW);
    assert_eq!(pending["effect"], "file_overwrite");
    let approval = pending["approval_id"].as_str().unwrap();
    assert!(!approval.is_empty());
    assert!(!png.exists(), "an unapproved export must publish no file");
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);

    let mut approved_call = call.to_vec();
    approved_call.extend(["--approval", approval]);
    let output = ok(carto(&approved_call));
    let completed = outcome(ROW, &output);
    assert_eq!(completed["outcome"], "success", "{completed}");
    assert_eq!(completed["revision"], revision);
    let result = &completed["result"];
    assert_eq!(result["commit_state"], "committed", "{completed}");
    assert_eq!(result["width"], 320);
    assert_eq!(result["height"], 200);
    assert!(result["diagnostic"].is_null(), "{result}");
    assert!(result["recovery_directory"].is_null(), "{result}");
    assert_eq!(result["file_effect_undoable"], false);
    let path = json!(png);
    assert!(result["files"].as_array().unwrap().contains(&path));
    let job_id = result["job_id"].as_str().unwrap();
    assert!(!job_id.is_empty());
    let job = &result["job"];
    assert_eq!(job["id"], job_id);
    assert_eq!(job["operation_id"], ROW);
    assert_eq!(job["state"], "completed");
    let published = job["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|output| output["path"] == path)
        .expect("the export job must name the actual output");
    assert_eq!(published["published"], true);
    assert!(png.is_file());
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The DEM's import arguments: a managed copy on `crs` at `resolution`
/// metres, heights in metres.
struct Dem {
    path: PathBuf,
    crs: &'static str,
    resolution: f64,
}

/// Create, refine, save, reopen and export; returns the exported PNG.
fn sequence(dir: &Path, dem: &Dem) -> PathBuf {
    let package = dir.join("Agent relief.bcarto");
    ok(carto(&[
        "new",
        package.to_str().unwrap(),
        "--name",
        "Agent relief",
        "--crs",
        dem.crs,
    ]));
    // Create: one terrain layer, as one inline import job.
    let source = json!({"location": {"type": "linked_file", "path": dem.path},
                        "band": 1, "horizontal_crs": null, "vertical_unit": "metres",
                        "expected_revision": null, "tile_selection": null});
    let imported = invoke(
        &package,
        "terrain.layer.import",
        json!({"sources": [source], "copy_into_map": true, "processing_crs": dem.crs,
               "resolution": dem.resolution, "map_scale_denominator": 100000.0,
               "name": "Relief"}),
    );
    let layer = imported["layer"]["id"].as_str().unwrap().to_string();
    assert_eq!(imported["layer"]["kind"], "terrain");
    assert!(imported["job_id"].is_string());
    // Refine: the Swiss generalization starter, a deliberate parameter edit
    // and a hypsometric tint.
    invoke(
        &package,
        "terrain.builtin_preset.apply",
        json!({"layer_id": layer, "name": "swiss-generalization-v1-100000"}),
    );
    let nodes = invoke(&package, "terrain.node.list", json!({"layer_id": layer}));
    assert_eq!(nodes[0]["key"], "bilateral_v1", "{nodes}");
    let smoothing = nodes[0]["id"].as_str().unwrap().to_string();
    let edited = invoke(
        &package,
        "terrain.node.set_parameter",
        json!({"layer_id": layer, "node_id": smoothing, "key": "spatial_sigma_m",
               "value": {"kind": "number", "value": 20.0}}),
    );
    assert_eq!(edited["operation"]["spatial_sigma_m"], 20.0);
    let blend = nodes
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["key"] == "scale_blend_shade_v1")
        .unwrap()["id"]
        .clone();
    let tinted = invoke(
        &package,
        "terrain.tint.add",
        json!({"layer_id": layer, "shade": {"input": "node", "id": blend},
               "elevation": {"input": "original_elevation"}, "strength": 0.6}),
    );
    assert_eq!(tinted["nodes"].as_array().unwrap().len(), 8);
    let checked = invoke(
        &package,
        "terrain.pipeline.check",
        json!({"layer_id": layer, "pipeline": tinted}),
    );
    assert_eq!(checked, json!([]), "the refined graph is valid on its grid");
    invoke(
        &package,
        "terrain.preset.save",
        json!({"layer_id": layer, "name": "agent-relief"}),
    );
    // Reopen (a new process): the same graph, scale and preset.
    let reopened = invoke(&package, "terrain.pipeline.get", json!({"layer_id": layer}));
    assert_eq!(reopened, tinted, "the reopened pipeline is the refined one");
    let summary = invoke(&package, "terrain.layer.get", json!({"layer_id": layer}));
    assert_eq!(summary["document"]["map_scale_denominator"], 100000.0);
    assert_eq!(summary["diagnostics"], json!([]));
    let presets = invoke(&package, "terrain.preset.list", json!({}));
    assert_eq!(presets[0]["id"], "agent-relief");
    assert_eq!(presets[0]["pipeline"], tinted);
    let verified = invoke(
        &package,
        "terrain.source.verify",
        json!({"layer_id": layer}),
    );
    assert_eq!(verified["ready"], true, "{verified}");
    // Export through the same capability and approval path the agent uses.
    let png = dir.join("relief.png");
    invoke_export_approved(&package, &png);
    png
}

/// Not blank: the export drew the relief (more than one distinct colour).
fn assert_drew_relief(png: &Path) {
    let image = carto_testkit::golden::read_png(png).unwrap();
    assert_eq!((image.width, image.height), (320, 200));
    let mut colours: Vec<&[u8]> = image.rgba.chunks_exact(4).collect();
    colours.sort_unstable();
    colours.dedup();
    assert!(
        colours.len() > 16,
        "{}: {} distinct colours",
        png.display(),
        colours.len()
    );
}

#[test]
fn agent_tool_sequence_creates_refines_saves_reopens_and_exports_terrain() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gradient.tif");
    carto_data::raster::test_rasters::write_gradient(&path);
    let png = sequence(
        dir.path(),
        &Dem {
            path,
            crs: "EPSG:3857",
            resolution: 20_000.,
        },
    );
    assert_drew_relief(&png);
}

#[test]
fn agent_tool_sequence_on_the_tetons_window() {
    let dem = repo().join("testdata/downloads/tetons/tetons-n44w111.tif");
    if !dem.is_file() {
        eprintln!(
            "skipped agent_tool_sequence_on_the_tetons_window: run `python3 testdata/tetons/fetch.py --fetch tetons-n44w111`"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let png = sequence(
        dir.path(),
        &Dem {
            path: dem,
            crs: "EPSG:26912",
            resolution: 30.,
        },
    );
    assert_drew_relief(&png);
}
