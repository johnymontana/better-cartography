use super::materials::{consent, control, material_fixture};
use super::*;
use carto_core::{
    scene_mesh::SceneCamera,
    scene_view::{ScenePose, ViewEdit},
};

#[test]
fn artist_kit_review_requires_separate_geographic_consent() {
    let (dir, mut s, scene, profile) = material_fixture(false);
    let rev = s.revision();
    let defaults = KitOptions::default();
    let plan = s.scene_kit_plan(&scene, &profile, rev, defaults).unwrap();
    let validation = s
        .validate_scene_kit(&scene, &profile, rev, defaults)
        .unwrap();
    let mut args =
        json!({"scene_id":scene,"profile_id":profile,"expected_revision":rev,"options":{}});
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "terrain.scene.check_kit",
        args.clone(),
        json!(validation),
    );
    assert_inspect_matches(
        &mut s,
        "terrain.scene_transfer.list_kit",
        args.clone(),
        json!(plan),
    );
    assert!(
        s.authorize_scene_kit(&scene, &profile, rev, defaults, &plan.template)
            .is_err()
    );
    let approval = consent(plan);
    s.authorize_scene_kit(&scene, &profile, rev, defaults, &approval)
        .unwrap();
    for invalid in [
        KitOptions {
            height: true,
            ..defaults
        },
        KitOptions {
            camera: true,
            ..defaults
        },
        KitOptions {
            annotations: true,
            ..defaults
        },
    ] {
        assert!(s.scene_kit_plan(&scene, &profile, rev, invalid).is_err());
    }
    let shared = KitOptions {
        geographic: true,
        ..defaults
    };
    let grant = consent(s.scene_kit_plan(&scene, &profile, rev, shared).unwrap());
    assert!(
        s.authorize_scene_kit(&scene, &profile, rev, shared, &approval)
            .is_err()
    );
    assert!(
        s.authorize_scene_kit(
            &scene,
            &profile,
            rev,
            KitOptions {
                height: true,
                ..shared
            },
            &grant
        )
        .is_err()
    );
    assert!(
        s.authorize_scene_material(&scene, &profile, rev, GlbMaterial::Relightable, &approval)
            .is_err()
    );
    let folder = dir.path().join("unapproved");
    args["folder"] = json!(folder);
    args["approval"] = json!(approval);
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    assert!(!matches!(
        s.invoke_agent_controlled(&run, InvokeRequest::new("terrain.scene.export_kit", args)),
        Outcome::Success { .. }
    ));
    assert!(!folder.exists());
    assert_eq!(s.revision(), rev);
}

fn export(s: &Session, scene: &str, profile: &str, path: &Path, options: KitOptions) -> KitReport {
    let approval = consent(
        s.scene_kit_plan(scene, profile, s.revision(), options)
            .unwrap(),
    );
    let ready = s
        .capture_scene_kit(scene, profile, s.revision(), options, &approval, control())
        .unwrap()
        .prepare(path)
        .unwrap();
    assert!(!path.exists());
    s.finish_scene_kit(ready).unwrap().publish().unwrap()
}

