use super::*;
use crate::art::{
    ArtId, ArtKind, ArtNode, Page, clipboard::ArtworkClipboard, hit, mask, terrain_frame::resolve,
};
use crate::command::{
    AddArt, ArtPatch, PasteArtwork, RemoveArt, SetArt, SetTerrainFrame, TransferDefinitions,
};
use serde_json::json;

mod labels;

fn frame(scene_id: SceneId, view_id: SceneViewId) -> ArtNode {
    ArtNode::new(
        "Valley",
        ArtKind::TerrainFrame {
            w: 121.5,
            h: 63.25,
            scene_id,
            view_id,
            camera_override: None,
            labels: Vec::new(),
            required_features: Vec::new(),
        },
    )
}

fn group(node: ArtNode) -> ArtNode {
    ArtNode::new(
        "Group",
        ArtKind::Group {
            children: vec![node],
            clip: None,
            mask: None,
        },
    )
}

fn insert(p: &mut Project, h: &mut History, node: ArtNode) {
    let command = AddArt {
        page: p.pages[0].id,
        node,
        index: None,
    };
    h.execute(p, Box::new(command)).unwrap();
}

fn pose(p: &Project, id: ArtId) -> ScenePose {
    resolve(p, &p.art(id).unwrap().kind).unwrap()
}

