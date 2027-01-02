use super::*;
use crate::{
    capabilities::conformance::assert_inspect_matches,
    invoke::{InvokeRequest, Outcome},
    scene_profile::ProfileEdit,
    terrain::test_support::{read_control, terrain_session},
};
use carto_core::scene_profile::{
    ProfileSettings, PublishQuality, PublishTarget, PublishUnits, TransferMode, TransferRule,
};
use std::fs;

fn fixture() -> (tempfile::TempDir, Session, String, String) {
    let (temp, mut s, layer) = terrain_session();
    let terrain = s.existing_layer(&layer).unwrap();
    let created = s
        .create_terrain_scene(&layer, "Guide", None, None, s.revision())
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
        layers: vec![TransferRule {
            layer_id: terrain,
            required: true,
            mode: TransferMode::Preserve,
        }],
    };
    let id = s
        .edit_scene_profile(
            &created.scene_id,
            ProfileEdit::Create {
                name: "Studio".into(),
                settings,
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    (temp, s, created.scene_id, id)
}

#[test]
fn private_build_validates_and_rejects_agent_write() {
    let (temp, mut s, scene, profile) = fixture();
    let before = s.project().clone();
    let folder = temp.path().join("not-authorized");
    let validation = s
        .validate_scene_build(&scene, &profile, s.revision())
        .unwrap();
    let mut args = json!({"scene_id":scene,"profile_id":profile,"expected_revision":s.revision()});
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "terrain.scene.check_build",
        args.clone(),
        serde_json::to_value(validation).unwrap(),
    );
    args["folder"] = json!(folder);
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let attempt = s.invoke_agent_controlled(
        &run,
        InvokeRequest::new("terrain.scene.run_test_build", args),
    );
    assert!(!matches!(attempt, Outcome::Success { .. }));
    assert!(!folder.exists());
    assert_eq!(s.project(), &before);
}

#[test]
fn stop_and_stale_promotion_leave_no_output_and_retry_is_independent() {
    let (temp, mut s, scene, profile) = fixture();
    let path = temp.path().join("my scene");
    let capture = |s: &Session, stop: &TerrainReadControl| {
        s.capture_scene_build(&scene, &profile, s.revision(), stop.clone())
    };
    let stop = read_control();
    stop.cancel();
    assert!(capture(&s, &stop).is_err());
    let stop = read_control();
    let trial = capture(&s, &stop).unwrap();
    let pending = trial.prepare_with(&path, 0, serde_json::json!([]), |_, _, control, _| {
        control.cancel();
        Ok(vec![("measurement.json", vec![1])])
    });
    assert!(pending.is_err());
    assert!(!path.exists());
    let stop = read_control();
    let prepared = capture(&s, &stop).unwrap().prepare(&path).unwrap();
    stop.cancel();
    assert!(s.finish_scene_build(prepared).is_err());
    assert!(!path.exists());
    let prepared = capture(&s, &read_control())
        .unwrap()
        .prepare(&path)
        .unwrap();
    s.rename_terrain_scene(&scene, "Ridge", s.revision())
        .unwrap();
    assert!(s.finish_scene_build(prepared).is_err());
    assert!(!path.exists());
    assert!(!fs::read_dir(temp.path()).unwrap().flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with(".carto-effect-")
    }));
    let revision = s.revision();
    let prepared = capture(&s, &read_control())
        .unwrap()
        .prepare(&path)
        .unwrap();
    let issued = s.finish_scene_build(prepared).unwrap();
    let receipt = issued.publish().unwrap();
    assert_eq!(receipt, verify_scene_build(&path).unwrap());
    assert_eq!(receipt.revision, revision);
    assert_eq!(s.revision(), revision);
    assert_eq!(receipt.artifacts.len(), 1);
    assert!(
        capture(&s, &read_control())
            .unwrap()
            .prepare(&path)
            .is_err()
    );
    assert_eq!(receipt, verify_scene_build(&path).unwrap());
    let product = path.join("measurement.json");
    let mut changed = fs::read(&product).unwrap();
    changed[0] ^= 1;
    fs::write(product, changed).unwrap();
    assert!(verify_scene_build(&path).is_err());
}

#[test]
fn constrained_probe_budget_releases_the_surface_before_retry() {
    let (temp, s, scene, profile) = fixture();
    let path = temp.path().join("trial");
    // Inject a small per-job limit. Do not consume physical memory or alter
    // the budget shared with other tests and interactive documents.
    let control = TerrainReadControl::new(64 << 20).unwrap();
    let capture = || {
        s.capture_scene_build(&scene, &profile, s.revision(), control.clone())
            .unwrap()
    };
    let blocked = capture().prepare_with(&path, 112 << 20, json!([]), |_, _, _, _| {
        panic!("the writer must not run without its full reservation")
    });
    assert!(matches!(
        blocked,
        Err(SessionError::Terrain(
            carto_terrain::TerrainReadError::BudgetExceeded { .. }
        ))
    ));
    assert!(control.peak_bytes() > 0);
    assert_eq!(control.used_bytes(), 0);
    assert!(!path.exists());
    let retry = capture().prepare(&path).unwrap();
    s.finish_scene_build(retry).unwrap().publish().unwrap();
    assert_eq!(control.used_bytes(), 0);
    verify_scene_build(&path).unwrap();
}

#[test]
fn unexpected_names_overrun_and_late_destination_cannot_replace_work() {
    let (temp, s, scene, profile) = fixture();
    let path = temp.path().join("trial");
    let capture = || {
        s.capture_scene_build(&scene, &profile, s.revision(), read_control())
            .unwrap()
    };
    for files in [
        vec![("../outside", vec![0])],
        vec![("proof.png", vec![0; 3 << 20])],
    ] {
        assert!(
            capture()
                .prepare_with(&path, 0, serde_json::json!([]), |_, _, _, _| Ok(files))
                .is_err()
        );
        assert!(!path.exists());
        assert!(!temp.path().join("outside").exists());
    }
    let prepared = capture().prepare(&path).unwrap();
    fs::write(&path, b"keep").unwrap();
    let issued = s.finish_scene_build(prepared).unwrap();
    assert!(issued.publish().is_err());
    assert_eq!(fs::read(path).unwrap(), b"keep");
}
