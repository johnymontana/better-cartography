use super::*;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::path::Path;

fn fixture(path: &Path) {
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(path, 16, 16, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (16, 16),
            &mut Buffer::new((16, 16), (0..256).map(|i| i as f32 - 50.).collect()),
        )
        .unwrap();
    ds.close().unwrap();
}
fn spec(path: &Path) -> TerrainImportSpec {
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    TerrainImportSpec {
        sources: vec![source],
        ownership: TerrainSourceOwnership::ManagedCopy,
        processing: TerrainGridRequest::SourceExtent {
            crs: Crs::Epsg { code: 2056 },
            resolution_m: 10.,
        },
        preprocessing: initial_preprocessing(),
        map_scale_denominator: INITIAL_MAP_SCALE_DENOMINATOR,
        pipeline: None,
        parent: None,
        index: None,
    }
}
fn control() -> TerrainReadControl {
    TerrainReadControl::new(32 * 1024 * 1024).unwrap()
}
fn session() -> (tempfile::TempDir, Session, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    fixture(&path);
    let mut s = Session::new("terrain");
    let prepared = s
        .snapshot_terrain_import(spec(&path), control())
        .unwrap()
        .prepare()
        .unwrap();
    let layer = s.commit_terrain_import(prepared, "Relief").unwrap();
    (dir, s, layer.id)
}
#[test]
fn prepared_import_keeps_unrelated_edit_and_one_history_step_with_managed_redo() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    fixture(&path);
    let mut s = Session::new("import");
    let pending = s.snapshot_terrain_import(spec(&path), control()).unwrap();
    let before = s.project_json().unwrap();
    let prepared = pending.prepare().unwrap();
    assert_eq!(before, s.project_json().unwrap());
    assert!(!s.can_undo());
    let other = Layer::new("Other", LayerKind::Group { children: vec![] });
    let other_id = other.id;
    s.project.layers.push(other);
    s.rename_layer(&other_id.to_string(), "Renamed").unwrap();
    let added = s.commit_terrain_import(prepared, "Relief").unwrap();
    let original = s.terrain_document(&added.id).unwrap();
    assert_eq!(original.processing.as_ref().unwrap().grid.width, 16);
    assert!(matches!(
        original.sources[0].location,
        TerrainLocation::Managed { .. }
    ));
    std::fs::remove_file(path).unwrap();
    assert_eq!(s.undo().unwrap().as_deref(), Some("Add terrain"));
    assert_eq!(s.project.layer(other_id).unwrap().name, "Renamed");
    s.redo().unwrap();
    assert_eq!(s.terrain_document(&added.id).unwrap(), original);
    assert_eq!(
        s.terrain_assets
            .require(&original.managed_files)
            .unwrap()
            .len(),
        original.managed_files.len()
    );
}
#[test]
fn cancellation_close_replacement_and_foreign_session_never_publish_prepared_layers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    fixture(&path);
    for mode in 0..4 {
        let mut s = Session::new("original");
        let c = control();
        let prepared = s
            .snapshot_terrain_import(spec(&path), c.clone())
            .unwrap()
            .prepare()
            .unwrap();
        let root = prepared._store.root().unwrap().path().to_path_buf();
        assert!(root.exists());
        match mode {
            0 => c.cancel(),
            1 => s.close_terrain_authoring(),
            2 => s
                .load_project_json(&carto_core::Project::new("replacement").to_json().unwrap())
                .unwrap(),
            _ => s = Session::new("foreign"),
        }
        let state = s.project_json().unwrap();
        assert!(s.commit_terrain_import(prepared, "No late layer").is_err());
        assert_eq!(s.project_json().unwrap(), state);
        assert!(!s.can_undo());
        assert!(!root.exists(), "abandoned private assets must be removed");
    }
    let s = Session::new("cancel before prepare");
    let c = control();
    let pending = s.snapshot_terrain_import(spec(&path), c.clone()).unwrap();
    c.cancel();
    assert!(pending.prepare().is_err());
    assert!(!s.can_undo());
}
#[test]
fn stale_and_locked_destinations_reject_without_adopting_assets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    fixture(&path);
    for removed in [false, true] {
        let mut s = Session::new("target");
        let group = Layer::new("target", LayerKind::Group { children: vec![] });
        let id = group.id;
        s.project.layers.push(group);
        let mut request = spec(&path);
        request.parent = Some(id);
        let prepared = s
            .snapshot_terrain_import(request, control())
            .unwrap()
            .prepare()
            .unwrap();
        if removed {
            s.remove_layer(&id.to_string()).unwrap();
        } else {
            s.set_layer_locked(&id.to_string(), true).unwrap();
        }
        let before = s.project_json().unwrap();
        assert!(s.commit_terrain_import(prepared, "No").is_err());
        assert_eq!(before, s.project_json().unwrap());
    }
}
#[test]
fn invalid_edits_locks_and_noop_preserve_complete_state_and_redo() {
    let (_dir, mut s, id) = session();
    let original = s.terrain_document(&id).unwrap();
    s.set_terrain_settings(
        &id,
        TerrainSettings {
            map_scale_denominator: 50_000.,
        },
    )
    .unwrap();
    s.undo().unwrap();
    assert!(s.can_redo());
    assert!(
        !s.set_terrain_settings(
            &id,
            TerrainSettings {
                map_scale_denominator: 25_000.
            }
        )
        .unwrap()
    );
    assert!(s.can_redo());
    for scale in [f64::NAN, f64::INFINITY, 0., -1.] {
        assert!(
            s.set_terrain_settings(
                &id,
                TerrainSettings {
                    map_scale_denominator: scale
                }
            )
            .is_err()
        );
        assert_eq!(s.terrain_document(&id).unwrap(), original);
        assert!(s.can_redo());
    }
    let mut cyclic = original.pipeline.clone();
    cyclic.nodes[0].operation = TerrainOperation::Classic {
        elevation: cyclic.output,
        algorithm: ClassicAlgorithm::LegacyHornLambertV0,
        azimuth_deg: 315.,
        altitude_deg: 45.,
        z_factor: 1.,
    };
    assert!(s.set_terrain_pipeline(&id, cyclic).is_err());
    assert_eq!(s.terrain_document(&id).unwrap(), original);
    s.set_layer_locked(&id, true).unwrap();
    assert!(
        s.set_terrain_settings(
            &id,
            TerrainSettings {
                map_scale_denominator: 60_000.
            }
        )
        .is_err()
    );
    s.set_layer_locked(&id, false).unwrap();
    s.set_terrain_edit_permission(false);
    assert!(
        s.set_terrain_settings(
            &id,
            TerrainSettings {
                map_scale_denominator: 60_000.
            }
        )
        .is_err()
    );
    assert!(s.begin_terrain_edit(&id).is_err());
    assert_eq!(s.terrain_document(&id).unwrap(), original);
}
#[test]
fn gestures_are_transient_single_step_cancelable_and_invalidated_by_undo() {
    let (_dir, mut s, id) = session();
    let before = s.project_json().unwrap();
    let token = s.begin_terrain_edit(&id).unwrap();
    let generation = s.terrain_generation();
    for n in 1..=300 {
        s.preview_terrain_settings(
            token,
            TerrainSettings {
                map_scale_denominator: 25_000. + f64::from(n),
            },
        )
        .unwrap();
    }
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label(), Some("Add terrain"));
    assert!(s.terrain_generation() > generation);
    assert!(s.commit_terrain_edit(token).unwrap());
    assert!(s.commit_terrain_edit(token).is_err());
    assert_eq!(
        s.terrain_settings(&id).unwrap().map_scale_denominator,
        25_300.
    );
    s.undo().unwrap();
    assert_eq!(
        crate::revision::content_json(&s.project_json().unwrap()),
        crate::revision::content_json(&before)
    );
    s.redo().unwrap();
    let token = s.begin_terrain_edit(&id).unwrap();
    s.preview_terrain_settings(
        token,
        TerrainSettings {
            map_scale_denominator: 90_000.,
        },
    )
    .unwrap();
    s.cancel_terrain_edit(token);
    assert_eq!(
        s.terrain_settings(&id).unwrap().map_scale_denominator,
        25_300.
    );
    let token = s.begin_terrain_edit(&id).unwrap();
    s.undo().unwrap();
    assert!(
        s.preview_terrain_settings(
            token,
            TerrainSettings {
                map_scale_denominator: 90_000.
            }
        )
        .is_err()
    );
}
#[test]
fn node_order_wires_enable_validation_and_preset_application_share_commands() {
    let (_dir, mut s, id) = session();
    let original = s.terrain_document(&id).unwrap();
    let order = original
        .pipeline
        .nodes
        .iter()
        .rev()
        .map(|n| n.id)
        .collect::<Vec<_>>();
    s.reorder_terrain_nodes(&id, &order).unwrap();
    let reordered = s.terrain_document(&id).unwrap();
    assert_eq!(reordered.pipeline.output, original.pipeline.output);
    assert_eq!(reordered.pipeline.nodes[0], original.pipeline.nodes[1]);
    assert!(
        s.set_terrain_node_enabled(&id, order[0], false, None)
            .is_err()
    );
    assert_eq!(s.terrain_document(&id).unwrap(), reordered);
    s.undo().unwrap();
    s.save_terrain_preset(&id, "User A").unwrap();
    let library = s.list_terrain_presets();
    assert_eq!(library.len(), 1);
    s.set_terrain_settings(
        &id,
        TerrainSettings {
            map_scale_denominator: 80_000.,
        },
    )
    .unwrap();
    let changed = s.terrain_document(&id).unwrap();
    assert!(s.apply_named_terrain_preset(&id, "User A").unwrap());
    assert_eq!(s.terrain_document(&id).unwrap(), original);
    assert!(!s.apply_named_terrain_preset(&id, "User A").unwrap());
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), changed);
    s.redo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), original);
    s.remove_terrain_preset("User A").unwrap();
    assert!(s.list_terrain_presets().is_empty());
    s.undo().unwrap();
    assert_eq!(s.list_terrain_presets(), library);
    let serialized = s.project_json().unwrap();
    let reloaded = carto_core::Project::from_json(&serialized).unwrap();
    assert_eq!(reloaded.terrain_presets, s.project.terrain_presets);
}

