use super::*;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn options(path: &Path) -> TerrainImportOptions {
    TerrainImportOptions {
        sources: vec![TerrainSourceSpec {
            location: TerrainSourceLocationSpec::LinkedFile {
                path: path.to_str().unwrap().into(),
            },
            band: 1,
            assume_horizontal_crs: None,
            assume_vertical_unit: Some(TerrainUnitSpec::Metres),
            attribution: "Synthetic test gradient".into(),
        }],
        copy_into_map: true,
        processing_crs: "EPSG:3857".into(),
        resolution_m: 100_000.,
        map_scale_denominator: 25000.,
        parent_id: None,
    }
}
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("elevation.tif");
    carto_data::raster::test_rasters::write_gradient(&path);
    (dir, path)
}
fn import(engine: &Engine, options: TerrainImportOptions) -> String {
    let control = TerrainOperationControl::new().unwrap();
    let pending = engine.begin_terrain_import(options, control).unwrap();
    let before = engine.project_json().unwrap();
    let prepared = pending.prepare().unwrap();
    assert_eq!(engine.project_json().unwrap(), before);
    assert!(pending.prepare().is_err());
    let layer = engine
        .commit_prepared_terrain(prepared.clone(), "Relief".into())
        .unwrap();
    assert!(
        engine
            .commit_prepared_terrain(prepared, "Duplicate".into())
            .is_err()
    );
    layer.id
}
fn manifest_paths(value: &Value, paths: &mut BTreeSet<String>) {
    match value {
        Value::Object(values) => {
            if let Some(path) = values
                .get("dependency_manifest")
                .and_then(|v| v.get("path"))
                .and_then(Value::as_str)
            {
                paths.insert(path.into());
            }
            for value in values.values() {
                manifest_paths(value, paths);
            }
        }
        Value::Array(values) => {
            for value in values {
                manifest_paths(value, paths);
            }
        }
        _ => {}
    }
}
fn normalize(
    value: &mut Value,
    ids: &mut BTreeMap<String, String>,
    package: &Path,
    manifests: &BTreeSet<String>,
) {
    // Manifest content includes a freshly generated source UUID. Compare its
    // complete resolved contents, not the hash/path of those different UUID
    // bytes. All raster hashes, source revisions and other metadata stay exact.
    if let Some(path) = value.get("path").and_then(Value::as_str)
        && manifests.contains(path)
        && value.get("sha256").is_some()
    {
        let mut manifest: Value =
            serde_json::from_slice(&std::fs::read(package.join(path)).unwrap()).unwrap();
        normalize(&mut manifest, ids, package, manifests);
        *value = serde_json::json!({"normalized_dependency_manifest": manifest});
        return;
    }
    match value {
        Value::String(text) if text.parse::<uuid::Uuid>().is_ok() => {
            let next = format!("stable-id-{}", ids.len());
            *text = ids.entry(text.clone()).or_insert(next).clone();
        }
        Value::Array(values) => {
            for value in values {
                normalize(value, ids, package, manifests);
            }
        }
        Value::Object(values) => {
            for (key, value) in values.iter_mut() {
                normalize(value, ids, package, manifests);
                // The inventory is a set sorted by content-addressed filename;
                // manifest UUIDs can change that filename ordering only.
                if key == "managed_files"
                    && let Value::Array(files) = value
                {
                    files.sort_by_key(|file| serde_json::to_string(file).unwrap());
                }
            }
        }
        _ => {}
    }
}

