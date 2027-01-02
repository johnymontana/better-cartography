use super::tests::prepared;
use super::*;
use crate::command::History;
use crate::scene_mesh::SceneCamera;
use crate::scene_view::*;
use serde_json::json;

fn pose(scene: &Scene, heading: f64) -> ScenePose {
    let b = scene.crop;
    ScenePose {
        camera: SceneCamera {
            target_e_m: (b.min_x + b.max_x) * 0.5,
            target_n_m: (b.min_y + b.max_y) * 0.5,
            target_h_m: 2134.,
            heading_deg: heading,
            depression_deg: 25.,
            width_m: 75_000.,
            pivot_m: 1250.,
            exaggeration: 1.5,
        },
        crop: Some(Bbox::new(
            (b.min_x + b.max_x) * 0.5,
            b.min_y,
            b.max_x,
            b.max_y,
        )),
        show_colors: false,
    }
}

fn sample() -> (Project, Scene) {
    let (mut p, layer) = prepared();
    let scene = Scene::new(&p, layer, "Guide".into(), None, 25_000.).unwrap();
    CreateScene::new(scene.clone()).apply(&mut p).unwrap();
    (p, scene)
}

fn change(p: &mut Project, history: &mut History, id: SceneId, edit: ViewEdit) -> SceneViewId {
    let cmd = EditSceneView::prepare(p, id, edit).unwrap().unwrap();
    let view = cmd.view_id();
    history.execute(p, Box::new(cmd)).unwrap();
    view
}

#[test]
fn two_views_survive_an_offline_reopen_with_independent_camera_crop_reset_and_history() {
    let (mut p, scene) = sample();
    let id = scene.id;
    let mut history = History::new();
    let valley = pose(&scene, 270.);
    let mut summit = pose(&scene, 90.);
    summit.show_colors = true;
    summit.crop = None;
    let first = change(
        &mut p,
        &mut history,
        id,
        ViewEdit::Save {
            name: "Valley".into(),
            pose: valley,
        },
    );
    assert_eq!(p.schema_version, 33);
    history.undo(&mut p).unwrap();
    assert_eq!(p.schema_version, 32);
    assert_eq!(p.scene(id), Some(&scene));
    history.redo(&mut p).unwrap();
    let other = change(
        &mut p,
        &mut history,
        id,
        ViewEdit::Duplicate {
            id: first,
            name: "Summit".into(),
        },
    );
    assert_ne!(first, other);
    change(
        &mut p,
        &mut history,
        id,
        ViewEdit::Update {
            id: other,
            pose: summit,
        },
    );
    change(
        &mut p,
        &mut history,
        id,
        ViewEdit::MakeDefault { id: other },
    );
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("Guide.bcarto");
    crate::package::save(&p, &path).unwrap();
    let mut back = crate::package::load(&path).unwrap();
    assert_eq!(p, back);
    assert!(back.pages.is_empty());
    let views = back.scene(id).unwrap().views.as_ref().unwrap();
    assert_eq!(views.default_view_id, other);
    assert_eq!(views.get(first).unwrap().pose, valley);
    assert_eq!(views.get(other).unwrap().pose, summit);
    let mut after = History::new_at(back.revision);
    change(&mut back, &mut after, id, ViewEdit::Reset { id: other });
    assert_eq!(
        back.scene(id)
            .unwrap()
            .views
            .as_ref()
            .unwrap()
            .get(other)
            .unwrap()
            .pose,
        valley
    );
    after.undo(&mut back).unwrap();
    assert_eq!(back.scenes, p.scenes);
    assert_eq!(back.layers, p.layers);
    history.undo(&mut p).unwrap();
    assert_eq!(
        p.scene(id).unwrap().views.as_ref().unwrap().default_view_id,
        first
    );
    history.undo(&mut p).unwrap();
    let views = p.scene(id).unwrap().views.as_ref().unwrap();
    assert_eq!(views.get(other).unwrap().revision, 1);
    assert_eq!(views.get(first).unwrap().revision, 1);
}