#[test]
fn stale_edits_ancestor_locks_and_invalid_removal_do_not_change_pending_gesture() {
    let (_dir, mut s, id) = session();
    let expected = s.terrain_document(&id).unwrap();
    let token = s.begin_terrain_edit(&id).unwrap();
    s.preview_terrain_settings(
        token,
        TerrainSettings {
            map_scale_denominator: 42_000.,
        },
    )
    .unwrap();
    let generation = s.terrain_generation();
    let (_other_dir, mut other, other_id) = session();
    let foreign_token = other.begin_terrain_edit(&other_id).unwrap();
    assert!(s.commit_terrain_edit(foreign_token).is_err());
    assert_eq!(s.remove_layers(&[] as &[&str]).unwrap(), 0);
    assert!(s.remove_layers(&["invalid-layer-id"]).is_err());
    assert_eq!(s.terrain_generation(), generation);
    assert_eq!(
        s.terrain_preview(token).unwrap().map_scale_denominator,
        Some(42_000.)
    );
    s.commit_terrain_edit(token).unwrap();
    let before = s.project_json().unwrap();
    let mut stale = expected.clone();
    stale.map_scale_denominator = Some(50_000.);
    assert!(
        s.apply_terrain_edit(TerrainEdit {
            layer: s.existing_layer(&id).unwrap(),
            expected,
            replacement: stale
        })
        .is_err()
    );
    assert_eq!(s.project_json().unwrap(), before);
    let terrain = s.project.layers.remove(0);
    let group = Layer::new(
        "locked parent",
        LayerKind::Group {
            children: vec![terrain],
        },
    );
    let group_id = group.id;
    s.project.layers.push(group);
    s.set_layer_locked(&group_id.to_string(), true).unwrap();
    let before = s.project_json().unwrap();
    assert!(
        s.set_terrain_settings(
            &id,
            TerrainSettings {
                map_scale_denominator: 90_000.
            }
        )
        .is_err()
    );
    assert!(s.remove_terrain_layer(&id).is_err());
    assert!(s.begin_terrain_edit(&id).is_err());
    assert_eq!(s.project_json().unwrap(), before);
}