#[test]
fn artist_kit_verifies_standalone_and_names_modified_files() {
    let (dir, s, scene, profile) = material_fixture(true);
    let path = dir.path().join("Artist kit");
    let options = KitOptions {
        normals: true,
        occlusion: true,
        annotations: true,
        ..Default::default()
    };
    let report = export(&s, &scene, &profile, &path, options);
    drop(s);
    assert_eq!(verify_scene_kit(&path).unwrap(), report);
    assert_eq!(
        (report.width, report.height, report.routes, report.water),
        (16, 16, 1, true)
    );
    assert_eq!(report.files.len(), 9);
    for file in [
        "manifest.json",
        "terrain.glb",
        "tint.png",
        "water.png",
        "validity.png",
        "normals.png",
        "occlusion.png",
        "routes.json",
        "annotations.json",
    ] {
        assert!(report.files.iter().any(|entry| entry.name == file));
        if file.ends_with(".json") {
            let text = fs::read_to_string(path.join(file)).unwrap();
            for forbidden in [
                "Private",
                "secret-trail",
                "EPSG",
                "2600080",
                "origin_enh_m",
                &scene,
                &profile,
            ] {
                assert!(!text.contains(forbidden), "{file} contains {forbidden}");
            }
        }
    }
    let manifest = path.join("manifest.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert!(value.get("geographic").is_none());
    assert_eq!(value["texture_bytes"], 16 * 16 * 8);
    assert!(value["route_triangles"].as_u64().unwrap() > 0);
    assert_eq!(value["max_simplification_error_m"], 0.);
    let tint = path.join("tint.png");
    let original = fs::read(&tint).unwrap();
    fs::remove_file(&tint).unwrap();
    let fails_by_name = |name: &str| {
        let error = verify_scene_kit(&path).unwrap_err().to_string();
        assert!(error.contains(name), "{error}");
    };
    fails_by_name("tint.png");
    fs::write(&tint, vec![0; original.len()]).unwrap();
    fails_by_name("tint.png");
    fs::remove_file(&tint).unwrap();
    let external = dir.path().join("external.png");
    fs::write(&external, original).unwrap();
    std::os::unix::fs::symlink(&external, &tint).unwrap();
    fails_by_name("tint.png");
    fs::remove_file(&tint).unwrap();
    fs::rename(external, &tint).unwrap();
    let extra = path.join(".unreviewed");
    fs::write(&extra, b"private").unwrap();
    fails_by_name(".unreviewed");
    fs::remove_file(&extra).unwrap();
    assert_eq!(verify_scene_kit(&path).unwrap(), report);
    let entry = &mut value["files"][0];
    let name = entry["name"].as_str().unwrap().to_owned();
    entry["sha256"] = json!("0".repeat(64));
    fs::write(&manifest, serde_json::to_vec(&value).unwrap()).unwrap();
    fails_by_name(&name);
    value["files"][0]["name"] = json!("../unapproved");
    fs::write(&manifest, serde_json::to_vec(&value).unwrap()).unwrap();
    fails_by_name("manifest.json");
}

#[test]
fn local_kit_uses_relative_heights_even_with_a_zero_profile_pivot() {
    let (dir, mut s, scene, profile) = material_fixture(true);
    let options = KitOptions {
        annotations: true,
        ..Default::default()
    };
    let original = dir.path().join("Original");
    export(&s, &scene, &profile, &original, options);
    let mut settings = s
        .resolve_scene_profile(&scene, &profile, s.revision())
        .unwrap()
        .profile
        .settings;
    assert_ne!(settings.pivot_m, 0.);
    settings.pivot_m = 0.;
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
    let local = dir.path().join("Local");
    export(&s, &scene, &profile, &local, options);
    // The first sample is -50 m. Read the actual Y of the first interleaved
    // position in the BIN chunk, independent of the manifest.
    let glb = fs::read(local.join("terrain.glb")).unwrap();
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let bin = &glb[20 + json_len + 8..];
    assert_eq!(f32::from_le_bytes(bin[4..8].try_into().unwrap()), 0.);
    for file in ["terrain.glb", "routes.json", "annotations.json"] {
        assert!(
            fs::read(local.join(file)).unwrap() == fs::read(original.join(file)).unwrap(),
            "{file} depends on the private profile pivot"
        );
    }
}

#[test]
fn artist_kit_control_reprojects_unscaled_height_and_local_camera() {
    let (dir, mut s, scene, profile) = material_fixture(false);
    let pose = ScenePose {
        camera: SceneCamera {
            target_e_m: 2_600_090.,
            target_n_m: 1_199_900.,
            target_h_m: 120.,
            heading_deg: 15.,
            depression_deg: 35.,
            width_m: 160.,
            pivot_m: 0.,
            exaggeration: 1.,
        },
        crop: None,
        show_colors: true,
    };
    let view = s
        .edit_scene_view(
            &scene,
            ViewEdit::Save {
                name: "Private survey".into(),
                pose,
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    let mut settings = s
        .resolve_scene_profile(&scene, &profile, s.revision())
        .unwrap()
        .profile
        .settings;
    settings.view_id = Some(crate::scene_view::SceneViewSummary::parse_id(&view).unwrap());
    settings.height_factor = 2.;
    s.edit_scene_profile(
        &scene,
        ProfileEdit::Update {
            id: profile.parse().unwrap(),
            name: "Delivery".into(),
            settings,
        },
        s.revision(),
    )
    .unwrap();
    let path = dir.path().join("Registered kit");
    let options = KitOptions {
        geographic: true,
        height: true,
        camera: true,
        ..Default::default()
    };
    let report = export(&s, &scene, &profile, &path, options);
    assert_eq!(
        (report.routes, report.water, report.files.len()),
        (0, false, 6)
    );
    let manifest = path.join("manifest.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let geo = &value["geographic"];
    assert_eq!(geo["crs"], "EPSG:2056");
    assert_eq!(geo["origin_enh_m"], json!([2_600_080., 1_199_920., 10.]));
    let ds = gdal::Dataset::open(path.join("height.tif")).unwrap();
    assert_eq!(ds.spatial_ref().unwrap().auth_code().unwrap(), 2056);
    assert_eq!(
        geo["pixel_corner_transform"],
        json!(ds.geo_transform().unwrap())
    );
    assert_eq!(
        ds.geo_transform().unwrap(),
        [2_600_000., 10., 0., 1_200_000., 0., -10.]
    );
    assert_eq!(geo["control_pixel"], json!([0, 0]));
    let raw = ds
        .rasterband(1)
        .unwrap()
        .read_as::<f32>((0, 0), (1, 1), (1, 1), None)
        .unwrap()
        .data()[0];
    assert_eq!(raw, -50.);
    assert_eq!(geo["control_enh_m"], json!([2_600_005., 1_199_995., -50.]));
    assert_eq!(geo["control_xyz_m"], json!([-75., -120., -75.]));
    let camera: serde_json::Value =
        serde_json::from_slice(&fs::read(path.join("camera.json")).unwrap()).unwrap();
    assert_eq!(camera["target_xyz_m"], json!([10., 220., 20.]));
    assert!(!camera.to_string().contains("Private"));
    let local = dir.path().join("Local camera");
    export(
        &s,
        &scene,
        &profile,
        &local,
        KitOptions {
            camera: true,
            ..Default::default()
        },
    );
    let camera: serde_json::Value =
        serde_json::from_slice(&fs::read(local.join("camera.json")).unwrap()).unwrap();
    assert_eq!(camera["target_xyz_m"], json!([10., 340., 20.]));
    value["geographic"]["control_xyz_m"][0] = json!(-65.);
    fs::write(manifest, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(verify_scene_kit(&path).is_err());
}

#[test]
fn artist_kit_stop_stale_and_destination_conflict_leave_files_alone() {
    let (dir, mut s, scene, profile) = material_fixture(false);
    let path = dir.path().join("Kit");
    let options = KitOptions::default();
    let prepare = |s: &Session, control| {
        let approval = consent(
            s.scene_kit_plan(&scene, &profile, s.revision(), options)
                .unwrap(),
        );
        s.capture_scene_kit(&scene, &profile, s.revision(), options, &approval, control)
            .unwrap()
            .prepare(&path)
            .unwrap()
    };
    let stop = control();
    let ready = prepare(&s, stop.clone());
    stop.cancel();
    assert!(s.finish_scene_kit(ready).is_err());
    assert_eq!(stop.used_bytes(), 0);
    assert!(!path.exists());
    let ready = prepare(&s, control());
    s.rename_terrain_scene(&scene, "Changed", s.revision())
        .unwrap();
    assert!(s.finish_scene_kit(ready).is_err());
    assert!(!path.exists());
    let issued = s.finish_scene_kit(prepare(&s, control())).unwrap();
    let staged = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().path().join("Kit"))
        .find(|p| p.join("manifest.json").exists())
        .unwrap();
    fs::write(staged.join("private.txt"), b"not approved").unwrap();
    assert!(issued.publish().is_err());
    assert!(!path.exists());
    let issued = s.finish_scene_kit(prepare(&s, control())).unwrap();
    fs::write(&path, b"keep").unwrap();
    assert!(issued.publish().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"keep");
}
