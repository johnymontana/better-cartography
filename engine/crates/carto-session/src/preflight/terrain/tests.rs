use super::*;
use crate::{
    PreflightFinding, PreflightProfile, PreflightRequest, PreflightScope,
    scene_compare::tests::fixture, scene_labels::TerrainLabelEdit, scene_routes::tests::add_route,
};
use carto_core::{Crs, Layer, LayerKind, VectorSource, VectorStyle};

fn request() -> PreflightRequest {
    PreflightRequest {
        profile: PreflightProfile::Proof,
        scope: PreflightScope::Document,
        output_intent: None,
        effect_dpi: None,
        include_bleed: false,
    }
}

fn finding(report: &PreflightReport, code: FindingCode) -> &PreflightFinding {
    report
        .findings
        .iter()
        .find(|row| row.code == code)
        .unwrap_or_else(|| panic!("Missing {code:?} from {:?}", report.findings))
}

#[test]
fn terrain_preflight_is_shared_and_only_a_clear_camera_resolves_the_required_point() {
    let (_dir, mut s, frame, ids) = fixture();
    let route = add_route(&mut s, &frame.scene_id);
    s.set_terrain_requirements(&frame.art_id, &ids[..1], s.revision())
        .unwrap();
    let mut camera = frame.pose.unwrap().camera;
    camera.depression_deg = 90.;
    camera.heading_deg = 0.;
    let change = |s: &mut Session, camera| {
        s.set_terrain_frame(
            &frame.art_id,
            &frame.scene_id,
            &frame.view_id,
            Some(camera),
            s.revision(),
        )
        .unwrap();
    };
    change(&mut s, camera);
    s.set_terrain_label(
        &frame.art_id,
        TerrainLabelEdit::Pin {
            id: None,
            feature_id: ids[0].clone(),
            text: "Required".into(),
            priority: 1,
            baseline_pt: [140., 52.],
            bend_pt: None,
            leader: true,
        },
        s.revision(),
    )
    .unwrap();
    let ready = s.preflight_run(&request()).unwrap();
    assert!(
        !ready
            .findings
            .iter()
            .any(|r| r.code == FindingCode::TerrainVisibility)
    );
    assert_eq!(
        finding(&ready, FindingCode::TerrainRoute).evidence["feature_id"],
        route
    );
    assert_eq!(
        finding(&ready, FindingCode::TerrainRights).severity,
        FindingSeverity::Error
    );
    let label = finding(&ready, FindingCode::TerrainLabel);
    assert!(label.evidence["label_id"].is_string());
    assert_eq!(label.evidence["feature_id"], ids[0]);
    let mut before = s.project().clone();
    camera.target_e_m += 500.;
    change(&mut s, camera);
    let blocked = s.preflight_run(&request()).unwrap();
    let hidden = finding(&blocked, FindingCode::TerrainVisibility);
    assert_eq!(hidden.severity, FindingSeverity::Error);
    assert_eq!(hidden.evidence["status"], "outside");
    assert_eq!(hidden.evidence["feature_id"], ids[0]);
    assert_eq!(hidden.evidence["label_id"], label.evidence["label_id"]);
    assert_eq!(hidden.evidence["action"], "compare_cameras");
    let snapshot = s.preflight_snapshot();
    let basis = snapshot.basis();
    assert_eq!(snapshot.run(&request()).unwrap(), blocked);
    basis.verify(&s).unwrap();
    assert_eq!(
        s.preflight_snapshot()
            .run_delivery(&request(), Some(true))
            .unwrap(),
        blocked
    );
    s.undo().unwrap();
    assert!(basis.verify(&s).is_err());
    before.revision += 2;
    assert_eq!(s.project(), &before);
    assert!(
        !s.preflight_run(&request())
            .unwrap()
            .findings
            .iter()
            .any(|r| r.code == FindingCode::TerrainVisibility)
    );
}