#[test]
fn preset_revision_conflict_and_foreign_asset_reject_before_history_changes() {
    let (_dir, mut s, id) = session();
    s.save_terrain_preset(&id, "Custom").unwrap();
    let original = s.list_terrain_presets().remove(0);
    let before = s.project_json().unwrap();
    let mut stale = original.clone();
    stale.map_scale_denominator = 40_000.;
    assert!(s.put_terrain_preset(stale.clone()).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    stale.revision += 1;
    assert!(s.put_terrain_preset(stale).unwrap());
    s.undo().unwrap();
    assert_eq!(
        crate::revision::content_json(&s.project_json().unwrap()),
        crate::revision::content_json(&before)
    );
    assert!(s.can_redo());
    let expected = s.terrain_document(&id).unwrap();
    let mut replacement = expected.clone();
    // A structurally valid foreign inventory entry is still not admitted into
    // this session's retained asset pool by a model edit.
    replacement.managed_files.push(ManagedTerrainFile {
        path: "assets/terrain/foreign.bin".into(),
        sha256: "ab".repeat(32),
        bytes: 1,
    });
    replacement.validate_storage().unwrap();
    assert!(
        s.apply_terrain_edit(TerrainEdit {
            layer: s.existing_layer(&id).unwrap(),
            expected,
            replacement
        })
        .is_err()
    );
    assert_eq!(
        crate::revision::content_json(&s.project_json().unwrap()),
        crate::revision::content_json(&before)
    );
    assert!(s.can_redo());
}

#[test]
fn degree_preset_branches_remap_elevation_ids_and_undo_exactly() {
    let (_dir, mut session, layer) = session();
    let before = session.terrain_document(&layer).unwrap();
    let ids: Vec<_> = (0..5).map(|_| TerrainNodeId::new()).collect();
    let input = |i: usize| TerrainInput::Node { id: ids[i] };
    let operations = [
        TerrainOperation::GaussianV1 {
            elevation: TerrainInput::OriginalElevation,
            sigma_m: 20.0,
            truncate_sigma: 3.0,
        },
        TerrainOperation::SlopeDegreesV1 {
            elevation: input(0),
        },
        TerrainOperation::AspectDegreesV1 {
            elevation: input(0),
        },
        TerrainOperation::Classic {
            elevation: input(0),
            algorithm: ClassicAlgorithm::HornLambertV1,
            azimuth_deg: 270.0,
            altitude_deg: 45.0,
            z_factor: 1.0,
        },
        TerrainOperation::ShadeToColorV1 { shade: input(3) },
    ];
    let preset = TerrainPreset {
        version: PRESET_VERSION,
        id: "Physical fields".into(),
        revision: 1,
        map_scale_denominator: 50000.0,
        pipeline: TerrainPipeline {
            version: PIPELINE_VERSION,
            nodes: operations
                .into_iter()
                .zip(&ids)
                .map(|(operation, id)| TerrainNode {
                    id: *id,
                    enabled: true,
                    bypass: None,
                    operation,
                })
                .collect(),
            output: input(4),
        },
    };
    preset.validate().unwrap();
    session.apply_terrain_preset(&layer, &preset).unwrap();
    let applied = session.terrain_document(&layer).unwrap();
    applied.validate_storage().unwrap();
    let destination = applied.pipeline.nodes[0].id;
    assert_eq!(destination, before.pipeline.nodes[0].id);
    assert_ne!(destination, ids[0]);
    assert_eq!(
        applied.pipeline.nodes[1].operation,
        TerrainOperation::SlopeDegreesV1 {
            elevation: TerrainInput::Node { id: destination }
        }
    );
    assert_eq!(
        applied.pipeline.nodes[2].operation,
        TerrainOperation::AspectDegreesV1 {
            elevation: TerrainInput::Node { id: destination }
        }
    );
    session.undo().unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), before);
    session.redo().unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), applied);
}

