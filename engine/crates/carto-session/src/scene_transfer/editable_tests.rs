use super::*;
use crate::{scene_profile::ProfileEdit, terrain::test_support::terrain_session};
use carto_core::{
    LayerId,
    derived::DerivedRecipe,
    editable::{Edit, EditRequest, Resolution, Vertex},
    scene_profile::{ProfileSettings, PublishQuality, TransferRule},
};
use std::{path::Path, sync::Arc};

fn edit(s: &mut Session, id: LayerId, edit: Edit) -> LayerId {
    let request = EditRequest {
        expected_revision: s.revision(),
        edit,
    };
    let id = id.to_string();
    let preview = s.editable_preview(&id, request, Arc::default()).unwrap();
    s.editable_apply(&id, preview.review, Arc::default())
        .unwrap()
        .layer_id
}

fn lakes(s: &mut Session) -> (LayerId, LayerId) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/tetons/lakes.geojson");
    let source = s
        .import_vector(&path, Some("Lakes"))
        .unwrap()
        .id
        .parse()
        .unwrap();
    let copy = edit(
        s,
        source,
        Edit::Fork {
            name: "My shoreline".into(),
            key_column: "gnis_id".into(),
        },
    );
    (source, copy)
}

fn revise_jenny(s: &mut Session, copy: LayerId) {
    let jenny = s
        .editable_get(&copy.to_string(), Arc::default())
        .unwrap()
        .features
        .into_iter()
        .find(|f| f.sources.contains("01590084"))
        .unwrap();
    assert_eq!(
        edit(
            s,
            copy,
            Edit::MoveVertex {
                id: jenny.id,
                at: Vertex {
                    part: 0,
                    ring: 0,
                    index: 46,
                },
                position: [-110.72066, 43.765085],
            },
        ),
        copy
    );
}

