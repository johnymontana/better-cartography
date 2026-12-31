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
    let before = s.project().clone();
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