#[test]
fn tone_preset_remaps_all_edges_and_bypass_without_changing_source() {
    let (_dir, mut session, layer) = session();
    let before = session.terrain_document(&layer).unwrap();
    let ids: Vec<_> = (0..8).map(|_| TerrainNodeId::new()).collect();
    let input = |i: usize| TerrainInput::Node { id: ids[i] };
    let operations = [
        TerrainOperation::Classic {
            elevation: TerrainInput::OriginalElevation,
            algorithm: ClassicAlgorithm::HornLambertV1,
            azimuth_deg: 315.,
            altitude_deg: 45.,
            z_factor: 1.,
        },
        TerrainOperation::AerialPerspectiveV1 {
            shade: input(0),
            elevation: TerrainInput::OriginalElevation,
            range_m: [-100., 4000.],
            strength: 0.4,
            brightness: 0.9,
        },
        TerrainOperation::CurveV1 {
            shade: input(1),
            points: vec![[0., 0.1], [0.6, 0.8], [1., 1.]],
        },
        TerrainOperation::LevelsV1 {
            shade: input(2),
            input_range: [0.1, 0.9],
            gamma: 1.8,
            output_range: [0.05, 0.95],
        },
        TerrainOperation::ClampShadeV1 {
            shade: input(3),
            range: [0.2, 0.8],
        },
        TerrainOperation::BlurShadeV1 {
            shade: input(4),
            sigma_m: 20.,
            truncate_sigma: 3.,
        },
        TerrainOperation::UnsharpShadeV1 {
            shade: input(5),
            sigma_m: 10.,
            truncate_sigma: 3.,
            amount: 1.5,
        },
        TerrainOperation::ShadeToColorV1 { shade: input(6) },
    ];
    let mut preset = TerrainPreset {
        version: PRESET_VERSION,
        id: "Tone".into(),
        revision: 1,
        map_scale_denominator: 50000.,
        pipeline: TerrainPipeline {
            version: PIPELINE_VERSION,
            nodes: operations
                .into_iter()
                .zip(&ids)
                .map(|(operation, id)| TerrainNode {
                    id: *id,
                    enabled: true,
                    bypass: None,
                    operation,
                })
                .collect(),
            output: input(7),
        },
    };
    // A stored but bypassed stage remains durable and its bypass must be remapped.
    preset.pipeline.nodes[4].enabled = false;
    preset.pipeline.nodes[4].bypass = Some(input(3));
    preset.validate().unwrap();
    session.apply_terrain_preset(&layer, &preset).unwrap();
    let applied = session.terrain_document(&layer).unwrap();
    applied.validate_storage().unwrap();
    let mapping: BTreeMap<_, _> = ids
        .iter()
        .copied()
        .zip(applied.pipeline.nodes.iter().map(|n| n.id))
        .collect();
    for (original, actual) in preset.pipeline.nodes.iter().zip(&applied.pipeline.nodes) {
        let expected: Vec<_> = original
            .operation
            .typed_inputs()
            .into_iter()
            .map(|(edge, ty)| {
                let edge = match edge {
                    TerrainInput::Node { id } => TerrainInput::Node { id: mapping[&id] },
                    other => other,
                };
                (edge, ty)
            })
            .collect();
        assert_eq!(actual.operation.typed_inputs(), expected);
    }
    assert_eq!(
        applied.pipeline.nodes[4].bypass,
        Some(TerrainInput::Node {
            id: mapping[&ids[3]]
        })
    );
    assert!(!applied.pipeline.nodes[4].enabled);
    assert_eq!(applied.sources, before.sources);
    assert_eq!(applied.managed_files, before.managed_files);
    assert_eq!(applied.preprocessing, before.preprocessing);
    let decoded: TerrainDocument =
        serde_json::from_str(&serde_json::to_string(&applied).unwrap()).unwrap();
    assert_eq!(decoded, applied);
    session.undo().unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), before);
    session.redo().unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), applied);
}

