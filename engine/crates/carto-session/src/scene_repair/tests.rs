use super::*;
use crate::terrain::test_support::terrain_session;
use carto_core::{
    Crs, Layer, LayerKind, VectorSource, VectorStyle,
    scene_feature::{SceneHeight, SceneRole},
};
use uuid::Uuid;
fn sample() -> SceneFeature {
    SceneFeature {
        id: Uuid::new_v4(),
        layer: carto_core::LayerId::new(),
        key_column: "code".into(),
        key: "jenny".into(),
        geometry_hash: "a".repeat(64),
        source_version: "b".repeat(64),
        role: SceneRole::Area,
        height: SceneHeight::Ground,
        visible: false,
        suppressed: true,
        anchor: [2600050., 1199945.],
        style_scale_denominator: 24000.,
    }
}
#[test]
fn repair_preserves_identity_and_manual_intent() {
    let before = sample();
    let mut candidate = sample();
    candidate.key = "south".into();
    candidate.anchor = [12., 16.];
    candidate.visible = true;
    candidate.geometry_hash = "c".repeat(64);
    let repaired = preserve(&before, candidate.clone()).unwrap();
    assert_eq!(repaired.id, before.id);
    assert_eq!(repaired.anchor, before.anchor);
    assert_eq!(repaired.geometry_hash, candidate.geometry_hash);
    assert_eq!(repaired.layer, candidate.layer);
    assert!(!repaired.visible && !repaired.suppressed);
    candidate.role = SceneRole::Marker;
    assert!(preserve(&before, candidate).is_err());
}

#[test]
fn missing_keys_are_not_reassigned_by_order_and_suppression_is_undoable() {
    let (_dir, mut s, terrain) = terrain_session();
    let layer = Layer::new(
        "Lakes",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "missing_lakes".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    let mut f = sample();
    f.layer = layer.id;
    f.suppressed = false;
    f.visible = true;
    s.project.layers.push(layer);
    let id = s
        .create_terrain_scene(&terrain, "Tetons", None, None, s.revision())
        .unwrap()
        .scene_id;
    let edit = SetSceneFeatures::new(target(&s.project, &id).unwrap(), vec![f.clone()]);
    s.commit_scene_edit(Box::new(edit)).unwrap();
    let mut request = RepairRequest {
        feature_id: f.id.to_string(),
        replacement: None,
        suppress: false,
    };
    let broken = s.review_scene_repair(&id, request.clone()).unwrap();
    assert_eq!(broken.status, "unresolved");
    assert!(!broken.can_apply);
    request.suppress = true;
    let review = s.review_scene_repair(&id, request.clone()).unwrap();
    assert!(
        s.apply_scene_repair(&id, request.clone(), &broken.signature, review.revision)
            .is_err()
    );
    assert!(
        s.apply_scene_repair(&id, request.clone(), &review.signature, review.revision)
            .unwrap()
    );
    assert!(target(&s.project, &id).unwrap().features[0].suppressed);
    let reopened = carto_core::Project::from_json(&s.project.to_json().unwrap()).unwrap();
    assert_eq!(target(&reopened, &id).unwrap().features[0].anchor, f.anchor);
    assert!(target(&reopened, &id).unwrap().features[0].suppressed);
    s.undo().unwrap();
    assert_eq!(target(&s.project, &id).unwrap().features, [f]);
    assert!(
        s.apply_scene_repair(&id, request, &review.signature, review.revision)
            .is_err()
    );
}

#[test]
fn split_keys_require_explicit_fresh_review_and_undo_retains_the_original() {
    use crate::capabilities::conformance::assert_inspect_matches;
    use crate::scene_feature::SceneFeatureEdit;
    use serde_json::json;
    let (_dir, mut s, terrain) = terrain_session();
    let db = carto_data::Database::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE survey(code VARCHAR, label VARCHAR, geom GEOMETRY('EPSG:2056'));
      INSERT INTO survey VALUES ('A','Old',ST_Point(2600050,1199950));",
    )
    .unwrap();
    s.data.set(db.try_clone().unwrap());
    s.db = Some(db);
    let layer = Layer::new(
        "Survey",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "survey".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    let key = layer.id.to_string();
    s.project.layers.push(layer);
    let id = s
        .create_terrain_scene(&terrain, "Tetons", None, None, s.revision())
        .unwrap()
        .scene_id;
    s.edit_scene_feature(
        &id,
        SceneFeatureEdit::Add {
            layer_id: key.clone(),
            key_column: "code".into(),
            key: "A".into(),
            height: SceneHeight::Relative { metres: 15. },
        },
        s.revision(),
    )
    .unwrap();
    s.take_change_events();
    let f = s.scene_features(&id).unwrap().features.remove(0);
    let mut request = RepairRequest {
        feature_id: f.id.to_string(),
        replacement: None,
        suppress: false,
    };
    s.db.as_ref()
        .unwrap()
        .execute_batch("UPDATE survey SET label='New';")
        .unwrap();
    let same = s.review_scene_repair(&id, request.clone()).unwrap();
    assert_eq!(same.status, "current");
    assert_inspect_matches(
        &mut s,
        "terrain.scene_feature.get_match",
        json!({"scene_id":id,"request":request}),
        json!(same),
    );
    s.db.as_ref().unwrap().execute_batch("DELETE FROM survey;
      INSERT INTO survey VALUES ('B','Left',ST_Point(2600040,1199950)), ('C','Right',ST_Point(2600060,1199950));").unwrap();
    assert_eq!(
        s.review_scene_repair(&id, request.clone()).unwrap().status,
        "unresolved"
    );
    request.replacement = Some(FeatureAddress {
        layer_id: key,
        key_column: "code".into(),
        key: "B".into(),
    });
    let review = s.review_scene_repair(&id, request.clone()).unwrap();
    assert!(review.can_apply);
    s.db.as_ref()
        .unwrap()
        .execute_batch("UPDATE survey SET geom=ST_Point(2600045,1199950) WHERE code='B';")
        .unwrap();
    assert!(
        s.apply_scene_repair(&id, request.clone(), &review.signature, review.revision)
            .is_err()
    );
    let review = s.review_scene_repair(&id, request.clone()).unwrap();
    s.apply_scene_repair(&id, request, &review.signature, review.revision)
        .unwrap();
    let reopened = carto_core::Project::from_json(&s.project.to_json().unwrap()).unwrap();
    let linked = &target(&reopened, &id).unwrap().features[0];
    assert_eq!(linked.key, "B");
    assert_eq!(
        (linked.id, linked.anchor, linked.height),
        (f.id, f.anchor, f.height)
    );
    s.undo().unwrap();
    assert_eq!(s.scene_features(&id).unwrap().features, [f]);
}
