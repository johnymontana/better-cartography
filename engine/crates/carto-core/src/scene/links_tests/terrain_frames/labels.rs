use super::*;
use crate::{
    Crs, VectorSource, VectorStyle,
    art::{
        IDENTITY, TextAlign, TextFrame,
        terrain_frame::{LABEL_INK, LABEL_SIZE_PT, LABEL_WEIGHT, TerrainLabel},
    },
    command::SetTerrainLabel,
    scene_feature::{SceneFeature, SceneHeight, SceneRole, SetSceneFeatures},
};

fn lettering() -> (Project, History, ArtId, ArtId, TerrainLabel) {
    let (mut p, scene_id, _, view) = setup();
    let mut h = History::new_at(p.revision);
    let layer = Layer::new(
        "Lakes",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "lakes".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    let scene = p.scene(scene_id).unwrap().clone();
    let feature = SceneFeature {
        id: Uuid::new_v4(),
        layer: layer.id,
        key_column: "lake_id".into(),
        key: "12".into(),
        geometry_hash: "a".repeat(64),
        source_version: "b".repeat(64),
        role: SceneRole::Area,
        height: SceneHeight::Ground,
        style_scale_denominator: 50_000.,
        visible: true,
        suppressed: false,
        anchor: scene.crop.center(),
    };
    p.layers.push(layer);
    h.execute(
        &mut p,
        Box::new(SetSceneFeatures::new(&scene, vec![feature.clone()])),
    )
    .unwrap();
    p.pages.push(Page::new("Guide", [600., 800.]));
    let mut f = frame(scene_id, view);
    f.transform = [1., 0., 0., 1., 30., 10.];
    let id = f.id;
    let mut parent = group(f);
    parent.transform = [0., 1., -1., 0., 320., 20.];
    insert(&mut p, &mut h, parent);
    let another = frame(scene_id, view);
    let other = another.id;
    insert(&mut p, &mut h, another);
    let label = TerrainLabel {
        id: Uuid::new_v4(),
        scene_id,
        feature_id: feature.id,
        layer_id: feature.layer,
        key_column: feature.key_column,
        key: feature.key,
        geometry_hash: feature.geometry_hash,
        source_version: feature.source_version,
        anchor_m: feature.anchor,
        text: "  Lac d’A\u{302}me  ".into(),
        priority: 30,
        baseline_pt: Some([31., 18.25]),
        pinned: true,
        suppressed: false,
        leader: true,
        bend_pt: Some([57.5, 39.]),
        approved_anchor_pt: Some([90., 50.]),
        reviewed_pose: Some(pose(&p, id)),
        reviewed_size_pt: [121.5, 63.25],
        reviewed_generation: scene.surface.generation,
    };
    (p, h, id, other, label)
}

fn labels(p: &Project, id: ArtId) -> &[TerrainLabel] {
    let ArtKind::TerrainFrame { labels, .. } = &p.art(id).unwrap().kind else {
        panic!()
    };
    labels
}

#[test]
fn required_landmarks_use_a_conditional_reader_floor_and_follow_only_their_frame() {
    let (mut p, mut h, id, other, label) = lettering();
    set(&mut p, &mut h, other, &label);
    assert_eq!(p.schema_version, 38);
    let feature = label.feature_id;
    assert!(SetTerrainFrame::require(&p, id, &[feature, feature]).is_err());
    assert!(SetTerrainFrame::require(&p, id, &[Uuid::new_v4()]).is_err());
    let cmd = SetTerrainFrame::require(&p, id, &[feature])
        .unwrap()
        .unwrap();
    let before = p.pages.clone();
    h.execute(&mut p, Box::new(cmd)).unwrap();
    assert_eq!(p.schema_version, 39);
    assert_eq!(p.art(other), before[0].art(other));
    let value = serde_json::to_value(&p).unwrap();
    let schema = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    assert!(schema.is_valid(&value));
    assert_eq!(
        Project::from_json(&value.to_string()).unwrap().pages,
        p.pages
    );
    let mut older = value.clone();
    older["schema_version"] = json!(38);
    assert!(!schema.is_valid(&older));
    assert!(Project::from_json(&older.to_string()).is_err());
    let path = "/pages/0/items/0/kind/children/0/kind/required_features";
    let mut bad = value.clone();
    let item = &value.pointer(path).unwrap()[0];
    assert_eq!(item["feature_id"], json!(feature));
    *bad.pointer_mut(path).unwrap() = json!([item, item]);
    assert!(Project::from_json(&bad.to_string()).is_err());
    for (key, invalid) in [
        ("scene_id", json!(Uuid::nil())),
        ("geometry_hash", json!("")),
        ("extra", json!(true)),
    ] {
        let mut bad = value.clone();
        bad.pointer_mut(path).unwrap()[0][key] = invalid;
        assert!(Project::from_json(&bad.to_string()).is_err(), "{key}");
    }
    assert!(
        SetTerrainFrame::require(&p, id, &[feature])
            .unwrap()
            .is_none()
    );
    h.undo(&mut p).unwrap();
    assert_eq!(p.schema_version, 38);
    assert_eq!(p.pages, before);
    h.redo(&mut p).unwrap();
    assert_eq!(p.schema_version, 39);
}

fn set(p: &mut Project, h: &mut History, id: ArtId, label: &TerrainLabel) {
    let cmd = SetTerrainLabel::prepare(p, id, label.clone())
        .unwrap()
        .unwrap();
    h.execute(p, Box::new(cmd)).unwrap();
}

#[test]
fn nested_label_floor_is_conditional_and_storage_refuses_invalid_state() {
    let (mut p, mut h, id, other, label) = lettering();
    let legacy = p.to_json().unwrap();
    assert_eq!(p.schema_version, 37);
    assert_eq!(
        Project::from_json(&legacy).unwrap().to_json().unwrap(),
        legacy
    );
    set(&mut p, &mut h, id, &label);
    assert!(labels(&p, other).is_empty());
    assert_eq!(p.schema_version, 38);
    let value = serde_json::to_value(&p).unwrap();
    let validator = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    assert!(validator.is_valid(&value));
    let mut downgraded = value.clone();
    downgraded["schema_version"] = json!(37);
    assert!(!validator.is_valid(&downgraded));
    assert!(Project::from_json(&downgraded.to_string()).is_err());
    let field = "/pages/0/items/0/kind/children/0/kind/labels/0";
    for (key, bad) in [
        ("id", json!(Uuid::nil())),
        ("text", json!("\n")),
        ("text", json!("x".repeat(257))),
        ("geometry_hash", json!("a")),
        ("priority", json!(1001)),
        ("approved_anchor_pt", json!(null)),
        ("baseline_pt", json!(null)),
        ("reviewed_size_pt", json!([0, 10])),
        ("reviewed_pose", json!(null)),
        ("unrecognized", json!(true)),
    ] {
        let mut invalid = value.clone();
        invalid.pointer_mut(field).unwrap()[key] = bad;
        assert!(Project::from_json(&invalid.to_string()).is_err(), "{key}");
    }
    let mut duplicate = label.clone();
    duplicate.id = Uuid::new_v4();
    assert!(SetTerrainLabel::prepare(&p, id, duplicate).is_err());
    assert!(
        SetTerrainLabel::prepare(&p, id, label.clone())
            .unwrap()
            .is_none()
    );
    h.undo(&mut p).unwrap();
    assert_eq!(p.schema_version, 37);
    assert!(labels(&p, id).is_empty());
    h.redo(&mut p).unwrap();
    assert_eq!(labels(&p, id), std::slice::from_ref(&label));
}

#[test]
fn pinned_baseline_survives_camera_resize_and_stale_approval_without_retargeting() {
    let (mut p, mut h, id, other, mut label) = lettering();
    let scene = label.scene_id;
    let view = p
        .scene(scene)
        .unwrap()
        .views
        .as_ref()
        .unwrap()
        .default_view_id;
    let generation = label.reviewed_generation.clone();
    set(&mut p, &mut h, id, &label);
    let stored = p.pages.clone();
    let mut stale = label.clone();
    stale.text = "Reworded".into();
    let mut pending = SetTerrainLabel::prepare(&p, id, stale).unwrap().unwrap();
    let original = pose(&p, id);
    let camera = original.camera.navigate(0., 0., 30., 0., 1.).unwrap();
    let edit = SetTerrainFrame::prepare(&p, id, scene, view, Some(camera))
        .unwrap()
        .unwrap();
    h.execute(&mut p, Box::new(edit)).unwrap();
    assert!(pending.apply(&mut p).is_err());
    assert_eq!(pose(&p, other), original);
    assert!(labels(&p, other).is_empty());
    assert_eq!(labels(&p, id), std::slice::from_ref(&label));
    assert!(!label.approved(scene, pose(&p, id), label.reviewed_size_pt, &generation));
    assert!(!label.approved(scene, original, [100., 90.], &generation));
    assert!(!label.approved(scene, original, label.reviewed_size_pt, "new generation"));
    label.reviewed_pose = Some(pose(&p, id));
    label.approved_anchor_pt = Some([77., 42.]);
    set(&mut p, &mut h, id, &label);
    assert!(label.approved(scene, pose(&p, id), label.reviewed_size_pt, &generation));
    h.undo(&mut p).unwrap();
    h.undo(&mut p).unwrap();
    assert_eq!(p.pages, stored);
    let resize = SetArt::new(
        id,
        ArtPatch {
            size_pt: Some([100., 90.]),
            ..Default::default()
        },
    );
    h.execute(&mut p, Box::new(resize)).unwrap();
    assert_eq!(labels(&p, id)[0].baseline_pt, label.baseline_pt);
    assert!(!labels(&p, id)[0].approved(scene, original, [100., 90.], &generation));
    h.undo(&mut p).unwrap();
    assert_eq!(p.pages, stored);
    let mut reset = labels(&p, id)[0].clone();
    reset.pinned = false;
    reset.baseline_pt = None;
    reset.bend_pt = None;
    set(&mut p, &mut h, id, &reset);
    h.undo(&mut p).unwrap();
    assert_eq!(p.pages, stored);
}

#[test]
fn relinking_the_frame_preserves_the_old_label_until_explicit_repair() {
    let (mut p, mut h, id, _, label) = lettering();
    set(&mut p, &mut h, id, &label);
    let original = p.pages.clone();
    let second = commit(
        &mut p,
        &mut h,
        label.scene_id,
        SceneChange::Duplicate {
            name: "Other".into(),
        },
    )
    .unwrap();
    let view = p
        .scene(second)
        .unwrap()
        .views
        .as_ref()
        .unwrap()
        .default_view_id;
    let relink = SetTerrainFrame::prepare(&p, id, second, view, None)
        .unwrap()
        .unwrap();
    h.execute(&mut p, Box::new(relink)).unwrap();
    assert_eq!(labels(&p, id), std::slice::from_ref(&label));
    assert!(!label.approved(
        second,
        pose(&p, id),
        label.reviewed_size_pt,
        &label.reviewed_generation
    ));
    let mut back = Project::from_json(&p.to_json().unwrap()).unwrap();
    let mut held = label.clone();
    held.suppressed = true;
    let mut suppress = SetTerrainLabel::prepare(&back, id, held).unwrap().unwrap();
    suppress.apply(&mut back).unwrap();
    assert!(labels(&back, id)[0].suppressed);
    suppress.revert(&mut back).unwrap();
    assert_eq!(p.pages, back.pages);
    h.undo(&mut p).unwrap();
    assert_eq!(p.pages, original);
}

#[test]
fn replacement_needs_explicit_relink_and_new_approval_but_preserves_wording() {
    let (mut p, mut h, id, _, label) = lettering();
    set(&mut p, &mut h, id, &label);
    let scene = p.scene(label.scene_id).unwrap();
    let mut replacement = scene.features[0].clone();
    assert!(label.matches_feature(&replacement));
    replacement.geometry_hash = "d".repeat(64);
    assert!(!label.matches_feature(&replacement));
    replacement.id = Uuid::new_v4();
    let command = SetSceneFeatures::new(scene, vec![replacement.clone()]);
    h.execute(&mut p, Box::new(command)).unwrap();
    let mut back = Project::from_json(&p.to_json().unwrap()).unwrap();
    assert_eq!(labels(&back, id), std::slice::from_ref(&label));
    let mut history = History::new_at(back.revision);
    let mut stale = label.clone();
    stale.suppressed = true;
    set(&mut back, &mut history, id, &stale);
    history.undo(&mut back).unwrap();
    let mut link = label.clone();
    link.geometry_hash = replacement.geometry_hash;
    link.feature_id = replacement.id;
    assert!(SetTerrainLabel::prepare(&back, id, link.clone()).is_err());
    link.reviewed_pose = None;
    link.approved_anchor_pt = None;
    set(&mut back, &mut history, id, &link);
    assert_eq!(labels(&back, id)[0].id, label.id);
    assert_eq!(labels(&back, id)[0].baseline_pt, label.baseline_pt);
    assert_eq!(labels(&back, id)[0].text, label.text);
    history.undo(&mut back).unwrap();
    assert_eq!(back.pages, p.pages);
}

#[test]
fn detach_is_one_reversible_edit_at_the_composed_upright_baseline() {
    let (mut p, mut h, id, _, label) = lettering();
    set(&mut p, &mut h, id, &label);
    let original = p.pages.clone();
    let mut cmd = SetTerrainLabel::detach(&p, id, label.id, [0., 0.]).unwrap();
    let detached = cmd.detached_id().unwrap();
    p.pages[0].items[0].locked = true;
    assert!(cmd.apply(&mut p).is_err());
    assert!(p.art(detached).is_none());
    p.pages[0].items[0].locked = false;
    h.execute(&mut p, Box::new(cmd)).unwrap();
    assert!(labels(&p, id).is_empty());
    assert_eq!(p.schema_version, 37);
    let node = p.art(detached).unwrap();
    assert_eq!(node.transform, IDENTITY);
    assert_eq!(node.appearance.fill_paint().unwrap().color(), LABEL_INK);
    let ArtKind::Text {
        anchor,
        content,
        font,
        align,
        frame,
        ..
    } = &node.kind
    else {
        panic!()
    };
    assert_eq!(*anchor, [291.75, 81.]);
    assert_eq!(content, &label.text);
    assert_eq!(font.weight, LABEL_WEIGHT);
    assert_eq!(font.size_pt, LABEL_SIZE_PT);
    assert_eq!(*align, TextAlign::Left);
    assert_eq!(*frame, TextFrame::Point);
    h.undo(&mut p).unwrap();
    assert_eq!(p.pages, original);
    assert_eq!(p.schema_version, 38);
    h.redo(&mut p).unwrap();
    assert!(p.art(detached).is_some());
}