#[test]
fn illumination_preset_remaps_physical_inputs_and_undo_retains_stored_quality() {
    let (_dir, mut session, layer) = session();
    let before = session.terrain_document(&layer).unwrap();
    let ids: Vec<_> = (0..5).map(|_| TerrainNodeId::new()).collect();
    let input = |i: usize| TerrainInput::Node { id: ids[i] };
    let operations = [
        TerrainOperation::GaussianV1 {
            elevation: TerrainInput::OriginalElevation,
            sigma_m: 30.0,
            truncate_sigma: 3.0,
        },
        TerrainOperation::LocalCurvatureLightV1 {
            elevation: input(0),
            radius_m: 90.0,
            curvature_scale_per_m: 0.001,
            azimuth_deg: 315.0,
            altitude_deg: 45.0,
            z_factor: 1.0,
            max_turn_deg: -30.0,
            strength: 0.75,
        },
        TerrainOperation::HorizonSkyViewV1 {
            elevation: input(0),
            radius_m: 300.0,
            preview: TerrainHorizonSamplingV1 {
                directions: 8,
                sample_spacing_m: 60.0,
            },
            final_sampling: TerrainHorizonSamplingV1 {
                directions: 32,
                sample_spacing_m: 30.0,
            },
        },
        TerrainOperation::CombineShadeV1 {
            inputs: vec![
                WeightedShade {
                    input: input(1),
                    weight: 1.0,
                },
                WeightedShade {
                    input: input(2),
                    weight: 1.0,
                },
            ],
        },
        TerrainOperation::ShadeToColorV1 { shade: input(3) },
    ];
    let preset = TerrainPreset {
        version: PRESET_VERSION,
        id: "Finite local illumination".into(),
        revision: 1,
        map_scale_denominator: 25_000.0,
        pipeline: TerrainPipeline {
            version: PIPELINE_VERSION,
            nodes: operations
                .into_iter()
                .zip(&ids)
                .map(|(operation, id)| TerrainNode {
                    id: *id,
                    enabled: true,
                    bypass: None,
                    operation,
                })
                .collect(),
            output: input(4),
        },
    };
    preset.validate().unwrap();
    session.apply_terrain_preset(&layer, &preset).unwrap();
    let applied = session.terrain_document(&layer).unwrap();
    applied.validate_storage().unwrap();
    let elevation = TerrainInput::Node {
        id: applied.pipeline.nodes[0].id,
    };
    assert_ne!(elevation, input(0));
    for i in [1, 2] {
        assert_eq!(
            applied.pipeline.nodes[i].operation.typed_inputs(),
            vec![(elevation, TerrainValueType::Elevation)]
        );
    }
    let TerrainOperation::HorizonSkyViewV1 {
        preview,
        final_sampling,
        ..
    } = applied.pipeline.nodes[2].operation
    else {
        panic!()
    };
    assert_eq!(preview.sample_spacing_m, 60.0);
    assert_eq!(final_sampling.directions, 32);
    assert_eq!(applied.sources, before.sources);
    assert_eq!(applied.managed_files, before.managed_files);
    let decoded: TerrainDocument =
        serde_json::from_str(&serde_json::to_string(&applied).unwrap()).unwrap();
    assert_eq!(decoded, applied);
    session.undo().unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), before);
    session.redo().unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), applied);
}

