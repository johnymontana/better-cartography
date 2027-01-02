use super::links::{ChangeSceneLinks, SceneChange};
use super::tests::prepared;
use super::*;
use crate::command::{History, RemoveLayer};
use crate::scene_view::{EditSceneView, ScenePose, SceneViewId, ViewEdit};
use crate::{Layer, scene_mesh::SceneCamera};

mod terrain_frames;

fn setup() -> (Project, SceneId, LayerId, SceneViewId) {
    let (mut p, layer) = prepared();
    let mut h = History::new();
    let scene = Scene::new(&p, layer, "Tetons".into(), None, 50_000.).unwrap();
    let id = scene.id;
    let pose = ScenePose {
        camera: SceneCamera {
            target_e_m: scene.crop.min_x,
            target_n_m: scene.crop.min_y,
            target_h_m: 2600.,
            heading_deg: 90.,
            depression_deg: 25.,
            width_m: 10_000.,
            pivot_m: 0.,
            exaggeration: 1.,
        },
        crop: Some(scene.crop),
        show_colors: false,
    };
    h.execute(&mut p, Box::new(CreateScene::new(scene)))
        .unwrap();
    let cmd = EditSceneView::prepare(
        &p,
        id,
        ViewEdit::Save {
            name: "Valley".into(),
            pose,
        },
    )
    .unwrap()
    .unwrap();
    let view = cmd.view_id();
    h.execute(&mut p, Box::new(cmd)).unwrap();
    (p, id, layer, view)
}

fn commit(p: &mut Project, h: &mut History, id: SceneId, edit: SceneChange) -> Option<SceneId> {
    let cmd = ChangeSceneLinks::prepare(p, id, edit).unwrap();
    let after = cmd.result_id();
    h.execute(p, Box::new(cmd)).unwrap();
    after
}

#[test]
fn independent_scene_copies_keep_live_assets_and_rebind_only_the_selected_scene() {
    let (mut p, id, layer, original_view) = setup();
    let root = p.layers[0].id;
    let other = Layer::new("Other", p.layer(layer).unwrap().kind.clone());
    let replacement = other.id;
    p.layers.push(other);
    let mut h = History::new_at(p.revision);
    let original = p.scenes[0].clone();
    let copy = commit(
        &mut p,
        &mut h,
        id,
        SceneChange::Duplicate {
            name: "East face".into(),
        },
    )
    .unwrap();
    assert_ne!(copy, id);
    assert_eq!(p.layers.len(), 2);
    assert_eq!(original.surface, p.scene(copy).unwrap().surface);
    let cloned = p
        .scene(copy)
        .unwrap()
        .views
        .as_ref()
        .unwrap()
        .default_view_id;
    assert_ne!(cloned, original_view);
    let edit = EditSceneView::prepare(
        &p,
        copy,
        ViewEdit::Rename {
            id: cloned,
            name: "Summit".into(),
        },
    )
    .unwrap()
    .unwrap();
    h.execute(&mut p, Box::new(edit)).unwrap();
    assert_eq!(p.scene(id), Some(&original));
    commit(
        &mut p,
        &mut h,
        copy,
        SceneChange::Rebind { layer: replacement },
    );
    assert_eq!(p.scene(id), Some(&original));
    assert_eq!(p.scene(copy).unwrap().surface.layer, replacement);
    let changed = p.scenes.clone();
    for blocked in [layer, root, replacement] {
        assert!(
            h.execute(&mut p, Box::new(RemoveLayer::new(blocked)))
                .is_err()
        );
        assert_eq!(p.scenes, changed);
    }
    h.undo(&mut p).unwrap();
    assert_eq!(p.scene(copy).unwrap().surface.layer, layer);
    commit(&mut p, &mut h, id, SceneChange::Delete);
    assert!(h.execute(&mut p, Box::new(RemoveLayer::new(root))).is_err());
    assert!(p.scene(copy).unwrap().surface.is_current(&p));
    h.undo(&mut p).unwrap();
    assert_eq!(p.scenes.first(), Some(&original));
}

