use super::*;
use crate::scene_feature::SceneFeatureEdit;
use GlbMaterial::{Baked, Relightable};
use carto_core::{Crs, Layer, LayerSource, VectorSource, VectorStyle, scene_feature::SceneHeight};
use carto_data::Database;

pub(super) fn material_fixture(selected: bool) -> (tempfile::TempDir, Session, String, String) {
    let (dir, mut session, scene, profile) = fixture();
    let mut settings = session
        .resolve_scene_profile(&scene, &profile, session.revision())
        .unwrap()
        .profile
        .settings;
    settings.triangle_limit = 4_000;
    let db = Database::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE lakes(geom GEOMETRY('EPSG:2056'));
         INSERT INTO lakes VALUES (ST_GeomFromText('POLYGON((2600020 1199900,2600100 1199900,2600100 1199980,2600020 1199980,2600020 1199900))'));
         CREATE TABLE trails(code VARCHAR, geom GEOMETRY('EPSG:2056'));
         INSERT INTO trails VALUES ('secret-trail', ST_GeomFromText('LINESTRING(2600010 1199920,2600130 1199920)'));"
    ).unwrap();
    session.data.set(db.try_clone().unwrap());
    session.db = Some(db);
    let mut add = |table: &str, mode| {
        let layer = Layer::new(
            format!("Private {table}"),
            LayerKind::Vector {
                source: VectorSource::Table {
                    table: table.into(),
                    geometry_column: "geom".into(),
                    crs: Crs::Epsg { code: 2056 },
                    derived: None,
                },
                style: VectorStyle::default(),
                label_overrides: Default::default(),
            },
        );
        let id = layer.id;
        session.project.layers.push(layer);
        settings.layers.push(TransferRule {
            layer_id: id,
            required: false,
            mode: if selected { mode } else { TransferMode::Omit },
        });
        id.to_string()
    };
    let water = add("lakes", TransferMode::Bake);
    let trail = add("trails", TransferMode::Preserve);
    session
        .set_scene_appearance(
            &scene,
            "alpine",
            true,
            Some(&water),
            true,
            session.revision(),
        )
        .unwrap();
    session
        .edit_scene_feature(
            &scene,
            SceneFeatureEdit::Add {
                layer_id: trail,
                key_column: "code".into(),
                key: "secret-trail".into(),
                height: SceneHeight::Ground,
            },
            session.revision(),
        )
        .unwrap();
    session
        .edit_scene_profile(
            &scene,
            ProfileEdit::Update {
                id: profile.parse().unwrap(),
                name: "Model".into(),
                settings,
            },
            session.revision(),
        )
        .unwrap();
    (dir, session, scene, profile)
}

fn approve(s: &Session, scene: &str, profile: &str, material: GlbMaterial) -> TransferApproval {
    let plan = s
        .scene_material_plan(scene, profile, s.revision(), material)
        .unwrap();
    consent(plan)
}

pub(super) fn consent(plan: crate::scene_transfer::TransferPlan) -> TransferApproval {
    let mut approval = plan.template;
    for (layer, item) in approval.layers.iter_mut().zip(&plan.elements) {
        layer.losses_confirmed = true;
        if item.mode == TransferMode::Omit {
            continue;
        }
        layer.rights_confirmed = true;
        layer.site_reviewed = true;
        if layer.attribution.is_empty() {
            layer.attribution = "Local survey".into();
        }
    }
    approval
}

pub(super) fn control() -> TerrainReadControl {
    TerrainReadControl::new(256 << 20).unwrap()
}

#[test]
fn material_review_binds_mode_and_requires_author_consent() {
    let (dir, mut s, scene, profile) = material_fixture(false);
    let rev = s.revision();
    let val = s
        .validate_scene_material(&scene, &profile, rev, Baked)
        .unwrap();
    let plan = s.scene_material_plan(&scene, &profile, rev, Baked).unwrap();
    let mut args =
        json!({"scene_id":scene,"profile_id":profile,"expected_revision":rev,"material":"baked"});
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "terrain.scene.check_material",
        args.clone(),
        json!(val),
    );
    assert_inspect_matches(
        &mut s,
        "terrain.scene_transfer.list_material",
        args.clone(),
        json!(plan),
    );
    assert!(
        s.authorize_scene_material(&scene, &profile, rev, Baked, &plan.template)
            .is_err()
    );
    let approval = approve(&s, &scene, &profile, Baked);
    assert!(
        s.authorize_scene_material(&scene, &profile, rev, Relightable, &approval)
            .is_err()
    );
    assert!(
        s.authorize_scene_transfer(&scene, &profile, rev, &approval)
            .is_err()
    );
    assert!(
        s.authorize_scene_material(&scene, &profile, rev, Baked, &review(&s, &scene, &profile))
            .is_err()
    );
    let mut unreviewed = approval.clone();
    unreviewed.layers[1].losses_confirmed = false;
    assert!(
        s.authorize_scene_material(&scene, &profile, rev, Baked, &unreviewed)
            .is_err()
    );
    let folder = dir.path().join("unapproved");
    args["folder"] = json!(folder);
    args["approval"] = json!(approval);
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    assert!(!matches!(
        s.invoke_agent_controlled(
            &run,
            InvokeRequest::new("terrain.scene.export_material", args)
        ),
        Outcome::Success { .. }
    ));
    assert!(!folder.exists());
    assert_eq!(s.revision(), rev);
}