#[test]
fn builtin_generalization_presets_remap_once_undo_and_preserve_source_assets() {
    let (_dir, mut session, layer) = session();
    let before = session.terrain_document(&layer).unwrap();
    let library = session.list_terrain_presets();
    for preset in builtin_generalization_presets().unwrap() {
        assert!(
            session
                .apply_builtin_terrain_preset(&layer, &preset.id)
                .unwrap()
        );
        let applied = session.terrain_document(&layer).unwrap();
        applied.validate_storage().unwrap();
        assert_eq!(applied.sources, before.sources);
        assert_eq!(applied.processing, before.processing);
        assert_eq!(applied.preprocessing, before.preprocessing);
        assert_eq!(applied.managed_files, before.managed_files);
        assert_eq!(session.list_terrain_presets(), library);
        assert_eq!(
            applied.map_scale_denominator,
            Some(preset.map_scale_denominator)
        );
        assert_eq!(applied.pipeline.nodes[0].id, before.pipeline.nodes[0].id);
        let ids: Vec<_> = applied.pipeline.nodes.iter().map(|n| n.id).collect();
        assert_eq!(
            applied.pipeline.nodes[4].operation,
            TerrainOperation::ScaleBlendShadeV1 {
                fine: TerrainInput::Node { id: ids[2] },
                coarse: TerrainInput::Node { id: ids[3] },
                scale_anchors: [25_000.0, 500_000.0],
            }
        );
        assert!(
            !session
                .apply_builtin_terrain_preset(&layer, &preset.id)
                .unwrap()
        );
        session.undo().unwrap();
        assert_eq!(session.terrain_document(&layer).unwrap(), before);
        session.redo().unwrap();
        assert_eq!(session.terrain_document(&layer).unwrap(), applied);
        let serialized = session.project_json().unwrap();
        let decoded = carto_core::Project::from_json(&serialized).unwrap();
        assert_eq!(decoded, session.project);
        session.undo().unwrap();
    }
    let snapshot = session.project_json().unwrap();
    assert!(
        session
            .apply_builtin_terrain_preset(&layer, "missing-preset")
            .is_err()
    );
    assert_eq!(session.project_json().unwrap(), snapshot);
}

#[test]
fn tint_preset_node_edits_undo_and_save_as_preserve_exact_metres_and_assets() {
    let (dir, mut session, layer) = session();
    let before = session.terrain_document(&layer).unwrap();
    let id = TerrainNodeId::new();
    let pipeline = TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes: vec![TerrainNode {
            id,
            enabled: true,
            bypass: None,
            operation: TerrainOperation::TintV1 {
                elevation: TerrainInput::OriginalElevation,
                stops: vec![
                    TerrainTintStop {
                        elevation_m: -100.12345678901234,
                        srgb: [0.1, 0.2, 0.7, 0.4],
                    },
                    TerrainTintStop {
                        elevation_m: 0.,
                        srgb: [0.2, 0.6, 0.1, 1.],
                    },
                    TerrainTintStop {
                        elevation_m: 4500.5,
                        srgb: [1.; 4],
                    },
                ],
                stepped: false,
                reference_m: 0.1234567890123456,
            },
        }],
        output: TerrainInput::Node { id },
    };
    session
        .set_terrain_pipeline(&layer, pipeline.clone())
        .unwrap();
    session
        .save_terrain_preset(&layer, "Land and depth")
        .unwrap();
    let original = session.terrain_document(&layer).unwrap();
    let mut node = pipeline.nodes[0].clone();
    let TerrainOperation::TintV1 {
        stepped,
        reference_m,
        ..
    } = &mut node.operation
    else {
        panic!()
    };
    *stepped = true;
    *reference_m = 125.5;
    session.set_terrain_node(&layer, node).unwrap();
    let edited = session.terrain_document(&layer).unwrap();
    session.undo().unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), original);
    session.redo().unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), edited);
    session
        .apply_named_terrain_preset(&layer, "Land and depth")
        .unwrap();
    assert_eq!(session.terrain_document(&layer).unwrap(), original);
    assert_eq!(original.sources, before.sources);
    assert_eq!(original.managed_files, before.managed_files);
    assert_eq!(original.processing, before.processing);
    let package = dir.path().join("tint.bcarto");
    session.save_package(&package).unwrap();
    let mut reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.terrain_document(&layer).unwrap(), original);
    let copy = dir.path().join("tint-copy.bcarto");
    reopened.save_package(&copy).unwrap();
    let copy_session = Session::open_package(&copy).unwrap();
    assert_eq!(copy_session.terrain_document(&layer).unwrap(), original);
    assert_eq!(
        copy_session.list_terrain_presets(),
        session.list_terrain_presets()
    );
    for asset in &original.managed_files {
        assert_eq!(
            std::fs::read(package.join(&asset.path)).unwrap(),
            std::fs::read(copy.join(&asset.path)).unwrap()
        );
    }
}

