use super::*;
use crate::{
    capabilities::conformance::assert_inspect_matches,
    invoke::{InvokeRequest, Outcome},
    scene_profile::ProfileEdit,
    scene_surface::build::verify_scene_build,
    terrain::test_support::{read_control, terrain_session},
};
use carto_core::{
    LayerKind,
    scene_profile::{PublishQuality, TransferRule},
};
use serde_json::json;
use std::fs;

mod artist_kit;
mod materials;

fn fixture() -> (tempfile::TempDir, Session, String, String) {
    let (dir, mut s, terrain) = terrain_session();
    let terrain_id = s.existing_layer(&terrain).unwrap();
    let LayerKind::Terrain { document } = &mut s.project.layer_mut(terrain_id).unwrap().kind else {
        unreachable!()
    };
    document.sources[0].provenance.license = "CC0".into();
    document.sources[0].provenance.attribution = "Survey team".into();
    let created = s
        .create_terrain_scene(&terrain, "Private location", None, None, s.revision())
        .unwrap();
    let settings = ProfileSettings {
        version: 1,
        target: PublishTarget::Model,
        units: PublishUnits::Metres,
        size: None,
        view_id: None,
        clip: created.crop,
        height_factor: 1.,
        pivot_m: 10.,
        quality: PublishQuality::Draft,
        byte_limit: 2 << 20,
        triangle_limit: 1000,
        layers: vec![TransferRule {
            layer_id: terrain_id,
            required: true,
            mode: TransferMode::Preserve,
        }],
    };
    let scene = created.scene_id;
    let profile = s
        .edit_scene_profile(
            &scene,
            ProfileEdit::Create {
                name: "Restricted notes".into(),
                settings,
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    (dir, s, scene, profile)
}

fn review(s: &Session, scene: &str, profile: &str) -> TransferApproval {
    let mut approval = s
        .scene_transfer_plan(scene, profile, s.revision())
        .unwrap()
        .template;
    for layer in &mut approval.layers {
        layer.losses_confirmed = true;
        if !layer.attribution.is_empty() {
            layer.rights_confirmed = true;
            layer.site_reviewed = true;
        }
    }
    approval
}

#[test]
fn glb_inspection_never_grants_export_authority() {
    let (dir, mut s, scene, profile) = fixture();
    let rev = s.revision();
    let validation = s.validate_scene_glb(&scene, &profile, rev).unwrap();
    let mut args = json!({"scene_id":scene, "profile_id":profile, "expected_revision":rev});
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "terrain.scene.check_glb",
        args.clone(),
        serde_json::to_value(validation).unwrap(),
    );
    let plan = s.scene_transfer_plan(&scene, &profile, rev).unwrap();
    assert!(
        s.capture_scene_glb(&scene, &profile, rev, &plan.template, read_control())
            .is_err()
    );
    let mut approval = review(&s, &scene, &profile);
    approval.layers[0].site_reviewed = false;
    assert!(
        s.capture_scene_glb(&scene, &profile, rev, &approval, read_control())
            .is_err()
    );
    let approval = review(&s, &scene, &profile);
    let path = dir.path().join("agent");
    args["folder"] = json!(path);
    args["approval"] = json!(approval);
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let outcome =
        s.invoke_agent_controlled(&run, InvokeRequest::new("terrain.scene.export_glb", args));
    assert!(!matches!(outcome, Outcome::Success { .. }));
    assert!(!path.exists());
    assert_eq!(s.revision(), rev);
}

#[test]
fn glb_keeps_geography_private_and_verifies_the_exact_delivery() {
    let (dir, s, scene, profile) = fixture();
    let path = dir.path().join("Model");
    let before = s.project().clone();
    let approval = review(&s, &scene, &profile);
    let prepared = s
        .capture_scene_glb(&scene, &profile, s.revision(), &approval, read_control())
        .unwrap()
        .prepare(&path)
        .unwrap();
    assert!(!path.exists());
    let receipt = s.finish_scene_build(prepared).unwrap().publish().unwrap();
    assert_eq!(receipt, verify_scene_build(&path).unwrap());
    assert_eq!(receipt.writer, "scene-terrain-glb/1");
    assert_eq!(s.project(), &before);
    assert_eq!(receipt.registration["spacing_m"], 10.);
    let metrics = receipt.glb.as_ref().unwrap();
    assert_eq!(metrics.origin_m, [2_600_080., 1_199_920., 10.]);
    assert_eq!(metrics.height_factor, 1.);
    assert_eq!((metrics.vertices, metrics.triangles), (256, 450));
    assert_eq!(fs::read_dir(&path).unwrap().count(), 3);
    let credits = fs::read(path.join("credits.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&credits).unwrap(),
        json!({"version":1, "attribution":["Survey team"]})
    );
    let bytes = fs::read(path.join("terrain.glb")).unwrap();
    assert_eq!(&bytes[..4], b"glTF");
    for secret in [
        "Private location",
        "Restricted notes",
        "EPSG",
        "2600080",
        &scene,
        &profile,
    ] {
        assert!(!bytes.windows(secret.len()).any(|v| v == secret.as_bytes()));
    }
    let mut altered = receipt.clone();
    altered.glb.as_mut().unwrap().origin_m[0] += 10.;
    let record = path.join("receipt.json");
    fs::write(&record, serde_json::to_vec(&altered).unwrap()).unwrap();
    assert!(verify_scene_build(&path).is_err());
    // The private origin and first sample agree with each other, but are
    // outside the model clip for which permission was recorded.
    let mut shifted = receipt.clone();
    let west = shifted.registration["origin_center_m"][0].as_f64().unwrap();
    shifted.registration["origin_center_m"][0] = json!(west + 1000.);
    shifted.glb.as_mut().unwrap().origin_m[0] += 1000.;
    fs::write(&record, serde_json::to_vec(&shifted).unwrap()).unwrap();
    assert!(verify_scene_build(&path).is_err());
    let mut altered = receipt.clone();
    altered.decisions["approvals"]["layers"][0]["rights_confirmed"] = json!(false);
    fs::write(&record, serde_json::to_vec(&altered).unwrap()).unwrap();
    assert!(verify_scene_build(&path).is_err());
    altered.decisions["approvals"]["layers"][0]["rights_confirmed"] = json!(true);
    altered.decisions["approvals"]["layers"][0]["attribution"] = json!("Different survey");
    fs::write(&record, serde_json::to_vec(&altered).unwrap()).unwrap();
    assert!(verify_scene_build(&path).is_err());
    fs::write(&record, serde_json::to_vec(&receipt).unwrap()).unwrap();
    fs::write(path.join("probe.glb"), b"not a model artifact").unwrap();
    assert!(verify_scene_build(&path).is_err());
    fs::remove_file(path.join("probe.glb")).unwrap();
    fs::write(path.join("credits.json"), b"{}").unwrap();
    assert!(verify_scene_build(&path).is_err());
}

#[test]
fn glb_uses_native_centres_or_refuses_before_allocating() {
    let grid = ProcessingGrid {
        crs: carto_core::Crs::Epsg { code: 2056 },
        origin: [2_600_000., 1_200_000.],
        width: 1024,
        height: 768,
        resolution_m: 10.,
    };
    assert!(sample_window(&grid, grid.extent().unwrap()).is_err());
    let clip = Bbox::new(2_600_000., 1_194_880., 2_607_680., 1_200_000.);
    let (window, _) = sample_window(&grid, clip).unwrap();
    assert_eq!((window.width, window.height), (768, 512));
}

#[test]
fn glb_skips_explicitly_omitted_water_and_refuses_required_water() {
    let (dir, mut s, scene, profile) = fixture();
    let saved = s
        .resolve_scene_profile(&scene, &profile, s.revision())
        .unwrap()
        .profile;
    let mut settings = saved.settings;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/tetons/lakes.geojson");
    let water = s.import_vector(&path, Some("Private Lakes")).unwrap().id;
    s.set_scene_appearance(&scene, "alpine", true, Some(&water), true, s.revision())
        .unwrap();
    settings.layers.push(TransferRule {
        layer_id: water.parse().unwrap(),
        required: false,
        mode: TransferMode::Omit,
    });
    let update = |s: &mut Session, settings| {
        s.edit_scene_profile(
            &scene,
            ProfileEdit::Update {
                id: saved.id,
                name: saved.name.clone(),
                settings,
            },
            s.revision(),
        )
        .unwrap();
    };
    update(&mut s, settings.clone());
    s.validate_scene_glb(&scene, &profile, s.revision())
        .unwrap();
    let approval = review(&s, &scene, &profile);
    assert!(approval.layers[1].attribution.is_empty());
    let destination = dir.path().join("Model");
    let prepared = s
        .capture_scene_glb(&scene, &profile, s.revision(), &approval, read_control())
        .unwrap()
        .prepare(&destination)
        .unwrap();
    let receipt = s.finish_scene_build(prepared).unwrap().publish().unwrap();
    assert!(receipt.water_fingerprint.is_none());
    assert_eq!(receipt.glb.unwrap().triangles, 450);
    settings.layers[1].mode = TransferMode::Bake;
    settings.layers[1].required = true;
    update(&mut s, settings);
    assert!(
        s.validate_scene_glb(&scene, &profile, s.revision())
            .is_err()
    );
    let mut approval = review(&s, &scene, &profile);
    approval.layers[1].attribution = "Lake survey".into();
    approval.layers[1].rights_confirmed = true;
    approval.layers[1].site_reviewed = true;
    assert!(
        s.capture_scene_glb(&scene, &profile, s.revision(), &approval, read_control())
            .is_err()
    );
}

#[test]
fn glb_rechecks_terrain_rights_before_issuing() {
    let (dir, mut s, scene, profile) = fixture();
    let approval = review(&s, &scene, &profile);
    let destination = dir.path().join("Model");
    let prepared = s
        .capture_scene_glb(&scene, &profile, s.revision(), &approval, read_control())
        .unwrap()
        .prepare(&destination)
        .unwrap();
    let terrain_id = s.existing_layer(&approval.layers[0].layer_id).unwrap();
    let LayerKind::Terrain { document } = &mut s.project.layer_mut(terrain_id).unwrap().kind else {
        unreachable!()
    };
    document.sources[0].provenance.license = "Unknown".into();
    assert!(
        s.validate_scene_glb(&scene, &profile, s.revision())
            .is_err()
    );
    assert!(s.finish_scene_build(prepared).is_err());
    assert!(!destination.exists());
}

#[test]
fn glb_refuses_stale_approval_stop_and_existing_output() {
    let (dir, mut s, scene, profile) = fixture();
    let path = dir.path().join("Model");
    let approval = review(&s, &scene, &profile);
    let capture = |s: &Session, control| {
        s.capture_scene_glb(&scene, &profile, s.revision(), &approval, control)
    };
    let stop = read_control();
    let ready = capture(&s, stop.clone()).unwrap().prepare(&path).unwrap();
    stop.cancel();
    assert!(s.finish_scene_build(ready).is_err());
    assert!(!path.exists());
    assert_eq!(stop.used_bytes(), 0);
    let ready = capture(&s, read_control()).unwrap().prepare(&path).unwrap();
    s.rename_terrain_scene(&scene, "Changed", s.revision())
        .unwrap();
    assert!(s.finish_scene_build(ready).is_err());
    assert!(capture(&s, read_control()).is_err());
    assert!(!path.exists());
    let current = review(&s, &scene, &profile);
    let ready = s
        .capture_scene_glb(&scene, &profile, s.revision(), &current, read_control())
        .unwrap()
        .prepare(&path)
        .unwrap();
    fs::write(&path, b"Keep this file").unwrap();
    let issued = s.finish_scene_build(ready).unwrap();
    assert!(issued.publish().is_err());
    assert_eq!(fs::read(path).unwrap(), b"Keep this file");
}
