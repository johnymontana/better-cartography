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

#[test]
fn typed_scene_edits_keep_the_same_terrain_and_scene_through_history() {
    let (_dir, path) = fixture();
    let engine = Engine::new();
    let layer = import(&engine, options(&path));
    std::fs::remove_file(path).unwrap();
    let initial = engine.terrain_scenes().unwrap();
    let source = &initial.sources[0];
    assert_eq!(source.layer_id, layer);
    let scene = engine
        .create_terrain_scene(
            layer,
            "Tetons".into(),
            Some(source.extent),
            Some(50_000.),
            initial.revision,
        )
        .unwrap();
    assert!(scene.source_current && !scene.uses_linked_files);
    assert_eq!(scene.crop, source.extent);
    assert_eq!(scene.style_scale_denominator, 50_000.);
    let created = engine.terrain_scenes().unwrap();
    assert!(
        engine
            .rename_terrain_scene(scene.scene_id.clone(), "East face".into(), created.revision)
            .unwrap()
    );
    let renamed = engine.terrain_scenes().unwrap();
    assert_eq!(renamed.scenes[0].scene_id, scene.scene_id);
    assert_eq!(renamed.scenes[0].name, "East face");
    engine.undo().unwrap();
    assert_eq!(engine.terrain_scenes().unwrap().scenes, [scene]);
    engine.redo().unwrap();
    assert_eq!(engine.terrain_scenes().unwrap().scenes, renamed.scenes);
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
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&before)
    );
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

#[test]
fn typed_shading_fields_roundtrip_and_invalid_combine_preserves_undo_redo() {
    use super::core::{TerrainInput as I, TerrainOperation as O};
    let (_dir, path) = fixture();
    let engine = Engine::new();
    let id = import(&engine, options(&path));
    let original = engine.project_json().unwrap();
    let mut pipeline: core::TerrainPipeline = engine
        .terrain_pipeline(id.clone())
        .unwrap()
        .try_into()
        .unwrap();
    let classic = pipeline.nodes[0].id;
    pipeline.nodes[0].operation = O::Classic {
        elevation: I::OriginalElevation,
        algorithm: core::ClassicAlgorithm::HornLambertV1,
        azimuth_deg: -45.0,
        altitude_deg: 37.0,
        z_factor: 1.75,
    };
    let mark = core::TerrainNodeId::new();
    let slope = core::TerrainNodeId::new();
    let aspect = core::TerrainNodeId::new();
    let combine = core::TerrainNodeId::new();
    for (node, operation) in [
        (
            mark,
            O::Multidirectional {
                elevation: I::OriginalElevation,
                algorithm: core::MultidirectionalAlgorithm::MarkV1,
                altitude_deg: 30.0,
                z_factor: 2.0,
            },
        ),
        (
            slope,
            O::SlopeDegreesV1 {
                elevation: I::OriginalElevation,
            },
        ),
        (
            aspect,
            O::AspectDegreesV1 {
                elevation: I::OriginalElevation,
            },
        ),
        (
            combine,
            O::CombineShadeV1 {
                inputs: vec![
                    core::WeightedShade {
                        input: I::Node { id: classic },
                        weight: 2.0,
                    },
                    core::WeightedShade {
                        input: I::Node { id: mark },
                        weight: 1.0,
                    },
                ],
            },
        ),
    ] {
        pipeline.nodes.push(core::TerrainNode {
            id: node,
            enabled: true,
            bypass: None,
            operation,
        });
    }
    pipeline.nodes[1].operation = O::ShadeToColorV1 {
        shade: I::Node { id: combine },
    };
    let typed: TerrainPipelineSpec = pipeline.clone().try_into().unwrap();
    assert!(
        engine
            .validate_terrain_pipeline(typed.clone())
            .unwrap()
            .is_empty()
    );
    assert!(engine.set_terrain_pipeline(id.clone(), typed).unwrap());
    let roundtrip: core::TerrainPipeline = engine
        .terrain_pipeline(id.clone())
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(roundtrip, pipeline);
    let changed = engine.project_json().unwrap();
    engine.undo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&original)
    );
    assert!(engine.can_redo());
    let mut invalid = pipeline;
    let O::CombineShadeV1 { inputs } = &mut invalid.nodes.last_mut().unwrap().operation else {
        panic!()
    };
    inputs[0].input = I::Node { id: slope };
    let invalid: TerrainPipelineSpec = invalid.try_into().unwrap();
    assert!(
        !engine
            .validate_terrain_pipeline(invalid.clone())
            .unwrap()
            .is_empty()
    );
    assert!(engine.set_terrain_pipeline(id, invalid).is_err());
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&original)
    );
    assert!(engine.can_redo());
    engine.redo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&changed)
    );
}