#[test]
fn editor_many_candidate_previews_commit_once_and_invalid_candidate_keeps_last_valid() {
    let (_dir, mut s, id) = session();
    let original = s.terrain_document(&id).unwrap();
    let saved = s.project_json().unwrap();
    let token = s.begin_terrain_edit(&id).unwrap();
    for altitude in [10., 20., 30., 40.] {
        let mut node = original.pipeline.nodes[0].clone();
        if let TerrainOperation::Classic { altitude_deg, .. } = &mut node.operation {
            *altitude_deg = altitude;
        } else {
            panic!("initial light");
        }
        s.preview_terrain_node(token, node).unwrap();
        assert_eq!(s.project_json().unwrap(), saved);
    }
    let valid = s.terrain_preview(token).unwrap();
    let mut bad = valid.pipeline.clone();
    bad.nodes[0].operation = TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.,
        altitude_deg: 0.,
        z_factor: 1.,
    };
    assert!(s.preview_terrain_candidate(token, bad, 25000.).is_err());
    assert_eq!(s.terrain_preview(token).unwrap(), valid);
    assert!(s.commit_terrain_edit(token).unwrap());
    assert_eq!(s.terrain_document(&id).unwrap(), valid);
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), original);
    s.redo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), valid);
    let token = s.begin_terrain_edit(&id).unwrap();
    assert!(!s.commit_terrain_edit(token).unwrap());
}
#[test]
fn editor_compare_preserves_current_draft_and_reset_is_one_reversible_settings_edit() {
    let (_dir, mut s, id) = session();
    let original = s.terrain_document(&id).unwrap();
    let baseline = s.capture_terrain_editor_baseline(&id).unwrap();
    s.set_terrain_settings(
        &id,
        TerrainSettings {
            map_scale_denominator: 50_000.,
        },
    )
    .unwrap();
    let current = s.terrain_document(&id).unwrap();
    let token = s.begin_terrain_edit(&id).unwrap();
    s.preview_terrain_candidate(token, current.pipeline.clone(), 100_000.)
        .unwrap();
    let pending = s.terrain_preview(token).unwrap();
    let saved = s.project_json().unwrap();
    let layer = s.existing_layer(&id).unwrap();
    s.set_terrain_compare_original(&baseline, true).unwrap();
    assert_eq!(s.project_json().unwrap(), saved);
    assert_eq!(s.terrain_render_document(layer, &current), &original);
    assert_eq!(s.terrain_preview(token).unwrap(), pending);
    assert!(s.end_terrain_comparisons());
    assert_eq!(s.terrain_render_document(layer, &current), &pending);
    s.commit_terrain_edit(token).unwrap();
    let edited = s.terrain_document(&id).unwrap();
    assert!(s.reset_terrain_to_baseline(&baseline).unwrap());
    assert_eq!(s.terrain_document(&id).unwrap(), original);
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), edited);
    s.set_layer_locked(&id, true).unwrap();
    assert!(s.capture_terrain_editor_baseline(&id).is_ok());
    assert!(s.set_terrain_compare_original(&baseline, true).is_err());
}
#[test]
fn editor_graph_compositions_removal_and_order_preserve_explicit_connections() {
    let (_dir, mut s, id) = session();
    let original = s.terrain_document(&id).unwrap();
    let light = original.pipeline.nodes[0].id;
    let shade = TerrainInput::Node { id: light };
    let tone = compose_terrain_tone(original.pipeline.clone(), shade, "curve_v1").unwrap();
    assert_eq!(tone.nodes.len(), 3);
    let curve = tone.nodes[2].id;
    assert!(remove_terrain_pipeline_node(tone.clone(), curve, None).is_err());
    assert_eq!(
        remove_terrain_pipeline_node(tone.clone(), curve, Some(shade)).unwrap(),
        original.pipeline
    );
    let mut order: Vec<_> = tone.nodes.iter().map(|n| n.id).collect();
    order.reverse();
    let reversed = reorder_terrain_pipeline(tone.clone(), &order).unwrap();
    assert_eq!(reversed.output, tone.output);
    for n in &tone.nodes {
        assert_eq!(reversed.nodes.iter().find(|m| m.id == n.id), Some(n));
    }
    let lake = compose_terrain_lake_flattening(
        tone,
        TerrainInput::Node { id: curve },
        LayerId::new(),
        None,
        60.,
    )
    .unwrap();
    assert_eq!(lake.nodes.len(), 6);
    assert!(lake.validate().is_ok());
    let tinted = compose_terrain_tint(
        lake,
        TerrainInput::Node { id: curve },
        TerrainInput::OriginalElevation,
        0.8,
    )
    .unwrap();
    assert!(matches!(
        tinted.nodes.last().unwrap().operation,
        TerrainOperation::ModulateColorV1 { strength: 0.8, .. }
    ));
    let before = s.project_json().unwrap();
    let token = s.begin_terrain_edit(&id).unwrap();
    s.preview_terrain_pipeline(token, tinted).unwrap();
    s.cancel_terrain_edit(token);
    assert_eq!(s.project_json().unwrap(), before);
}
#[test]
fn editor_preset_rename_duplicate_are_revision_checked_single_commands() {
    let (_dir, mut s, id) = session();
    s.save_terrain_preset(&id, "Original").unwrap();
    let before = s.project_json().unwrap();
    assert!(s.rename_terrain_preset("Original", 2, "Renamed").is_err());
    assert!(
        s.duplicate_terrain_preset("Original", 1, "Original")
            .is_err()
    );
    assert_eq!(s.project_json().unwrap(), before);
    s.duplicate_terrain_preset("Original", 1, "Copy").unwrap();
    let copied = s.project_json().unwrap();
    assert_eq!(s.list_terrain_presets().len(), 2);
    s.undo().unwrap();
    assert_eq!(
        crate::revision::content_json(&s.project_json().unwrap()),
        crate::revision::content_json(&before)
    );
    s.redo().unwrap();
    assert_eq!(
        crate::revision::content_json(&s.project_json().unwrap()),
        crate::revision::content_json(&copied)
    );
    s.rename_terrain_preset("Copy", 1, "Renamed").unwrap();
    assert_eq!(s.list_terrain_presets().len(), 2);
    s.undo().unwrap();
    let undone = s.project_json().unwrap();
    assert_eq!(
        crate::revision::content_json(&undone),
        crate::revision::content_json(&copied)
    );
    assert!(s.rename_terrain_preset("Copy", 1, "\n").is_err());
    assert_eq!(s.project_json().unwrap(), undone, "a refusal bumps nothing");
}
#[test]
fn editor_support_preflight_catches_fixed_grid_halo_without_source_or_mask_io() {
    let (_dir, mut s, id) = session();
    let doc = s.terrain_document(&id).unwrap();
    let token = s.begin_terrain_edit(&id).unwrap();
    let mut sky = default_terrain_node("horizon_sky_view_v1", &[], None).unwrap();
    if let TerrainOperation::HorizonSkyViewV1 { radius_m, .. } = &mut sky.operation {
        *radius_m = 10_000.;
    }
    let mut pipeline = doc.pipeline.clone();
    pipeline.nodes.push(sky);
    let before = s.project_json().unwrap();
    let history_before = (s.can_undo(), s.can_redo());
    assert!(s.preview_terrain_pipeline(token, pipeline.clone()).is_err());
    assert!(s.set_terrain_editor_pipeline(&id, pipeline).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!((s.can_undo(), s.can_redo()), history_before);
    assert_eq!(s.terrain_preview(token).unwrap(), doc);
    let ao = builtin_terrain_presets().unwrap().pop().unwrap();
    assert_eq!(ao.id, "multidirectional-sky-view-v1-25000");
    assert_eq!(ao.revision, 1);
    assert_eq!(ao.pipeline.nodes.len(), 4);
    s.apply_terrain_preset(&id, &ao).unwrap();
    let applied = s.terrain_document(&id).unwrap();
    assert!(terrain_editor_diagnostics(&applied).is_empty());
    assert_eq!(applied.sources, doc.sources);
    assert_eq!(applied.processing, doc.processing);
}

#[test]
fn editor_atomic_begin_rejects_stale_settings_source_and_reused_document_identity() {
    let (_dir, mut session, id) = session();
    let original = session.terrain_document(&id).unwrap();
    let baseline = session.capture_terrain_editor_baseline(&id).unwrap();
    session
        .set_terrain_settings(
            &id,
            TerrainSettings {
                map_scale_denominator: 50_000.,
            },
        )
        .unwrap();
    let changed = session.project_json().unwrap();
    assert!(
        session
            .begin_terrain_editor_edit(&baseline, &original.pipeline, 25_000.)
            .is_err()
    );
    assert_eq!(session.project_json().unwrap(), changed);
    let token = session
        .begin_terrain_editor_edit(&baseline, &original.pipeline, 50_000.)
        .unwrap();
    session.cancel_terrain_edit(token);
    session.load_project_json(&changed).unwrap();
    assert!(
        session
            .begin_terrain_editor_edit(&baseline, &original.pipeline, 50_000.)
            .is_err()
    );
    assert!(!session.can_undo());
    let current = session.capture_terrain_editor_baseline(&id).unwrap();
    let layer = session.existing_layer(&id).unwrap();
    if let LayerKind::Terrain { document } = &mut session.project.layer_mut(layer).unwrap().kind {
        document.processing.as_mut().unwrap().grid.resolution_m *= 2.;
    }
    assert!(
        session
            .begin_terrain_editor_edit(&current, &original.pipeline, 50_000.)
            .is_err()
    );
}
#[test]
fn editor_effective_scale_and_horizon_metadata_come_from_shared_resolvers() {
    let (_dir, s, id) = session();
    let presets = builtin_terrain_presets().unwrap();
    let blend = presets[0]
        .pipeline
        .nodes
        .iter()
        .find(|n| matches!(n.operation, TerrainOperation::ScaleBlendShadeV1 { .. }))
        .unwrap();
    let details = s
        .terrain_node_effective_details(&id, blend, (25_000_f64 * 500_000.).sqrt())
        .unwrap();
    assert!(details.iter().any(|s| s.contains("0.5000")));
    let sky = default_terrain_node("horizon_sky_view_v1", &[], None).unwrap();
    let details = s
        .terrain_node_effective_details(&id, &sky, 25_000.)
        .unwrap();
    assert!(
        details
            .iter()
            .any(|s| s.contains("Preview: 8 directions × 5"))
    );
    assert!(
        details
            .iter()
            .any(|s| s.contains("Final: 16 directions × 10"))
    );
}