#[test]
fn edited_water_needs_a_new_profile_review_and_explicit_credit_after_reopen() {
    let (dir, mut s, terrain) = terrain_session();
    let terrain_id = s.existing_layer(&terrain).unwrap();
    let LayerKind::Terrain { document } = &mut s.project.layer_mut(terrain_id).unwrap().kind else {
        unreachable!()
    };
    document.sources[0].provenance.license = "CC0".into();
    document.sources[0].provenance.attribution = "Test survey".into();
    let (_, water) = lakes(&mut s);
    let created = s
        .create_terrain_scene(&terrain, "Guide", None, None, s.revision())
        .unwrap();
    let scene = created.scene_id;
    s.set_scene_appearance(
        &scene,
        "alpine",
        true,
        Some(&water.to_string()),
        true,
        s.revision(),
    )
    .unwrap();
    let settings = ProfileSettings {
        version: 1,
        target: PublishTarget::Model,
        units: PublishUnits::Metres,
        size: None,
        view_id: None,
        clip: created.crop,
        height_factor: 1.,
        pivot_m: 0.,
        quality: PublishQuality::Draft,
        byte_limit: 2 << 20,
        triangle_limit: 131_072,
        layers: vec![
            TransferRule {
                layer_id: terrain_id,
                required: true,
                mode: TransferMode::Preserve,
            },
            TransferRule {
                layer_id: water,
                required: true,
                mode: TransferMode::Bake,
            },
        ],
    };
    let profile = s
        .edit_scene_profile(
            &scene,
            ProfileEdit::Create {
                name: "Model".into(),
                settings: settings.clone(),
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    let plan = |s: &Session| {
        s.scene_transfer_plan(&scene, &profile, s.revision())
            .unwrap()
    };
    let check = |s: &Session, review: &TransferApproval| {
        s.authorize_scene_transfer(&scene, &profile, s.revision(), review)
    };
    let mut review = plan(&s).template;
    assert!(review.layers[1].attribution.is_empty());
    for row in &mut review.layers {
        row.losses_confirmed = true;
        row.site_reviewed = true;
        row.rights_confirmed = true;
    }
    assert!(check(&s, &review).is_err());
    review.layers[1].attribution = "USGS NHD with local edits".into();
    assert_eq!(
        check(&s, &review).unwrap().manifest.attribution,
        ["Test survey", "USGS NHD with local edits"]
    );
    revise_jenny(&mut s, water);
    assert!(s.scene_profiles(&scene).unwrap().profiles[0].stale);
    assert!(check(&s, &review).is_err());
    s.edit_scene_profile(
        &scene,
        ProfileEdit::Update {
            id: profile.parse().unwrap(),
            name: "Model".into(),
            settings,
        },
        s.revision(),
    )
    .unwrap();
    let package = dir.path().join("edited.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let s = Session::open_package(&package).unwrap();
    assert!(check(&s, &review).is_err());
    let updated = plan(&s);
    assert_ne!(updated.fingerprint, review.fingerprint);
    assert!(!updated.template.layers[1].rights_confirmed);
    review.fingerprint = updated.fingerprint;
    check(&s, &review).unwrap();
}

#[test]
fn editable_water_blocks_unverifiable_origins_and_changed_generations() {
    let mut s = Session::new("Lakes");
    let (source, water) = lakes(&mut s);
    revise_jenny(&mut s, water);
    let check = |s: &Session| disposition(s, water, true, TransferMode::Bake);
    assert_eq!(check(&s).unwrap(), None);
    assert!(disposition(&s, water, true, TransferMode::Preserve).is_err());
    let clean = s.project.clone();
    let descriptor = clean.layer(water).unwrap().derived_result.as_ref().unwrap();
    let DerivedRecipe::EditableV1 { base_table, .. } = &descriptor.recipe else {
        unreachable!()
    };
    let restricted = serde_json::json!({"edition":"unverified"});
    s.project.layer_mut(source).unwrap().source = Some(LayerSource::Catalog {
        snapshot: restricted.clone(),
    });
    assert!(check(&s).is_err());
    // Matching rows from another local import are not the reviewed origin.
    s.project.layer_mut(source).unwrap().source = Some(LayerSource::LocalFileV1 {
        file: "replacement.geojson".into(),
        driver: "GeoJSON".into(),
        sublayer: "lakes".into(),
        sha256: "0".repeat(64),
        selection: serde_json::json!({}),
    });
    assert!(check(&s).is_err());
    s.project = clean.clone();
    s.project
        .layer_mut(water)
        .unwrap()
        .derived_result
        .as_mut()
        .unwrap()
        .catalog_snapshot = Some(restricted);
    assert!(check(&s).is_err());
    s.project = clean.clone();
    s.project.layer_mut(water).unwrap().derived_result = None;
    assert!(check(&s).is_err());
    s.project = clean.clone();
    s.project.layers.retain(|layer| layer.id != source);
    assert!(check(&s).is_err());
    s.project = clean.clone();
    let current = crate::terrain_masks::request(&s.project, water, None)
        .unwrap()
        .table;
    let parent = crate::terrain_masks::request(&s.project, source, None)
        .unwrap()
        .table;
    assert_ne!(&current, base_table);
    for table in [&parent, &current, base_table] {
        // Simulate an out-of-band change with no document revision or geometry edit.
        let table = carto_data::quote_ident(table);
        let db = s.database().unwrap();
        db.execute_batch(&format!("BEGIN; UPDATE {table} SET name = 'changed'"))
            .unwrap();
        assert!(check(&s).is_err());
        db.execute_batch("ROLLBACK").unwrap();
        check(&s).unwrap();
    }
}

#[test]
fn a_restricted_generation_cannot_borrow_another_forks_origin() {
    let mut s = Session::new("Lakes");
    let (source, water) = lakes(&mut s);
    let clean = s.project.clone();
    s.project.layer_mut(source).unwrap().source = Some(LayerSource::Catalog {
        snapshot: serde_json::json!({"edition":"restricted"}),
    });
    let other = edit(
        &mut s,
        source,
        Edit::Fork {
            name: "Different edition".into(),
            key_column: "gnis_id".into(),
        },
    );
    let donor = s.project.layer(other).unwrap().clone();
    let donor_record = donor.derived_result.unwrap();
    assert!(donor_record.catalog_snapshot.is_some());
    s.project = clean;
    let layer = s.project.layer_mut(water).unwrap();
    layer.kind = donor.kind;
    let record = layer.derived_result.as_mut().unwrap();
    record.content_snapshot = donor_record.content_snapshot;
    s.project.validate_terrain_storage().unwrap();
    let check = |s: &Session| disposition(s, water, true, TransferMode::Bake);
    assert!(check(&s).is_err());
    // Copying the donor's operation record cannot establish this origin either.
    s.project
        .layer_mut(water)
        .unwrap()
        .derived_result
        .as_mut()
        .unwrap()
        .operation_id = donor_record.operation_id;
    assert!(check(&s).is_err());
    revise_jenny(&mut s, water);
    assert!(check(&s).is_err());
}

#[test]
fn clearing_refresh_decisions_or_editing_a_legacy_copy_cannot_grant_rights() {
    let mut s = Session::new("Lakes");
    let (source, water) = lakes(&mut s);
    let check = |s: &Session| disposition(s, water, true, TransferMode::Bake);
    let clean = s.project.clone();
    s.set_column(&source.to_string(), "name", "'incoming'")
        .unwrap();
    edit(
        &mut s,
        water,
        Edit::Resolve {
            key: "01590084".into(),
            choice: Resolution::UseIncoming,
        },
    );
    // Restore the original edition while retaining the refreshed local data.
    let refreshed = s.project.layer(water).unwrap().clone();
    s.undo().unwrap();
    s.undo().unwrap();
    check(&s).unwrap();
    *s.project.layer_mut(water).unwrap() = refreshed;
    assert!(check(&s).is_err());
    let record = s
        .project
        .layer_mut(water)
        .unwrap()
        .derived_result
        .as_mut()
        .unwrap();
    let DerivedRecipe::EditableV1 { decisions, .. } = &mut record.recipe else {
        unreachable!()
    };
    assert!(!decisions.is_empty());
    decisions.clear();
    assert!(check(&s).is_err());
    s.project = clean;
    let record = s
        .project
        .layer_mut(water)
        .unwrap()
        .derived_result
        .as_mut()
        .unwrap();
    record.operation_id = "0".repeat(64);
    assert!(check(&s).is_err());
    revise_jenny(&mut s, water);
    assert!(check(&s).is_err());
}