#[test]
fn material_export_roundtrips_selected_water_and_routes() {
    let (dir, s, scene, profile) = material_fixture(true);
    let rev = s.revision();
    for mode in [Baked, Relightable] {
        let approval = approve(&s, &scene, &profile, mode);
        let path = dir.path().join(format!("{mode:?}"));
        let ready = s
            .capture_scene_material(&scene, &profile, rev, mode, &approval, control())
            .unwrap()
            .prepare(&path)
            .unwrap();
        assert!(!path.exists());
        let receipt = s.finish_scene_build(ready).unwrap().publish().unwrap();
        assert_eq!(verify_scene_build(&path).unwrap(), receipt);
        assert!(receipt.water_fingerprint.is_some());
        let parts = receipt.components.as_ref().unwrap();
        assert_eq!(parts.material, mode);
        assert!(parts.water && parts.routes == 1 && parts.route_triangles > 0);
        assert_eq!(parts.texture_bytes, 16 * 16 * 8);
        let bytes = fs::read(path.join("terrain.glb")).unwrap();
        let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let header: serde_json::Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
        assert_eq!(header["images"].as_array().unwrap().len(), 2);
        assert_eq!(
            header["materials"][0]["extensions"]["KHR_materials_unlit"].is_object(),
            mode == Baked
        );
        let text = header.to_string();
        assert!(
            !text.contains("secret-trail") && !text.contains("Private") && !text.contains(&scene)
        );
        let credits: serde_json::Value =
            serde_json::from_slice(&fs::read(path.join("credits.json")).unwrap()).unwrap();
        assert_eq!(
            credits["attribution"],
            json!(["Local survey", "Survey team"])
        );
        let mut altered = receipt.clone();
        altered.components.as_mut().unwrap().material =
            if mode == Baked { Relightable } else { Baked };
        fs::write(
            path.join("receipt.json"),
            serde_json::to_vec(&altered).unwrap(),
        )
        .unwrap();
        assert!(verify_scene_build(&path).is_err());
    }
}

#[test]
fn material_export_excludes_unreadable_omitted_layers_before_any_capture() {
    let (dir, mut s, scene, profile) = material_fixture(false);
    let layers = s
        .resolve_scene_profile(&scene, &profile, s.revision())
        .unwrap()
        .profile
        .settings
        .layers;
    for rule in &layers[1..] {
        s.project.layer_mut(rule.layer_id).unwrap().source = Some(LayerSource::Catalog {
            snapshot: json!({"edition":"unverified"}),
        });
    }
    s.db.as_ref()
        .unwrap()
        .execute_batch("DROP TABLE trails; DROP TABLE lakes;")
        .unwrap();
    let approval = approve(&s, &scene, &profile, Relightable);
    let ready = s
        .capture_scene_material(
            &scene,
            &profile,
            s.revision(),
            Relightable,
            &approval,
            control(),
        )
        .unwrap()
        .prepare(&dir.path().join("only-land"))
        .unwrap();
    let report = s.finish_scene_build(ready).unwrap().publish().unwrap();
    assert!(report.water_fingerprint.is_none());
    let parts = report.components.unwrap();
    assert!(!parts.water && parts.routes == 0);
    assert_eq!(parts.texture_bytes, 16 * 16 * 4);
}

#[test]
fn material_export_blocks_restricted_routes_before_resolving_the_table() {
    let (_dir, mut s, scene, profile) = material_fixture(true);
    let approval = approve(&s, &scene, &profile, Baked);
    let id = s.existing_layer(&approval.layers[2].layer_id).unwrap();
    s.project.layer_mut(id).unwrap().source = Some(LayerSource::Catalog {
        snapshot: json!({"edition":"unverified"}),
    });
    s.db.as_ref()
        .unwrap()
        .execute_batch("DROP TABLE trails;")
        .unwrap();
    let plan = s
        .scene_material_plan(&scene, &profile, s.revision(), Baked)
        .unwrap();
    assert!(plan.elements[2].blocker.is_some());
    assert!(
        s.capture_scene_material(&scene, &profile, s.revision(), Baked, &approval, control())
            .is_err()
    );
}

#[test]
fn material_export_rejects_stop_and_missing_textures() {
    let (_dir, s, scene, profile) = fixture();
    let id = s.project.scenes[0].surface.layer;
    let error = s
        .validate_scene_material(&scene, &profile, s.revision(), Baked)
        .unwrap_err();
    assert!(error.to_string().contains(&id.to_string()));
    let (dir, mut s, scene, profile) = material_fixture(true);
    let rev = s.revision();
    let approval = approve(&s, &scene, &profile, Baked);
    let mut surface = s.inspect_scene_surface(&scene, None, rev).unwrap();
    let (selection, _) = s.material_review(&scene, &profile, rev, Baked).unwrap();
    surface.textures.as_mut().unwrap().water_mask.clear();
    let error = selection.check_surface(&surface).unwrap_err();
    assert!(error.to_string().contains(&approval.layers[1].layer_id));
    let path = dir.path().join("Model");
    let stop = control();
    let ready = s
        .capture_scene_material(&scene, &profile, rev, Baked, &approval, stop.clone())
        .unwrap()
        .prepare(&path)
        .unwrap();
    stop.cancel();
    assert!(s.finish_scene_build(ready).is_err());
    let ready = s
        .capture_scene_material(&scene, &profile, rev, Baked, &approval, control())
        .unwrap()
        .prepare(&path)
        .unwrap();
    let route = s.existing_layer(&approval.layers[2].layer_id).unwrap();
    s.project.layer_mut(route).unwrap().visible = false;
    assert!(s.finish_scene_build(ready).is_err());
    assert!(!path.exists());
}
