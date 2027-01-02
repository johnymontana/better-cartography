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
        .env("CARTO_JOB_JOURNAL_DIR", "")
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
    fixture_with_ownership(TerrainSourceOwnership::ManagedCopy)
}
fn fixture_with_ownership(
    ownership: TerrainSourceOwnership,
) -> (tempfile::TempDir, PathBuf, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let raster = dir.path().join("gradient.tif");
    carto_data::raster::test_rasters::write_gradient(&raster);
    let package = dir.path().join("terrain.bcarto");
    Session::new("CLI terrain").save_package(&package).unwrap();
    let mut source = TerrainSourceRequest::linked(raster.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let spec = TerrainImportSpec {
        sources: vec![source],
        ownership,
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
        .env("CARTO_JOB_JOURNAL_DIR", "")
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

#[test]
fn verify_sources_cli_checks_local_identity_without_saving_or_repairing() {
    let (_directory, package, raster, id) = fixture();
    // A managed copy remains verifiable after deleting its original input.
    fs::remove_file(raster).unwrap();
    let before = files(&package);
    assert!(success(&package, &["show", &id, "--verify"]).contains("\"ready\": true"));
    assert_eq!(files(&package), before);
    let session = Session::open_package(&package).unwrap();
    let document = session.terrain_document(&id).unwrap();
    let carto_core::terrain::TerrainLocation::Managed { file } = &document.sources[0].location
    else {
        panic!("managed fixture")
    };
    let asset = package.join(&file.path);
    fs::remove_file(&asset).unwrap();
    let damaged = files(&package);
    let failure = run(&package, &["show", &id, "--verify"]);
    assert!(!failure.status.success());
    let diagnostic = String::from_utf8(failure.stderr).unwrap();
    assert!(diagnostic.contains(&file.path), "{diagnostic}");
    assert!(diagnostic.contains("Restore"), "{diagnostic}");
    assert_eq!(files(&package), damaged);
    assert_eq!(
        fs::read(package.join("project.json")).unwrap(),
        before[Path::new("project.json")]
    );
}

#[test]
fn linked_verify_cli_refuses_same_path_changed_bytes_and_keeps_the_package_exact() {
    let (_directory, package, raster, id) = fixture_with_ownership(TerrainSourceOwnership::Linked);
    let bytes = fs::read(&raster).unwrap();
    let before = files(&package);
    assert!(success(&package, &["show", &id, "--verify"]).contains("\"ready\": true"));
    let mut changed = bytes.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&raster, changed).unwrap();
    let failure = run(&package, &["show", &id, "--verify"]);
    assert!(!failure.status.success());
    let diagnostic = String::from_utf8(failure.stderr).unwrap();
    assert!(
        diagnostic.contains(raster.to_str().unwrap()),
        "{diagnostic}"
    );
    assert!(diagnostic.contains("recorded revision"), "{diagnostic}");
    assert!(
        diagnostic.contains("import a new terrain layer"),
        "{diagnostic}"
    );
    assert_eq!(files(&package), before);
    fs::write(&raster, bytes).unwrap();
    assert!(success(&package, &["show", &id, "--verify"]).contains("\"ready\": true"));
    assert_eq!(files(&package), before);
}

#[test]
fn terrain_surface_cli_preview_keeps_package_bytes_until_explicit_add() {
    let (_dir, package, _raster, id) = fixture();
    let before = files(&package);
    let surface = |publish: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_carto"));
        cmd.env("CARTO_JOB_JOURNAL_DIR", "")
            .args(["terrain", "surface"])
            .arg(&package)
            .arg(&id)
            .args(["--azimuth-deg", "305", "--contour-interval-m", "20"]);
        if publish {
            cmd.arg("--add-to-map");
        }
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let preview = surface(false);
    assert_eq!(preview["published"], false);
    assert_eq!(files(&package), before);
    let added = surface(true);
    assert_eq!(added["published"], true);
    assert_eq!(added["contour_count"], preview["contour_count"]);
    let saved = Session::open_package(&package).unwrap();
    let recipe = saved
        .terrain_surface_recipe(added["layer_id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(recipe.azimuth_deg, 305.);
    assert_eq!(recipe.source_layer.to_string(), id);
    assert_eq!(saved.list_layers().len(), 4);
}

fn scene_copy(original: &Path) -> PathBuf {
    let package = original.with_file_name("Protected.bcarto");
    let source = Session::open_package(original).unwrap();
    let before = files(original);
    assert!(source.terrain_scenes().edit_blocker.is_some());
    let snapshot = source.snapshot_package_write().unwrap().prepare().unwrap();
    source
        .complete_package_write(snapshot)
        .unwrap()
        .with_new_document_identity()
        .unwrap()
        .write_atomic_new(&package)
        .unwrap();
    assert_eq!(before, files(original));
    package
}

#[test]
fn named_scene_reopens_offline_and_rejected_edits_preserve_the_package() {
    let (_dir, original, raster, layer) = fixture();
    let package = scene_copy(&original);
    fs::remove_file(raster).unwrap();
    let scene = |action: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carto"))
            .env("CARTO_JOB_JOURNAL_DIR", "")
            .args(["scene", action])
            .arg(&package)
            .args(args)
            .output()
            .unwrap()
    };
    let ok = |out: Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let before = files(&package);
    let initial = ok(scene("list", &[]));
    assert_eq!(initial["sources"][0]["layer_id"], layer);
    assert!(initial["scenes"].as_array().unwrap().is_empty());
    let revision = initial["revision"].to_string();
    let create = [
        "--layer-id",
        &layer,
        "--name",
        "East face",
        "--expected-revision",
        &revision,
        "--style-scale-denominator",
        "50000",
    ];
    let mut invalid = create.to_vec();
    invalid.extend(["--crop", "1,2,1,4"]);
    assert!(!scene("create", &invalid).status.success());
    assert_eq!(files(&package), before);

    let created = ok(scene("create", &create));
    assert_eq!(ok(scene("list", &[])), created);
    let protected = files(&package);
    let read = |action: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carto"))
            .env("CARTO_SCENE_READ_ONLY", "1")
            .env("CARTO_JOB_JOURNAL_DIR", "")
            .args(["scene", action])
            .arg(&package)
            .args(args)
            .output()
            .unwrap()
    };
    let read_only = ok(read("list", &[]));
    assert_eq!(read_only["scenes"], created["scenes"]);
    assert!(read_only["edit_blocker"].is_string());
    let mut denied = create;
    let next = read_only["revision"].to_string();
    denied[3] = "Other view";
    denied[5] = &next;
    assert!(!read("create", &denied).status.success());
    assert_eq!(protected, files(&package));
    assert_eq!(created["scenes"][0]["name"], "East face");
    assert_eq!(created["scenes"][0]["style_scale_denominator"], 50_000.);
    let id = created["scenes"][0]["scene_id"].as_str().unwrap();
    let surface_args = [
        "--scene-id",
        id,
        "--expected-revision",
        &created["revision"].to_string(),
    ];
    let surface = ok(scene("surface", &surface_args));
    assert_eq!(surface["scene_id"], id);
    assert_eq!(surface["resolution_m"], 20_000.);
    assert!(surface["valid_count"].as_u64().unwrap() > 0);
    let mut preview_args = surface_args.to_vec();
    preview_args.push("--tilted");
    let preview = scene("preview", &preview_args);
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    assert!(preview.stdout.starts_with(b"\x89PNG\r\n\x1a\n"));
    let mut invalid_surface = surface_args.to_vec();
    invalid_surface.extend(["--window", "0,0,258,1"]);
    assert!(!scene("surface", &invalid_surface).status.success());
    assert_eq!(ok(scene("list", &[])), created);

    let rename = |rev: &str| {
        scene(
            "rename",
            &[
                "--scene-id",
                id,
                "--name",
                "Teton Range",
                "--expected-revision",
                rev,
            ],
        )
    };
    let saved = files(&package);
    assert!(!rename(&revision).status.success());
    assert_eq!(files(&package), saved);
    let renamed = ok(rename(&created["revision"].to_string()));
    assert_eq!(ok(scene("list", &[])), renamed);
    assert_eq!(renamed["scenes"][0]["scene_id"], id);
    assert_eq!(renamed["scenes"][0]["name"], "Teton Range");
    let saved = files(&package);
    assert_eq!(ok(rename(&renamed["revision"].to_string())), renamed);
    assert_eq!(files(&package), saved);
}

#[test]
fn scene_views_reopen_independently_and_invalid_updates_leave_the_package_unchanged() {
    let (_dir, original, raster, layer) = fixture();
    let package = scene_copy(&original);
    fs::remove_file(raster).unwrap();
    let mut session = Session::open_package(&package).unwrap();
    let scene = session
        .create_terrain_scene(&layer, "Tetons", None, None, session.revision())
        .unwrap();
    session.save_package(&package).unwrap();
    drop(session);
    let view = |action: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carto"))
            .env("CARTO_JOB_JOURNAL_DIR", "")
            .args(["scene", "view", action])
            .arg(&package)
            .args(["--scene-id", &scene.scene_id])
            .args(args)
            .output()
            .unwrap()
    };
    let ok = |out: Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let pose = |heading: f64| {
        serde_json::json!({"camera":{
        "target_e_m":scene.crop.min_x,"target_n_m":scene.crop.min_y,"target_h_m":200.,
        "heading_deg":heading,"depression_deg":25.,"width_m":150000.,
        "pivot_m":0.,"exaggeration":1.5},"show_colors":true})
        .to_string()
    };
    let initial = ok(view("list", &[]));
    assert_eq!(initial["views"].as_array().unwrap().len(), 0);
    let added = ok(view(
        "save",
        &[
            "--expected-revision",
            &initial["revision"].to_string(),
            "--name",
            "Valley",
            "--pose",
            &pose(90.),
        ],
    ));
    let id = added["views"][0]["view_id"].as_str().unwrap();
    let copy = ok(view(
        "duplicate",
        &[
            "--expected-revision",
            &added["revision"].to_string(),
            "--view-id",
            id,
            "--name",
            "Opposite",
        ],
    ));
    let other = copy["views"][1]["view_id"].as_str().unwrap();
    assert_ne!(id, other);
    let updated = ok(view(
        "update",
        &[
            "--expected-revision",
            &copy["revision"].to_string(),
            "--view-id",
            other,
            "--pose",
            &pose(270.),
        ],
    ));
    assert_eq!(updated["views"][0], added["views"][0]);
    assert_eq!(updated["views"][1]["pose"]["camera"]["heading_deg"], 270.);
    assert_eq!(updated, ok(view("list", &[])));
    let before = files(&package);
    for (rev, heading) in [(&copy["revision"], 60.), (&updated["revision"], -1.)] {
        assert!(
            !view(
                "update",
                &[
                    "--expected-revision",
                    &rev.to_string(),
                    "--view-id",
                    other,
                    "--pose",
                    &pose(heading)
                ]
            )
            .status
            .success()
        );
        assert_eq!(before, files(&package));
    }
    let locked = ok(view(
        "lock",
        &[
            "--expected-revision",
            &updated["revision"].to_string(),
            "--view-id",
            id,
            "--locked",
            "true",
        ],
    ));
    assert_eq!(locked["views"][0]["locked"], true);
    let protected = files(&package);
    assert!(
        !view(
            "rename",
            &[
                "--expected-revision",
                &locked["revision"].to_string(),
                "--view-id",
                id,
                "--name",
                "Late"
            ]
        )
        .status
        .success()
    );
    assert_eq!(protected, files(&package));
}