#[test]
fn typed_tone_nodes_preserve_parameters_and_invalid_edit_keeps_redo() {
    use super::core::{TerrainInput as I, TerrainOperation as O};
    let (_dir, path) = fixture();
    let engine = Engine::new();
    let layer = import(&engine, options(&path));
    let before = engine.project_json().unwrap();
    let mut pipeline: core::TerrainPipeline = engine
        .terrain_pipeline(layer.clone())
        .unwrap()
        .try_into()
        .unwrap();
    let mut shade = I::Node {
        id: pipeline.nodes[0].id,
    };
    let mut levels_id = None;
    for stage in 0..6 {
        let operation = match stage {
            0 => O::AerialPerspectiveV1 {
                shade,
                elevation: I::OriginalElevation,
                range_m: [-200., 4200.],
                strength: 0.35,
                brightness: 0.92,
            },
            1 => O::CurveV1 {
                shade,
                points: vec![[0., 0.1], [0.4, 0.6], [1., 0.95]],
            },
            2 => O::LevelsV1 {
                shade,
                input_range: [0.15, 0.85],
                gamma: 2.1,
                output_range: [0.03, 0.98],
            },
            3 => O::ClampShadeV1 {
                shade,
                range: [0.1, 0.9],
            },
            4 => O::BlurShadeV1 {
                shade,
                sigma_m: 24.,
                truncate_sigma: 3.,
            },
            _ => O::UnsharpShadeV1 {
                shade,
                sigma_m: 18.,
                truncate_sigma: 4.,
                amount: 1.7,
            },
        };
        let id = core::TerrainNodeId::new();
        if stage == 2 {
            levels_id = Some(id);
        }
        pipeline.nodes.push(core::TerrainNode {
            id,
            enabled: true,
            bypass: None,
            operation,
        });
        shade = I::Node { id };
    }
    pipeline.nodes[1].operation = O::ShadeToColorV1 { shade };
    let typed: TerrainPipelineSpec = pipeline.clone().try_into().unwrap();
    assert!(
        engine
            .validate_terrain_pipeline(typed.clone())
            .unwrap()
            .is_empty()
    );
    engine.set_terrain_pipeline(layer.clone(), typed).unwrap();
    let actual: core::TerrainPipeline = engine
        .terrain_pipeline(layer.clone())
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(actual, pipeline);
    let after = engine.project_json().unwrap();
    engine.undo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&before)
    );
    let mut invalid = pipeline;
    let O::LevelsV1 { gamma, .. } = &mut invalid
        .nodes
        .iter_mut()
        .find(|node| Some(node.id) == levels_id)
        .unwrap()
        .operation
    else {
        panic!()
    };
    *gamma = 0.;
    assert!(
        engine
            .set_terrain_pipeline(layer, invalid.try_into().unwrap())
            .is_err()
    );
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&before)
    );
    assert!(engine.can_redo());
    engine.redo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&after)
    );
}

#[test]
fn builtin_generalization_presets_have_lossless_typed_ffi_parameters() {
    let engine = Engine::new();
    let expected = core::builtin_terrain_presets().unwrap();
    let specs = engine.builtin_terrain_presets().unwrap();
    assert_eq!(specs.len(), 7);
    for (spec, preset) in specs.into_iter().zip(expected) {
        let roundtrip: core::TerrainPreset = spec.try_into().unwrap();
        assert_eq!(roundtrip, preset);
    }
    assert!(engine.list_terrain_presets().unwrap().is_empty());
}

#[test]
fn typed_tint_stops_roundtrip_and_invalid_edit_preserves_redo() {
    let (_dir, path) = fixture();
    let engine = Engine::new();
    let layer = import(&engine, options(&path));
    let before = engine.project_json().unwrap();
    let id = core::TerrainNodeId::new();
    let mut pipeline = core::TerrainPipeline {
        version: 1,
        output: core::TerrainInput::Node { id },
        nodes: vec![core::TerrainNode {
            id,
            enabled: true,
            bypass: None,
            operation: core::TerrainOperation::TintV1 {
                elevation: core::TerrainInput::OriginalElevation,
                stops: vec![
                    core::TerrainTintStop {
                        elevation_m: -200.125,
                        srgb: [0.1, 0.2, 0.7, 0.3],
                    },
                    core::TerrainTintStop {
                        elevation_m: 3500.5,
                        srgb: [1.; 4],
                    },
                ],
                stepped: true,
                reference_m: 125.12345678901234,
            },
        }],
    };
    let typed: TerrainPipelineSpec = pipeline.clone().try_into().unwrap();
    engine.set_terrain_pipeline(layer.clone(), typed).unwrap();
    let actual: core::TerrainPipeline = engine
        .terrain_pipeline(layer.clone())
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(actual, pipeline);
    let after = engine.project_json().unwrap();
    engine.undo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&before)
    );
    let core::TerrainOperation::TintV1 { stops, .. } = &mut pipeline.nodes[0].operation else {
        panic!()
    };
    stops[1].elevation_m = stops[0].elevation_m;
    assert!(
        engine
            .set_terrain_pipeline(layer, pipeline.try_into().unwrap())
            .is_err()
    );
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&before)
    );
    assert!(engine.can_redo());
    engine.redo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&after)
    );
}

#[test]
fn editor_catalog_and_typed_parameter_helpers_match_session_without_second_defaults() {
    let engine = Engine::new();
    let catalog = engine.terrain_operation_catalog().unwrap();
    assert_eq!(catalog.len(), 29);
    let light = engine
        .default_terrain_node("classic".into(), vec![], None)
        .unwrap();
    let changed = engine
        .update_terrain_node_parameter(
            light.clone(),
            "altitude_deg".into(),
            TerrainParameterValueSpec::Number { value: 35. },
        )
        .unwrap();
    let expected = core::update_terrain_node_parameter(
        light.try_into().unwrap(),
        "altitude_deg",
        core::TerrainParameterValue::Number { value: 35. },
    )
    .unwrap();
    assert_eq!(
        core::TerrainNode::try_from(changed.clone()).unwrap(),
        expected
    );
    assert!(
        engine
            .update_terrain_node_parameter(
                changed,
                "altitude_deg".into(),
                TerrainParameterValueSpec::Number { value: 0. }
            )
            .is_err()
    );
    let presets = engine.builtin_terrain_presets().unwrap();
    assert_eq!(presets.len(), 7);
    for preset in presets {
        let original = core::builtin_terrain_presets()
            .unwrap()
            .into_iter()
            .find(|p| p.id == preset.name)
            .unwrap();
        assert_eq!(core::TerrainPreset::try_from(preset).unwrap(), original);
    }
}
