//! Exercise the real argument parser/process and compare its durable edits with
//! the shared session contract. Starting from the same imported snapshot keeps
//! every layer/source/node ID exact; no UUID or manifest normalization is used.
use carto_core::terrain::{TerrainOperation, TerrainPreset};
use carto_session::{
    Session, TerrainSourceOwnership,
    terrain::{
        Crs, TerrainGridRequest, TerrainImportSpec, TerrainSettings, TerrainSourceRequest,
        TerrainSummary, VerticalUnit, initial_preprocessing,
    },
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn run(package: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(["terrain", "project"])
        .arg(package)
        .args(args)
        .output()
        .expect("run actual carto binary")
}
fn success(package: &Path, args: &[&str]) -> String {
    let output = run(package, args);
    assert!(
        output.status.success(),
        "carto terrain project {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let raster = dir.path().join("gradient.tif");
    carto_data::raster::test_rasters::write_gradient(&raster);
    let package = dir.path().join("terrain.bcarto");
    Session::new("CLI terrain").save_package(&package).unwrap();
    let mut source = TerrainSourceRequest::linked(raster.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let spec = TerrainImportSpec {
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
    };
    let spec_path = dir.path().join("import.json");
    fs::write(&spec_path, serde_json::to_vec_pretty(&spec).unwrap()).unwrap();
    let id = success(
        &package,
        &[
            "add",
            "--spec",
            spec_path.to_str().unwrap(),
            "--name",
            "CLI relief",
        ],
    )
    .trim()
    .to_owned();
    assert!(!id.is_empty());
    (dir, package, raster, id)
}
fn assert_shared(package: &Path, shared: &Session) {
    let bytes = fs::read_to_string(package.join("project.json")).unwrap();
    assert_eq!(bytes, shared.project_json().unwrap());
    let reopened = Session::open_package(package).unwrap();
    assert_eq!(reopened.project_json().unwrap(), bytes);
}
fn files(package: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, path: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out)
            } else {
                out.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut result = BTreeMap::new();
    walk(package, package, &mut result);
    result
}

#[test]
fn retouch_cli_replays_the_exact_shared_stroke_and_refuses_invalid_files_atomically() {
    use carto_core::terrain::{
        RETOUCH_VERSION, TerrainBrushMode, TerrainBrushV1, TerrainEditPoint, TerrainRetouchId,
        TerrainStrokeV1,
    };
    let (dir, package, raster, layer) = fixture();
    let initial = Session::open_package(&package)
        .unwrap()
        .terrain_document(&layer)
        .unwrap();
    let physical: BTreeMap<_, _> = initial
        .source_managed_files
        .iter()
        .map(|file| {
            (
                file.path.clone(),
                fs::read(package.join(&file.path)).unwrap(),
            )
        })
        .collect();
    let shade = initial
        .pipeline
        .nodes
        .iter()
        .find(|node| matches!(node.operation, TerrainOperation::Classic { .. }))
        .unwrap()
        .id
        .0
        .to_string();
    let id = success(&package, &["retouch-add", &layer, "--shade", &shade])
        .trim()
        .to_owned();
    let edits = TerrainRetouchId(id.parse().unwrap());
    let mut shared = Session::open_package(&package).unwrap();
    fs::remove_file(raster).unwrap();
    let stroke = TerrainStrokeV1 {
        version: RETOUCH_VERSION,
        mode: TerrainBrushMode::Lighten,
        brush: TerrainBrushV1 {
            radius_m: 40_000.,
            hardness: 0.5,
            strength: 0.5,
        },
        points: vec![
            TerrainEditPoint { x: 2560, y: 2560 },
            TerrainEditPoint { x: 12800, y: 8192 },
        ],
    };
    let file = dir.path().join("stroke.json");
    fs::write(&file, serde_json::to_vec(&stroke).unwrap()).unwrap();
    let control = carto_session::terrain::TerrainReadControl::new(64 << 20).unwrap();
    let gesture = shared.begin_terrain_stroke(&layer, edits).unwrap();
    let prepared = shared
        .capture_terrain_stroke(gesture, &stroke, &control)
        .unwrap()
        .prepare()
        .unwrap();
    shared.preview_terrain_stroke(prepared).unwrap();
    shared.commit_terrain_stroke(gesture).unwrap();
    success(
        &package,
        &["retouch-stroke", &layer, &id, file.to_str().unwrap()],
    );
    assert_shared(&package, &shared);
    for (path, bytes) in &physical {
        assert_eq!(fs::read(package.join(path)).unwrap(), *bytes);
    }
    // Both adapters now consume the retained artwork through the immutable
    // Final export worker. The original raster is already deleted above.
    let painted = retouch_export_parity(&package, &shared, &layer, dir.path(), "painted");
    let before = files(&package);
    let mut invalid = stroke;
    invalid.brush.hardness = 1.5;
    fs::write(&file, serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert!(
        !run(
            &package,
            &["retouch-stroke", &layer, &id, file.to_str().unwrap()]
        )
        .status
        .success()
    );
    assert_eq!(files(&package), before);
    shared
        .set_terrain_retouch_enabled(&layer, edits, false)
        .unwrap();
    success(&package, &["retouch-enable", &layer, &id, "false"]);
    assert_shared(&package, &shared);
    let disabled = retouch_export_parity(&package, &shared, &layer, dir.path(), "disabled");
    assert_ne!(
        painted, disabled,
        "parity must observe actual artwork, not two empty exports"
    );
    shared.reset_terrain_retouch(&layer, edits).unwrap();
    success(&package, &["retouch-reset", &layer, &id]);
    assert_shared(&package, &shared);
}

fn retouch_export_parity(
    package: &Path,
    session: &Session,
    layer: &str,
    directory: &Path,
    suffix: &str,
) -> Vec<u8> {
    use carto_session::map_export::{
        ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions,
    };
    let before = files(package);
    let expected = directory.join(format!("session-{suffix}.png"));
    let c = MapExportControl::from_terrain(
        carto_session::terrain::TerrainReadControl::new(256 << 20).unwrap(),
    );
    let options = MapExportOptions {
        size: carto_session::ExportSize::Pixels {
            width: 64,
            height: 64,
            dpi: 150.,
        },
        extent: session.data_extent().unwrap(),
        terrain_layer: Some(layer.parse().unwrap()),
        format: MapExportFormat::Raster {
            format: carto_session::RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: true,
        },
    };
    let result = session
        .finish_map_export(
            session
                .capture_map_export(options, &c)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap()
        .run(&expected, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    let actual = directory.join(format!("cli-{suffix}.png"));
    let output = Command::new(env!("CARGO_BIN_EXE_carto"))
        .arg("export")
        .arg(package)
        .arg("--out")
        .arg(&actual)
        .args([
            "--width",
            "64",
            "--height",
            "64",
            "--dpi",
            "150",
            "--extent",
            "all",
            "--terrain-layer",
            layer,
            "--transparent",
            "--world-file",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected_pixels = carto_testkit::golden::read_png(&expected).unwrap().rgba;
    let actual_pixels = carto_testkit::golden::read_png(&actual).unwrap().rgba;
    assert_eq!(actual_pixels, expected_pixels);
    assert!(actual_pixels.chunks_exact(4).any(|p| p[3] > 0));
    for extension in ["pgw", "prj"] {
        assert_eq!(
            fs::read(actual.with_extension(extension)).unwrap(),
            fs::read(expected.with_extension(extension)).unwrap()
        );
    }
    assert_eq!(files(package), before);
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);
    actual_pixels
}

#[test]
fn actual_cli_add_and_edits_equal_shared_commands_with_exact_durable_ids() {
    let (dir, package, raster, id) = fixture();
    let mut shared = Session::open_package(&package).unwrap();
    let imported = shared.terrain_document(&id).unwrap();
    imported.validate_storage().unwrap();
    assert_eq!(imported.sources.len(), 1);
    assert!(imported.processing.as_ref().unwrap().grid.width > 1);
    assert_eq!(imported.pipeline.nodes.len(), 2);
    let shown: TerrainSummary = serde_json::from_str(&success(&package, &["show", &id])).unwrap();
    assert_eq!(shown.document, imported);
    assert!(shown.diagnostics.is_empty());
    assert!(success(&package, &["validate", &id]).contains("structurally valid"));
    assert_eq!(
        serde_json::from_str::<Vec<TerrainPreset>>(&success(&package, &["presets"])).unwrap(),
        vec![]
    );
    for file in &imported.managed_files {
        assert!(package.join(&file.path).is_file());
    }
    let before_info = files(&package);
    let inspected = Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(["terrain", "info"])
        .arg(&raster)
        .args(["--vertical-unit", "metres", "--stats", "none", "--json"])
        .output()
        .unwrap();
    assert!(
        inspected.status.success(),
        "{}",
        String::from_utf8_lossy(&inspected.stderr)
    );
    let info: carto_session::terrain::TerrainSourceInfo =
        serde_json::from_slice(&inspected.stdout).unwrap();
    assert_eq!(info.source.size, Some([256, 256]));
    assert_eq!(info.source.band.vertical_unit, VerticalUnit::Metres);
    assert_eq!(files(&package), before_info);
    fs::remove_file(raster).unwrap();
    assert!(
        shared
            .snapshot_terrain_sources(&id)
            .unwrap()
            .verify(&carto_session::terrain::TerrainReadControl::new(128 * 1024 * 1024).unwrap())
            .unwrap()
            .ready
    );

    success(&package, &["scale", &id, "50000"]);
    shared
        .set_terrain_settings(
            &id,
            TerrainSettings {
                map_scale_denominator: 50_000.,
            },
        )
        .unwrap();
    assert_shared(&package, &shared);

    let mut pipeline = imported.pipeline.clone();
    if let TerrainOperation::Classic { azimuth_deg, .. } = &mut pipeline.nodes[0].operation {
        *azimuth_deg = 270.;
    } else {
        panic!("initial classic node");
    }
    let pipeline_path = dir.path().join("pipeline.json");
    fs::write(&pipeline_path, serde_json::to_vec(&pipeline).unwrap()).unwrap();
    success(
        &package,
        &["pipeline", &id, pipeline_path.to_str().unwrap()],
    );
    shared.set_terrain_pipeline(&id, pipeline).unwrap();
    assert_shared(&package, &shared);

    let mut node = shared.terrain_document(&id).unwrap().pipeline.nodes[0].clone();
    if let TerrainOperation::Classic { altitude_deg, .. } = &mut node.operation {
        *altitude_deg = 35.;
    }
    let node_path = dir.path().join("node.json");
    fs::write(&node_path, serde_json::to_vec(&node).unwrap()).unwrap();
    success(&package, &["node", &id, node_path.to_str().unwrap()]);
    shared.set_terrain_node(&id, node).unwrap();
    assert_shared(&package, &shared);

    let order = imported
        .pipeline
        .nodes
        .iter()
        .rev()
        .map(|n| n.id)
        .collect::<Vec<_>>();
    let order_text = order.iter().map(|n| n.0.to_string()).collect::<Vec<_>>();
    success(&package, &["reorder", &id, &order_text[0], &order_text[1]]);
    shared.reorder_terrain_nodes(&id, &order).unwrap();
    assert_shared(&package, &shared);
    let before = files(&package);
    success(&package, &["enable", &id, &order_text[0], "true"]);
    assert!(
        !shared
            .set_terrain_node_enabled(&id, order[0], true, None)
            .unwrap()
    );
    assert_eq!(files(&package), before, "no-op enable must not save");

    success(&package, &["preset-save", &id, "CLI preset"]);
    shared.save_terrain_preset(&id, "CLI preset").unwrap();
    assert_shared(&package, &shared);
    success(&package, &["scale", &id, "85000"]);
    shared
        .set_terrain_settings(
            &id,
            TerrainSettings {
                map_scale_denominator: 85_000.,
            },
        )
        .unwrap();
    success(&package, &["preset-apply", &id, "CLI preset"]);
    shared
        .apply_named_terrain_preset(&id, "CLI preset")
        .unwrap();
    assert_shared(&package, &shared);

    let mut preset = shared.list_terrain_presets().remove(0);
    preset.revision += 1;
    preset.map_scale_denominator = 125_000.;
    let preset_path = dir.path().join("preset.json");
    fs::write(&preset_path, serde_json::to_vec(&preset).unwrap()).unwrap();
    success(&package, &["preset-put", preset_path.to_str().unwrap()]);
    shared.put_terrain_preset(preset).unwrap();
    success(&package, &["preset-apply", &id, "CLI preset"]);
    shared
        .apply_named_terrain_preset(&id, "CLI preset")
        .unwrap();
    assert_shared(&package, &shared);
    success(&package, &["preset-remove", "CLI preset"]);
    shared.remove_terrain_preset("CLI preset").unwrap();
    assert_shared(&package, &shared);
    success(&package, &["remove", &id]);
    shared.remove_terrain_layer(&id).unwrap();
    assert_shared(&package, &shared);
}

#[test]
fn actual_readonly_invalid_and_noop_commands_leave_every_package_byte_unchanged() {
    let (dir, package, _raster, id) = fixture();
    let original = files(&package);
    for args in [
        vec!["show", id.as_str()],
        vec!["validate", id.as_str()],
        vec!["presets"],
        vec!["scale", id.as_str(), "25000"],
        vec!["preset-remove", "missing"],
    ] {
        success(&package, &args);
        assert_eq!(
            files(&package),
            original,
            "read-only/no-op {args:?} changed package"
        );
    }
    let session = Session::open_package(&package).unwrap();
    let mut cyclic = session.terrain_document(&id).unwrap().pipeline;
    cyclic.nodes[0].operation = TerrainOperation::Classic {
        elevation: cyclic.output,
        algorithm: carto_core::terrain::ClassicAlgorithm::LegacyHornLambertV0,
        azimuth_deg: 315.,
        altitude_deg: 45.,
        z_factor: 1.,
    };
    let bad = dir.path().join("cycle.json");
    fs::write(&bad, serde_json::to_vec(&cyclic).unwrap()).unwrap();
    let node_id = cyclic.nodes[1].id.0.to_string();
    for args in [
        vec!["scale", id.as_str(), "0"],
        vec!["scale", id.as_str(), "NaN"],
        vec!["pipeline", id.as_str(), bad.to_str().unwrap()],
        vec!["enable", id.as_str(), node_id.as_str(), "false"],
        vec!["reorder", id.as_str(), node_id.as_str(), node_id.as_str()],
        vec!["preset-apply", id.as_str(), "missing"],
    ] {
        let output = run(&package, &args);
        assert!(
            !output.status.success(),
            "invalid {args:?} unexpectedly succeeded"
        );
        assert!(!output.stderr.is_empty());
        assert_eq!(
            files(&package),
            original,
            "rejected {args:?} changed project, manifest or asset bytes"
        );
    }
}

#[test]
fn actual_mask_inspection_verifies_hidden_dependencies_and_never_rewrites_the_package() {
    use carto_core::terrain::{TerrainInput, TerrainNode, TerrainNodeId};

    let (dir, package, _raster, id) = fixture();
    let mut session = Session::open_package(&package).unwrap();
    let polygons = dir.path().join("lakes.geojson");
    fs::write(
        &polygons,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"keep":true},"geometry":{"type":"Polygon","coordinates":[[[1,1],[2,1],[2,2],[1,2],[1,1]]]}}]}"#,
    )
    .unwrap();
    let lakes = session.import_vector(&polygons, Some("Lakes")).unwrap().id;
    session.set_layer_visibility(&lakes, false).unwrap();
    let mut pipeline = session.terrain_document(&id).unwrap().pipeline;
    let shade = pipeline.nodes[0].id;
    let mask = TerrainNodeId::new();
    let flatten = TerrainNodeId::new();
    pipeline.nodes.extend([
        TerrainNode {
            id: mask,
            enabled: true,
            bypass: None,
            operation: TerrainOperation::VectorMaskV1 {
                layer: lakes.parse().unwrap(),
                filter: Some("keep".into()),
            },
        },
        TerrainNode {
            id: flatten,
            enabled: true,
            bypass: None,
            operation: TerrainOperation::FlattenShadeV1 {
                shade: TerrainInput::Node { id: shade },
                mask: TerrainInput::Node { id: mask },
            },
        },
    ]);
    pipeline.nodes[1].operation = TerrainOperation::ShadeToColorV1 {
        shade: TerrainInput::Node { id: flatten },
    };
    session.set_terrain_pipeline(&id, pipeline).unwrap();
    session.save_package(&package).unwrap();
    drop(session);

    let before = files(&package);
    let metadata: serde_json::Value =
        serde_json::from_str(&success(&package, &["masks", &id])).unwrap();
    assert_eq!(metadata[0]["node"], mask.0.to_string());
    assert_eq!(metadata[0]["vector_layer"], lakes);
    assert_eq!(metadata[0]["filter"], "keep");
    assert!(metadata[0]["diagnostic"].is_null());
    let verified = success(&package, &["masks", &id, "--verify"]);
    let documents = serde_json::Deserializer::from_str(&verified)
        .into_iter::<serde_json::Value>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(documents.len(), 2);
    assert_eq!(documents[0], metadata);
    assert_eq!(documents[1][0]["layer"], lakes);
    assert_eq!(documents[1][0]["features"], 1);
    assert_eq!(documents[1][0]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(files(&package), before);

    let mut session = Session::open_package(&package).unwrap();
    session.remove_layer(&lakes).unwrap();
    session.save_package(&package).unwrap();
    drop(session);
    let broken = files(&package);
    let metadata: serde_json::Value =
        serde_json::from_str(&success(&package, &["masks", &id])).unwrap();
    let diagnostic = metadata[0]["diagnostic"].as_str().unwrap();
    assert!(diagnostic.contains(&lakes) && diagnostic.contains("restore"));
    let verification = run(&package, &["masks", &id, "--verify"]);
    assert!(!verification.status.success());
    assert!(String::from_utf8_lossy(&verification.stderr).contains("missing layer"));
    assert_eq!(files(&package), broken);
}

#[test]
fn editor_cli_parameter_and_revision_checked_presets_match_exact_session_state() {
    use carto_session::terrain::{TerrainParameterValue, update_terrain_node_parameter};
    let (dir, package, _raster, id) = fixture();
    let mut shared = Session::open_package(&package).unwrap();
    let before = files(&package);
    let catalog: serde_json::Value =
        serde_json::from_str(&success(&package, &["catalog"])).unwrap();
    assert_eq!(catalog.as_array().unwrap().len(), 29);
    assert_eq!(files(&package), before);
    let node = shared.terrain_document(&id).unwrap().pipeline.nodes[0].clone();
    let node_id = node.id.0.to_string();
    let value = TerrainParameterValue::Number { value: 35. };
    let path = dir.path().join("altitude.json");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    success(
        &package,
        &[
            "parameter",
            &id,
            &node_id,
            "altitude_deg",
            path.to_str().unwrap(),
        ],
    );
    shared
        .set_terrain_node(
            &id,
            update_terrain_node_parameter(node, "altitude_deg", value).unwrap(),
        )
        .unwrap();
    assert_shared(&package, &shared);
    success(&package, &["preset-save", &id, "A"]);
    shared.save_terrain_preset(&id, "A").unwrap();
    success(&package, &["preset-duplicate", "A", "1", "B"]);
    shared.duplicate_terrain_preset("A", 1, "B").unwrap();
    assert_shared(&package, &shared);
    success(&package, &["preset-rename", "B", "1", "C"]);
    shared.rename_terrain_preset("B", 1, "C").unwrap();
    assert_shared(&package, &shared);
    let before = files(&package);
    assert!(
        !run(&package, &["preset-rename", "C", "2", "D"])
            .status
            .success()
    );
    assert!(
        !run(&package, &["preset-duplicate", "A", "1", "C"])
            .status
            .success()
    );
    assert_eq!(files(&package), before);
    fs::write(
        &path,
        serde_json::to_vec(&TerrainParameterValue::Number { value: 0. }).unwrap(),
    )
    .unwrap();
    assert!(
        !run(
            &package,
            &[
                "parameter",
                &id,
                &node_id,
                "altitude_deg",
                path.to_str().unwrap()
            ]
        )
        .status
        .success()
    );
    assert_eq!(files(&package), before);
}