#[test]
fn deleting_default_requires_an_exact_live_replacement_and_undo_restores_original_pose() {
    let (mut p, id, _, view) = setup();
    let duplicate = EditSceneView::prepare(
        &p,
        id,
        ViewEdit::Duplicate {
            id: view,
            name: "Reverse".into(),
        },
    )
    .unwrap()
    .unwrap();
    let replacement = duplicate.view_id();
    let mut h = History::new_at(p.revision);
    h.execute(&mut p, Box::new(duplicate)).unwrap();
    let mut back = Project::from_json(&p.to_json().unwrap()).unwrap();
    let mut history = History::new_at(back.revision);
    for other in [None, Some(view), Some(SceneViewId(Uuid::new_v4()))] {
        assert!(
            ChangeSceneLinks::prepare(
                &back,
                id,
                SceneChange::RemoveView {
                    id: view,
                    replacement: other
                }
            )
            .is_err()
        );
    }
    assert!(
        ChangeSceneLinks::prepare(
            &back,
            id,
            SceneChange::Duplicate {
                name: "TETONS".into()
            }
        )
        .is_err()
    );
    commit(
        &mut back,
        &mut history,
        id,
        SceneChange::RemoveView {
            id: view,
            replacement: Some(replacement),
        },
    );
    assert_eq!(
        back.scene(id)
            .unwrap()
            .views
            .as_ref()
            .unwrap()
            .default_view_id,
        replacement
    );
    history.undo(&mut back).unwrap();
    assert_eq!(back.scenes, p.scenes);
    history.redo(&mut back).unwrap();
    commit(
        &mut back,
        &mut history,
        id,
        SceneChange::RemoveView {
            id: replacement,
            replacement: None,
        },
    );
    assert_eq!(back.schema_version, 32);
    history.undo(&mut back).unwrap();
    assert_eq!(back.schema_version, 33);
    let lock = EditSceneView::prepare(
        &back,
        id,
        ViewEdit::Lock {
            id: replacement,
            locked: true,
        },
    )
    .unwrap()
    .unwrap();
    history.execute(&mut back, Box::new(lock)).unwrap();
    assert!(ChangeSceneLinks::prepare(&back, id, SceneChange::Delete).is_err());
    assert!(
        ChangeSceneLinks::prepare(
            &back,
            id,
            SceneChange::RemoveView {
                id: replacement,
                replacement: None
            }
        )
        .is_err()
    );
}

#[test]
fn repair_keeps_an_unresolved_legacy_link_recoverable() {
    let (mut p, id, layer, _) = setup();
    let mut terrain = p.detach(layer).unwrap();
    let missing = p.scenes.clone();
    terrain.id = LayerId::new();
    let next = terrain.id;
    p.layers.push(terrain);
    let mut h = History::new_at(p.revision);
    assert!(
        ChangeSceneLinks::prepare(
            &p,
            id,
            SceneChange::Duplicate {
                name: "Broken".into()
            }
        )
        .is_err()
    );
    assert!(ChangeSceneLinks::prepare(&p, id, SceneChange::Rebind { layer }).is_err());
    commit(&mut p, &mut h, id, SceneChange::Rebind { layer: next });
    assert!(p.scene(id).unwrap().surface.is_current(&p));
    h.undo(&mut p).unwrap();
    assert_eq!(p.scenes, missing);
    assert!(Project::from_json(&p.to_json().unwrap()).is_ok());
}

#[test]
fn hidden_water_stays_linked_until_the_last_scene_releases_it() {
    use crate::scene_appearance::{SceneAppearance, ScenePalette, SetSceneAppearance};
    let (mut p, id, _, _) = setup();
    let lake = Layer::vector(
        "Jenny Lake",
        crate::VectorSource::Table {
            table: "water".into(),
            geometry_column: "geom".into(),
            crs: crate::Crs::WGS84,
            derived: None,
        },
        crate::VectorStyle::default_polygon(),
    );
    let water = lake.id;
    let group = Layer::group("Lakes", vec![lake]);
    let root = group.id;
    p.layers.push(group);
    let mut h = History::new_at(p.revision);
    let style = SceneAppearance {
        palette: ScenePalette::Alpine,
        shaded: false,
        water_layer: Some(water),
        water_visible: false,
    };
    let change = SetSceneAppearance::new(p.scene(id).unwrap(), Some(style));
    h.execute(&mut p, Box::new(change)).unwrap();
    let copy = commit(
        &mut p,
        &mut h,
        id,
        SceneChange::Duplicate {
            name: "Guide".into(),
        },
    )
    .unwrap();
    assert_eq!(p.scene(copy).unwrap().appearance, Some(style));
    commit(&mut p, &mut h, id, SceneChange::Delete);
    for layer in [root, water] {
        assert!(
            h.execute(&mut p, Box::new(RemoveLayer::new(layer)))
                .is_err()
        );
    }
    commit(&mut p, &mut h, copy, SceneChange::Delete);
    h.execute(&mut p, Box::new(RemoveLayer::new(root))).unwrap();
    h.undo(&mut p).unwrap();
    h.undo(&mut p).unwrap();
    assert_eq!(p.scene(copy).unwrap().appearance, Some(style));
    assert!(p.layer(water).is_some());
}