#[test]
fn view_identity_locks_stale_revisions_and_incompatible_files_are_checked_before_mutation() {
    let (mut p, scene) = sample();
    let id = scene.id;
    let mut h = History::new();
    let valley = pose(&scene, 270.);
    let view = change(
        &mut p,
        &mut h,
        id,
        ViewEdit::Save {
            name: "Valley".into(),
            pose: valley,
        },
    );
    let mut stale = EditSceneView::prepare(
        &p,
        id,
        ViewEdit::Rename {
            id: view,
            name: "Lake".into(),
        },
    )
    .unwrap()
    .unwrap();
    let mut invalid = valley;
    invalid.camera.target_e_m = f64::NAN;
    let mut outside = valley;
    outside.crop.as_mut().unwrap().max_y += 1.;
    for bad in [invalid, outside] {
        assert!(
            EditSceneView::prepare(
                &p,
                id,
                ViewEdit::Update {
                    id: view,
                    pose: bad
                }
            )
            .is_err()
        );
    }
    change(
        &mut p,
        &mut h,
        id,
        ViewEdit::Lock {
            id: view,
            locked: true,
        },
    );
    let before = p.clone();
    assert!(stale.apply(&mut p).is_err());
    for edit in [
        ViewEdit::Rename {
            id: view,
            name: "Edited".into(),
        },
        ViewEdit::Reset { id: view },
        ViewEdit::Update {
            id: view,
            pose: pose(&scene, 5.),
        },
        ViewEdit::Duplicate {
            id: view,
            name: "VALLEY".into(),
        },
        ViewEdit::MakeDefault {
            id: SceneViewId(Uuid::new_v4()),
        },
    ] {
        assert!(EditSceneView::prepare(&p, id, edit).is_err());
    }
    assert_eq!(before, p);
    let validator = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    let value = serde_json::to_value(&p).unwrap();
    assert!(validator.is_valid(&value));
    for (path, bad) in [
        ("/schema_version", json!(32)),
        ("/scenes/0/views", json!(null)),
        ("/scenes/0/views/entries", json!([])),
        (
            "/scenes/0/views/entries/0/pose/camera/heading_deg",
            json!(360.),
        ),
        (
            "/scenes/0/views/entries/0/original_pose/camera/width_m",
            json!(0.),
        ),
    ] {
        let mut invalid = value.clone();
        *invalid.pointer_mut(path).unwrap() = bad;
        assert!(!validator.is_valid(&invalid), "{path}");
        assert!(Project::from_json(&invalid.to_string()).is_err());
    }
    let mut broken = value.clone();
    broken["scenes"][0]["views"]["default_view_id"] = json!(Uuid::new_v4());
    assert!(Project::from_json(&broken.to_string()).is_err());
    let mut duplicate = value;
    let mut copy = duplicate["scenes"][0].clone();
    copy["id"] = json!(SceneId::new());
    duplicate["scenes"].as_array_mut().unwrap().push(copy);
    assert!(Project::from_json(&duplicate.to_string()).is_err());
}

#[test]
fn appearance_and_views_require_the_right_reader_through_undo_and_reopen() {
    use crate::scene_appearance::{SceneAppearance, ScenePalette, SetSceneAppearance};

    let (mut p, scene) = sample();
    let mut history = History::new();
    change(
        &mut p,
        &mut history,
        scene.id,
        ViewEdit::Save {
            name: "Valley".into(),
            pose: pose(&scene, 270.),
        },
    );
    let with_view = p.clone();
    let style = SceneAppearance {
        palette: ScenePalette::Alpine,
        shaded: false,
        water_layer: None,
        water_visible: false,
    };
    let edit = SetSceneAppearance::new(p.scene(scene.id).unwrap(), Some(style));
    history.execute(&mut p, Box::new(edit)).unwrap();
    assert_eq!(p.schema_version, 34);
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
    let schema = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    let value = serde_json::to_value(&p).unwrap();
    assert!(schema.is_valid(&value));
    for (pointer, bad) in [
        ("/schema_version", json!(33)),
        ("/scenes/0/appearance", json!(null)),
        ("/scenes/0/appearance/palette", json!("unsupported")),
    ] {
        let mut invalid = value.clone();
        *invalid.pointer_mut(pointer).unwrap() = bad;
        assert!(!schema.is_valid(&invalid), "{pointer}");
        assert!(
            Project::from_json(&invalid.to_string()).is_err(),
            "{pointer}"
        );
    }
    history.undo(&mut p).unwrap();
    assert_eq!(p.scenes, with_view.scenes);
    assert_eq!(p.schema_version, 33);
    history.redo(&mut p).unwrap();
    assert_eq!(p.schema_version, 34);
    assert_eq!(serde_json::to_value(&p.scenes).unwrap(), value["scenes"]);

    let (mut fresh, layer) = prepared();
    let mut injected = Scene::new(&fresh, layer, "Injected".into(), None, 25_000.).unwrap();
    injected.appearance = Some(style);
    assert!(CreateScene::new(injected).apply(&mut fresh).is_err());
    assert!(fresh.scenes.is_empty());
}