#[test]
fn local_camera_follows_shared_crop_reset_and_history_after_reopen() {
    let (mut p, scene, _, view) = setup();
    let mut h = History::new_at(p.revision);
    p.pages.push(Page::new("Guide", [600., 800.]));
    let (a, b) = (frame(scene, view), frame(scene, view));
    let (id, other) = (a.id, b.id);
    insert(&mut p, &mut h, a);
    insert(&mut p, &mut h, b);
    let original = pose(&p, id);
    let local = original.camera.navigate(0., 0., 35., 10., 1.25).unwrap();
    let fork = SetTerrainFrame::prepare(&p, id, scene, view, Some(local))
        .unwrap()
        .unwrap();
    let before = p.revision;
    h.execute(&mut p, Box::new(fork)).unwrap();
    assert_eq!(p.revision, before + 1);
    assert_eq!(pose(&p, other), original);
    assert_eq!(pose(&p, id).camera, local);
    assert!(
        SetTerrainFrame::prepare(&p, id, scene, view, Some(local))
            .unwrap()
            .is_none()
    );
    let mut shared = original;
    shared.camera.heading_deg = 240.;
    shared.crop = None;
    shared.show_colors = true;
    let update = EditSceneView::prepare(
        &p,
        scene,
        ViewEdit::Update {
            id: view,
            pose: shared,
        },
    )
    .unwrap()
    .unwrap();
    h.execute(&mut p, Box::new(update)).unwrap();
    assert_eq!(pose(&p, other), shared);
    assert_eq!(
        pose(&p, id),
        ScenePose {
            camera: local,
            ..shared
        }
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Page.bcarto");
    crate::package::save(&p, &path).unwrap();
    let mut back = crate::package::load(&path).unwrap();
    assert_eq!(back, p);
    let mut history = History::new_at(back.revision);
    let reset = SetTerrainFrame::prepare(&back, id, scene, view, None)
        .unwrap()
        .unwrap();
    history.execute(&mut back, Box::new(reset)).unwrap();
    assert_eq!(pose(&back, id), shared);
    assert_eq!(back.scenes, p.scenes);
    history.undo(&mut back).unwrap();
    assert_eq!(back.pages, p.pages);
    history.redo(&mut back).unwrap();
    assert_eq!(pose(&back, id), pose(&back, other));
}

#[test]
fn reader_floor_tracks_nested_placement_and_rejects_unknown_or_downgraded_frame() {
    let (mut p, scene, _, view) = setup();
    p.pages.push(Page::new("Page", [300., 300.]));
    let legacy = p.to_json().unwrap();
    assert_eq!(
        Project::from_json(&legacy).unwrap().to_json().unwrap(),
        legacy
    );
    let mut h = History::new_at(p.revision);
    let mut f = frame(scene, view);
    let id = f.id;
    f.transform = [0., 1., -1., 0., 100., 25.];
    assert_eq!(hit::hit_node(&f, [75., 50.], 0.), Some(hit::HitPart::Fill));
    assert_eq!(hit::hit_node(&f, [120., 50.], 0.), None);
    assert!(!mask::can_mask(&f));
    assert!(mask::clip_outline(&f).is_none());
    let mut outer = group(f);
    let group_id = outer.id;
    assert!(!mask::can_mask(&outer));
    outer.transform[0] = 2.;
    assert!(outer.validate().is_err());
    outer.transform[0] = 1.;
    insert(&mut p, &mut h, outer);
    assert_eq!(p.schema_version, 37);
    let doc = serde_json::to_value(&p).unwrap();
    let validator = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    assert!(validator.is_valid(&doc));
    let nested = "/pages/0/items/0/kind/children/0/kind";
    let kind = doc.pointer(nested).unwrap();
    assert_eq!(kind["type"], "terrain_frame");
    assert!(kind.get("camera_override").is_none());
    let mut older = doc.clone();
    older["schema_version"] = json!(36);
    assert!(!validator.is_valid(&older));
    assert!(Project::from_json(&older.to_string()).is_err());
    let mut unknown = doc;
    unknown.pointer_mut(nested).unwrap()["future"] = json!(true);
    assert!(!validator.is_valid(&unknown));
    assert!(Project::from_json(&unknown.to_string()).is_err());
    h.undo(&mut p).unwrap();
    assert_eq!(p.schema_version, 33);
    h.redo(&mut p).unwrap();
    let camera = pose(&p, id).camera;
    let resize = SetArt::new(
        id,
        ArtPatch {
            size_pt: Some([235.5, 126.]),
            ..Default::default()
        },
    );
    h.execute(&mut p, Box::new(resize)).unwrap();
    assert_eq!(p.art(id).unwrap().local_bounds(), [0., 0., 235.5, 126.]);
    assert_eq!(pose(&p, id).camera, camera);
    for patch in [
        ArtPatch {
            center: Some([1., 2.]),
            ..Default::default()
        },
        ArtPatch {
            transform: Some([-1., 0., 0., 1., 0., 0.]),
            ..Default::default()
        },
        ArtPatch {
            size_pt: Some([0., 150.]),
            ..Default::default()
        },
    ] {
        assert!(h.execute(&mut p, Box::new(SetArt::new(id, patch))).is_err());
    }
    h.execute(&mut p, Box::new(RemoveArt::new(group_id)))
        .unwrap();
    assert_eq!(p.schema_version, 33);
    h.undo(&mut p).unwrap();
    assert_eq!(p.schema_version, 37);
}

#[test]
fn stale_locked_or_unresolved_links_fail_atomically_and_can_be_repaired() {
    let (mut p, scene, _, view) = setup();
    p.pages.push(Page::new("Guide", [400., 400.]));
    let page = p.pages[0].id;
    let mut h = History::new_at(p.revision);
    let f = frame(scene, view);
    let id = f.id;
    let mut outer = group(f);
    outer.visible = false;
    let parent = outer.id;
    let delete = SceneChange::Delete;
    let remove = SceneChange::RemoveView {
        id: view,
        replacement: None,
    };
    let mut before_delete = ChangeSceneLinks::prepare(&p, scene, delete.clone()).unwrap();
    let mut before_remove = ChangeSceneLinks::prepare(&p, scene, remove.clone()).unwrap();
    insert(&mut p, &mut h, outer);
    let camera = pose(&p, id).camera;
    let edit = SetTerrainFrame::prepare(&p, id, scene, view, Some(camera))
        .unwrap()
        .unwrap();
    h.execute(&mut p, Box::new(edit)).unwrap();
    let snapshot = p.clone();
    for action in [delete, remove] {
        let refusal = ChangeSceneLinks::prepare(&p, scene, action).unwrap_err();
        assert!(refusal.contains("Guide") && refusal.contains("Valley"));
    }
    assert!(before_delete.apply(&mut p).is_err());
    assert!(before_remove.apply(&mut p).is_err());
    assert_eq!(p, snapshot);
    p.art_mut(parent).unwrap().locked = true;
    assert!(SetTerrainFrame::prepare(&p, id, scene, view, None).is_err());
    p.art_mut(parent).unwrap().locked = false;
    let mut queued = SetTerrainFrame::prepare(&p, id, scene, view, None)
        .unwrap()
        .unwrap();
    let lock = EditSceneView::prepare(
        &p,
        scene,
        ViewEdit::Lock {
            id: view,
            locked: true,
        },
    )
    .unwrap()
    .unwrap();
    h.execute(&mut p, Box::new(lock)).unwrap();
    assert!(queued.apply(&mut p).is_err());
    assert!(SetTerrainFrame::prepare(&p, id, scene, view, None).is_err());
    assert!(
        AddArt {
            page,
            node: frame(scene, view),
            index: None
        }
        .apply(&mut p)
        .is_err()
    );
    assert_eq!(pose(&p, id).camera, camera);
    h.undo(&mut p).unwrap();

    // An unlocked view can also change during a gesture. A delayed reset
    // must never silently accept an inherited camera the user hasn't seen.
    let mut changed = pose(&p, id);
    changed.camera.heading_deg = 215.;
    let update = EditSceneView::prepare(
        &p,
        scene,
        ViewEdit::Update {
            id: view,
            pose: changed,
        },
    )
    .unwrap()
    .unwrap();
    h.execute(&mut p, Box::new(update)).unwrap();
    assert!(queued.apply(&mut p).is_err());
    assert_eq!(pose(&p, id).camera, camera);
    h.undo(&mut p).unwrap();

    let missing = SceneViewId(Uuid::new_v4());
    p.art_mut(id).unwrap().kind = frame(scene, missing).kind;
    let mut back = Project::from_json(&p.to_json().unwrap()).unwrap();
    assert!(resolve(&back, &back.art(id).unwrap().kind).is_err());
    assert!(SetTerrainFrame::prepare(&back, id, SceneId::new(), view, None).is_err());
    let mut repair = SetTerrainFrame::prepare(&back, id, scene, view, None)
        .unwrap()
        .unwrap();
    repair.apply(&mut back).unwrap();
    assert_eq!(pose(&back, id).camera, camera);
    repair.revert(&mut back).unwrap();
    assert_eq!(back, p);
    let mut transfer =
        ArtworkClipboard::capture(&p, &p.pages[0], &[parent], "source".into()).unwrap();
    assert!(
        TransferDefinitions::prepare(&Project::new("Other"), &mut transfer, &Default::default())
            .is_err()
    );
    let mut paste = PasteArtwork::prepare(&p.pages[0], vec![frame(scene, missing)], true).unwrap();
    assert!(paste.apply(&mut p).is_err());
    assert_eq!(p, back);
}