#[test]
fn native_typed_import_equals_session_contract_and_survives_save_as_without_original() {
    let (dir, path) = fixture();
    let engine = Engine::new();
    let opts = options(&path);
    let spec = core::TerrainImportSpec {
        sources: opts
            .sources
            .clone()
            .into_iter()
            .map(TerrainSourceSpec::into_request)
            .collect(),
        ownership: core::TerrainSourceOwnership::ManagedCopy,
        processing: core::TerrainGridRequest::SourceExtent {
            crs: core::Crs::parse_auth_string(&opts.processing_crs),
            resolution_m: opts.resolution_m,
        },
        preprocessing: core::initial_preprocessing(),
        map_scale_denominator: opts.map_scale_denominator,
        pipeline: None,
        parent: None,
        index: None,
    };
    let mut session = carto_session::Session::new("Untitled Map");
    let prepared = session
        .snapshot_terrain_import(
            spec,
            core::TerrainReadControl::new(128 * 1024 * 1024).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    session.commit_terrain_import(prepared, "Relief").unwrap();
    let id = import(&engine, opts);
    let package = dir.path().join("first.bcarto");
    engine
        .save_package(package.to_str().unwrap().into())
        .unwrap();
    let shared_package = dir.path().join("session.bcarto");
    session.save_package(&shared_package).unwrap();
    let mut native: Value = serde_json::from_str(&engine.project_json().unwrap()).unwrap();
    let mut shared: Value = serde_json::from_str(&session.project_json().unwrap()).unwrap();
    let mut native_manifests = BTreeSet::new();
    manifest_paths(&native, &mut native_manifests);
    let mut shared_manifests = BTreeSet::new();
    manifest_paths(&shared, &mut shared_manifests);
    normalize(
        &mut native,
        &mut BTreeMap::new(),
        &package,
        &native_manifests,
    );
    normalize(
        &mut shared,
        &mut BTreeMap::new(),
        &shared_package,
        &shared_manifests,
    );
    assert_eq!(native, shared);
    let loaded = Engine::new();
    loaded
        .open_package(package.to_str().unwrap().into())
        .unwrap();
    let saved = loaded.project_json().unwrap();
    let copy = dir.path().join("copy.bcarto");
    loaded.save_package(copy.to_str().unwrap().into()).unwrap();
    std::fs::remove_dir_all(package).unwrap();
    std::fs::remove_file(path).unwrap();
    drop(loaded);
    drop(engine);
    drop(session);
    let reopened = Engine::new();
    reopened
        .open_package(copy.to_str().unwrap().into())
        .unwrap();
    assert_eq!(reopened.project_json().unwrap(), saved);
    assert!(
        reopened
            .verify_terrain_sources(id, TerrainOperationControl::new().unwrap())
            .unwrap()
            .ready
    );
}

#[test]
fn native_canceled_closed_and_locked_preparation_cannot_commit_or_register_history() {
    let (_dir, path) = fixture();
    for mode in 0..4 {
        let engine = Engine::new();
        let control = TerrainOperationControl::new().unwrap();
        let pending = engine
            .begin_terrain_import(options(&path), control.clone())
            .unwrap();
        let before = engine.project_json().unwrap();
        if mode == 0 {
            control.cancel();
            assert!(pending.prepare().is_err());
        } else {
            let prepared = pending.prepare().unwrap();
            match mode {
                1 => control.cancel(),
                2 => engine.close_terrain_authoring().unwrap(),
                _ => engine.set_terrain_writable(false).unwrap(),
            }
            assert!(
                engine
                    .commit_prepared_terrain(prepared, "Late".into())
                    .is_err()
            );
        }
        assert_eq!(engine.project_json().unwrap(), before);
        assert!(!engine.can_undo());
    }
}

#[test]
fn native_gesture_presets_and_invalid_pipeline_use_one_shared_history() {
    let (_dir, path) = fixture();
    let engine = Engine::new();
    let id = import(&engine, options(&path));
    let before = engine.project_json().unwrap();
    let token = engine.begin_terrain_edit(id.clone()).unwrap();
    for i in 0..100 {
        engine
            .preview_terrain_map_scale(token.clone(), 30_000. + f64::from(i))
            .unwrap();
    }
    assert_eq!(engine.project_json().unwrap(), before);
    assert!(engine.commit_terrain_edit(token.clone()).unwrap());
    assert!(engine.commit_terrain_edit(token).is_err());
    assert_eq!(
        engine
            .terrain_summary(id.clone())
            .unwrap()
            .map_scale_denominator,
        Some(30_099.)
    );
    engine.undo().unwrap();
    assert_eq!(engine.project_json().unwrap(), before);
    engine.redo().unwrap();
    assert!(
        engine
            .save_terrain_preset(id.clone(), "Test".into())
            .unwrap()
    );
    engine.set_terrain_map_scale(id.clone(), 50_000.).unwrap();
    assert!(
        engine
            .apply_terrain_preset(id.clone(), "Test".into())
            .unwrap()
    );
    assert_eq!(
        engine
            .terrain_summary(id.clone())
            .unwrap()
            .map_scale_denominator,
        Some(30_099.)
    );
    let good = engine.project_json().unwrap();
    let mut bad = engine.terrain_pipeline(id.clone()).unwrap();
    bad.version = 99;
    assert!(
        !engine
            .validate_terrain_pipeline(bad.clone())
            .unwrap()
            .is_empty()
    );
    assert!(engine.set_terrain_pipeline(id, bad).is_err());
    assert_eq!(engine.project_json().unwrap(), good);
}