#[test]
fn group_clip_blocks_an_otherwise_clear_route_only_when_present() {
    use crate::scene_feature::SceneFeatureEdit;
    use carto_core::scene_feature::SceneHeight;
    use serde_json::json;

    let (_dir, mut s, frame, _) = fixture();
    let mut camera = frame.pose.unwrap().camera;
    camera.depression_deg = 90.;
    camera.heading_deg = 0.;
    s.set_terrain_frame(
        &frame.art_id,
        &frame.scene_id,
        &frame.view_id,
        Some(camera),
        s.revision(),
    )
    .unwrap();
    let corner = s
        .add_rect(
            &frame.page_id,
            serde_json::from_value(json!({"at_pt":[60.,90.],"size_pt":[24.,20.]})).unwrap(),
        )
        .unwrap()
        .node
        .id
        .to_string();
    let group = s
        .art_group(&[frame.art_id.clone(), corner.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    s.art_clip_make(&group, Some(&corner)).unwrap();
    let assert_no_route_error = |report: PreflightReport| {
        assert!(
            !report
                .findings
                .iter()
                .any(|r| r.code == FindingCode::TerrainRoute)
        );
    };
    assert_no_route_error(s.preflight_run(&request()).unwrap());

    // The whole trail lies on the DEM in the center of the frame, outside the clip.
    s.db.as_ref().unwrap().execute_batch(
        "INSERT INTO comparison_features VALUES ('Trail', ST_GeomFromText('LINESTRING(2600050 1199920,2600110 1199920)'))",
    ).unwrap();
    let layer_id = s.scene_features(&frame.scene_id).unwrap().features[0]
        .layer
        .to_string();
    s.edit_scene_feature(
        &frame.scene_id,
        SceneFeatureEdit::Add {
            layer_id,
            key_column: "code".into(),
            key: "Trail".into(),
            height: SceneHeight::Ground,
        },
        s.revision(),
    )
    .unwrap();
    let cropped = s.preflight_run(&request()).unwrap();
    let error = finding(&cropped, FindingCode::TerrainRoute);
    assert_eq!(error.severity, FindingSeverity::Error);
    assert_eq!(error.evidence["action"], "inspect_routes");
    s.art_clip_release(&group).unwrap();
    assert_no_route_error(s.preflight_run(&request()).unwrap());
}

#[test]
fn terrain_review_evidence_includes_mask_data_even_at_the_same_revision() {
    let (_dir, mut s, frame, _) = fixture();
    let db = s.db.as_ref().unwrap();
    db.execute_batch(
        "CREATE TABLE preflight_lakes AS SELECT geom FROM comparison_features WHERE code='Lake'",
    )
    .unwrap();
    let layer = Layer::new(
        "Mask",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "preflight_lakes".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    let water = layer.id;
    s.project.layers.push(layer);
    s.set_scene_appearance(
        &frame.scene_id,
        "alpine",
        true,
        Some(&water.to_string()),
        true,
        s.revision(),
    )
    .unwrap();
    let mut old = s.preflight_run(&request()).unwrap();
    let ppi = finding(&old, FindingCode::TerrainPpi);
    let target = ppi.target;
    let fingerprint = ppi.evidence["approval_fingerprint"].clone();
    assert_eq!(
        ppi.evidence["effective_ppi"],
        serde_json::json!([144., 144.])
    );
    assert_eq!(ppi.evidence["source_ppi"], 18.);
    old.accept_warning(
        s.document_id(),
        s.revision(),
        FindingCode::TerrainPpi,
        target,
    )
    .unwrap();
    let mut same = s.preflight_snapshot().run(&request()).unwrap();
    same.retain_acceptances(&old.accepted_warnings).unwrap();
    assert_eq!(same, old);
    s.db.as_ref().unwrap().execute_batch(
        "UPDATE preflight_lakes SET geom=ST_GeomFromText('POLYGON ((2600010 1199990,2600070 1199990,2600070 1199940,2600010 1199940,2600010 1199990))')"
    ).unwrap();
    let mut changed = s.preflight_snapshot().run(&request()).unwrap();
    assert_eq!(changed.revision, old.revision);
    assert_ne!(
        finding(&changed, FindingCode::TerrainPpi).evidence["approval_fingerprint"],
        fingerprint
    );
    changed.retain_acceptances(&old.accepted_warnings).unwrap();
    assert!(changed.accepted_warnings.is_empty());
}

#[test]
fn missing_terrain_is_a_finding_and_existing_print_errors_remain() {
    let (_dir, mut s, frame, ids) = fixture();
    s.set_terrain_requirements(&frame.art_id, &ids[..1], s.revision())
        .unwrap();
    s.terrain_assets = Default::default();
    let before = s.project().clone();
    let report = s.preflight_snapshot().run(&request()).unwrap();
    assert_eq!(
        finding(&report, FindingCode::TerrainSource).severity,
        FindingSeverity::Error
    );
    assert_eq!(
        finding(&report, FindingCode::TerrainVisibility).evidence["status"],
        "unknown"
    );
    assert!(
        report
            .findings
            .iter()
            .any(|r| r.evidence["reason"] == "terrain_frame_preview_only")
    );
    assert_eq!(s.project(), &before);
}

#[test]
fn terrain_draft_preserves_pdf_effect_diagnostics_without_enabling_export() {
    use serde_json::json;
    let (_dir, mut s, frame, _) = fixture();
    s.set_page(
        &frame.page_id,
        serde_json::from_value(json!({"bleed_pt":12})).unwrap(),
    )
    .unwrap();
    let rect = s
        .add_rect(
            &frame.page_id,
            serde_json::from_value(json!({"at_pt":[16,18],"size_pt":[24,20],"fill":"#221144"}))
                .unwrap(),
        )
        .unwrap();
    s.art_effect_add(
        &rect.node.id.to_string(),
        crate::EffectSpec::new(crate::EffectKindName::DropShadow),
    )
    .unwrap();
    let mut preset = carto_core::print_preset::ExportPreset::templates()["Multipage PDF"].clone();
    preset.dpi = Some(300.);
    preset.bleed = true;
    let checked = s
        .capture_print_inspection("", Some(preset.clone()))
        .unwrap()
        .inspect()
        .unwrap();
    let delivery = s.finish_print_inspection(checked).unwrap();
    let layout = s
        .preflight_snapshot()
        .run(&delivery.preflight.request)
        .unwrap();
    for report in [&delivery.preflight, &layout] {
        let effect = finding(report, FindingCode::RasterEffect);
        assert_eq!(effect.severity, FindingSeverity::Note);
        assert_eq!(effect.evidence["dpi"], 300.);
        assert_eq!(effect.evidence["include_bleed"], true);
        assert_eq!(
            finding(report, FindingCode::TerrainPpi).severity,
            FindingSeverity::Warning
        );
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.evidence["reason"] == "terrain_frame_preview_only"
                    && f.severity == FindingSeverity::Error)
        );
    }
    assert!(s.prepare_reviewed_draft(preset, Some(&delivery)).is_err());
    assert!(
        carto_render::page::compile_page(
            &s.project,
            s.db.as_ref(),
            s.project.pages[0].id,
            &Default::default(),
        )
        .is_err()
    );
}

#[test]
fn terrain_draft_and_labeled_plan_inset_keep_both_missing_source_findings() {
    let (_dir, mut s, frame, _) = fixture();
    s.project.crs = Crs::Epsg { code: 2056 };
    let plan = serde_json::from_value(serde_json::json!({
        "at_pt":[250.,400.],"size_pt":[120.,80.],
        "center":[2_600_050.,1_199_910.],"scale_denominator":2000.
    }))
    .unwrap();
    s.add_frame(&frame.page_id, plan).unwrap();
    let layer = s.scene_features(&frame.scene_id).unwrap().features[0]
        .layer
        .to_string();
    s.set_style_json(
        &layer,
        r#"{"rules":[{"name":"Places","symbol":{"layers":[{"type":"label","text":{"sql":"code"}}]}}]}"#,
    ).unwrap();
    s.db = None;
    let report = s.preflight_snapshot().run(&request()).unwrap();
    assert_eq!(
        finding(&report, FindingCode::Label).evidence["reason"],
        "map_data_unavailable"
    );
    assert_eq!(
        finding(&report, FindingCode::TerrainSource).severity,
        FindingSeverity::Error
    );
}