#[test]
fn profile_reader_guard_view_ownership_and_copy_survive_reopen_and_history() {
    use crate::scene::links::{ChangeSceneLinks, SceneChange};
    use crate::scene_profile::*;
    let (mut p, scene) = sample();
    let mut history = History::new();
    let id = change(
        &mut p,
        &mut history,
        scene.id,
        ViewEdit::Save {
            name: "Guide".into(),
            pose: pose(&scene, 270.),
        },
    );
    let profile = PublishProfile {
        id: Uuid::new_v4(),
        name: "Guidebook".into(),
        revision: 1,
        fingerprint: "a".repeat(64),
        settings: ProfileSettings {
            version: 1,
            target: PublishTarget::Page,
            units: PublishUnits::Inches,
            size: Some(PublishSize {
                width: 12.,
                height: 8.,
                ppi: Some(300),
            }),
            view_id: Some(id),
            clip: scene.crop,
            height_factor: 2.,
            pivot_m: 2000.,
            quality: PublishQuality::Final,
            byte_limit: 100_000_000,
            triangle_limit: 1_000_000,
            layers: vec![TransferRule {
                layer_id: scene.surface.layer,
                required: true,
                mode: TransferMode::Bake,
            }],
        },
    };
    let edit = ChangeSceneProfiles::new(p.scene(scene.id).unwrap(), vec![profile.clone()]);
    history.execute(&mut p, Box::new(edit)).unwrap();
    assert_eq!(p.schema_version, 36);
    let saved = p.to_json().unwrap();
    let validator = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    assert!(validator.is_valid(&serde_json::to_value(&p).unwrap()));
    let reopened = Project::from_json(&saved).unwrap();
    assert_eq!(reopened, p);
    for (pointer, bad) in [
        ("/schema_version", json!(34)),
        ("/scenes/0/profiles", json!([])),
        ("/scenes/0/profiles/0/settings/version", json!(2)),
        ("/scenes/0/profiles/0/settings/triangle_limit", json!(0)),
    ] {
        let mut invalid = serde_json::to_value(&p).unwrap();
        *invalid.pointer_mut(pointer).unwrap() = bad;
        assert!(!validator.is_valid(&invalid), "{pointer}");
        assert!(
            Project::from_json(&invalid.to_string()).is_err(),
            "{pointer}"
        );
    }
    assert!(
        ChangeSceneLinks::prepare(
            &p,
            scene.id,
            SceneChange::RemoveView {
                id,
                replacement: None
            }
        )
        .is_err()
    );
    let copy = ChangeSceneLinks::prepare(
        &p,
        scene.id,
        SceneChange::Duplicate {
            name: "Backup".into(),
        },
    )
    .unwrap();
    let other = copy.result_id().unwrap();
    history.execute(&mut p, Box::new(copy)).unwrap();
    let other = p.scene(other).unwrap();
    assert_ne!(profile.id, other.profiles[0].id);
    assert_ne!(profile.settings.view_id, other.profiles[0].settings.view_id);
    assert_eq!(
        other.profiles[0].settings.view_id,
        Some(other.views.as_ref().unwrap().default_view_id)
    );
    assert!(Project::from_json(&p.to_json().unwrap()).is_ok());
    history.undo(&mut p).unwrap();
    history.undo(&mut p).unwrap();
    assert_eq!(p.schema_version, 33);
    history.redo(&mut p).unwrap();
    assert_eq!(p.scenes, reopened.scenes);
}
