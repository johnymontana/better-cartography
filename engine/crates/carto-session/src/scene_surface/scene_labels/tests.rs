use super::*;
use crate::{
    Session,
    invoke::{InvokeRequest, Outcome},
    scene_compare::tests::{add_target, fixture},
    scene_feature::SceneFeatureEdit,
    terrain::test_support::read_control,
    terrain_frame::TerrainFrameInfo,
};
use serde_json::{Value, json};

fn overhead(s: &mut Session, frame: &TerrainFrameInfo) {
    let mut camera = frame.pose.unwrap().camera;
    camera.depression_deg = 90.;
    s.set_terrain_frame(
        &frame.art_id,
        &frame.scene_id,
        &frame.view_id,
        Some(camera),
        s.revision(),
    )
    .unwrap();
}

fn pin(feature_id: &str) -> TerrainLabelEdit {
    TerrainLabelEdit::Pin {
        id: None,
        feature_id: feature_id.to_owned(),
        text: "Lake".into(),
        priority: 5,
        baseline_pt: [145., 55.],
        bend_pt: Some([140., 65.]),
        leader: true,
    }
}

pub(crate) fn context_args(s: &mut Session, frame: &TerrainFrameInfo, row: &str) -> Value {
    let feature = add_target(s, &frame.scene_id);
    overhead(s, frame);
    let mut args = json!({"art_id":frame.art_id,"expected_revision":s.revision()});
    if row == "art.terrain_frame.set_label" {
        args["edit"] = json!(pin(&feature));
    }
    args
}

fn review(s: &Session, frame: &TerrainFrameInfo) -> TerrainLabelRead {
    let snapshot = s
        .snapshot_scene_labels(&frame.art_id, s.revision(), read_control())
        .unwrap();
    s.finish_scene_labels(snapshot.prepare().unwrap()).unwrap()
}

fn stored(read: &TerrainLabelRead) -> TerrainLabelReview {
    read.report()
        .labels
        .iter()
        .find(|r| r.id.is_some())
        .unwrap()
        .clone()
}

#[test]
fn only_the_author_approves_a_visible_endpoint_and_camera_changes_require_review() {
    let (_dir, mut s, frame, ids) = fixture();
    overhead(&mut s, &frame);
    let revision = s.revision();
    let mut before = s.project().clone();
    let read = review(&s, &frame);
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let request = InvokeRequest::new(
        "art.terrain_frame.check_labels",
        json!({"art_id":frame.art_id,"expected_revision":revision}),
    );
    let answer = s.invoke_agent_controlled(&run, request);
    let Outcome::Success { result, .. } = answer else {
        panic!("{answer:?}")
    };
    assert!(result["job_id"].is_string());
    assert_eq!(result["report"], json!(read.report()));
    assert_eq!(s.project(), &before);
    let request = InvokeRequest::new(
        "art.terrain_frame.set_label",
        json!({"art_id":frame.art_id,"expected_revision":revision,"edit":pin(&ids[1])}),
    );
    let answer = s.invoke_agent_controlled(&run, request);
    let Outcome::Success { result, .. } = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(result, json!({"changed":true,"revision":revision+1}));
    assert!(
        s.set_terrain_label_from_review(&read, pin(&ids[0]))
            .is_err()
    );
    let proposed = review(&s, &frame);
    let row = stored(&proposed);
    assert!(
        row.pinned && !row.approved && row.problem.is_none(),
        "{row:?}"
    );
    assert_eq!(row.anchor_m, [2_600_080., 1_199_920.]);
    assert_eq!(row.baseline_pt, Some([145., 55.]));
    assert_eq!(row.bend_pt, Some([140., 65.]));
    let id = row.id.unwrap();
    let approve = TerrainLabelEdit::Approve {
        id: id.clone(),
        anchor_pt: row.anchor_pt.unwrap(),
    };
    assert!(
        s.set_terrain_label_from_review(
            &proposed,
            TerrainLabelEdit::Approve {
                id,
                anchor_pt: [0., 0.]
            }
        )
        .is_err()
    );
    let request = InvokeRequest::new(
        "art.terrain_frame.set_label",
        json!({"art_id":frame.art_id,"expected_revision":s.revision(),"edit":approve}),
    );
    assert!(!matches!(
        s.invoke_agent_controlled(&run, request),
        Outcome::Success { .. }
    ));
    assert_eq!(s.revision(), revision + 1);
    assert!(s.set_terrain_label_from_review(&proposed, approve).unwrap());
    let accepted = stored(&review(&s, &frame));
    assert!(accepted.approved);
    assert_eq!(accepted.approved_anchor_pt, accepted.anchor_pt);
    let mut pinned = s.project().clone();
    let reopened: Project = serde_json::from_value(json!(pinned)).unwrap();
    assert_eq!(reopened.pages, pinned.pages);
    let mut camera = frame.pose.unwrap().camera;
    camera.heading_deg = 90.;
    camera.depression_deg = 90.;
    camera.target_n_m += 15.;
    s.set_terrain_frame(
        &frame.art_id,
        &frame.scene_id,
        &frame.view_id,
        Some(camera),
        s.revision(),
    )
    .unwrap();
    let stale = stored(&review(&s, &frame));
    assert!(!stale.approved);
    assert_eq!(stale.approved_anchor_pt, accepted.approved_anchor_pt);
    assert_ne!(stale.anchor_pt, accepted.anchor_pt);
    assert_eq!(stale.baseline_pt, accepted.baseline_pt);
    s.undo().unwrap();
    pinned.revision += 2;
    assert_eq!(s.project(), &pinned);
    s.undo().unwrap();
    s.undo().unwrap();
    before.revision += 6;
    assert_eq!(s.project(), &before);
}

#[test]
fn pin_survives_a_hidden_or_replaced_target_and_relink_is_explicit() {
    let (_dir, mut s, frame, ids) = fixture();
    overhead(&mut s, &frame);
    s.set_terrain_label(&frame.art_id, pin(&ids[1]), s.revision())
        .unwrap();
    let original = stored(&review(&s, &frame));
    let id = original.id.clone().unwrap();
    s.edit_scene_feature(
        &frame.scene_id,
        SceneFeatureEdit::Visible {
            feature_id: ids[1].clone(),
            visible: false,
        },
        s.revision(),
    )
    .unwrap();
    let hidden = stored(&review(&s, &frame));
    assert_eq!(hidden.visibility, Visibility::Unknown);
    assert!(hidden.problem.is_some() && hidden.anchor_pt.is_none());
    assert_eq!(
        (hidden.text.as_str(), hidden.baseline_pt),
        ("Lake", original.baseline_pt)
    );
    s.undo().unwrap();
    s.db.as_ref()
        .unwrap()
        .execute_batch(
            "UPDATE comparison_features SET geom=ST_Point(2600060,1199930) WHERE code='Lake'",
        )
        .unwrap();
    assert!(
        s.snapshot_scene_surface(&frame.scene_id, None, s.revision(), read_control())
            .unwrap()
            .prepare()
            .is_err()
    );
    let review_replaced = review(&s, &frame);
    let replaced = stored(&review_replaced);
    assert_eq!(replaced, hidden);
    assert!(
        s.set_terrain_label_from_review(
            &review_replaced,
            TerrainLabelEdit::Approve {
                id: id.clone(),
                anchor_pt: original.anchor_pt.unwrap()
            }
        )
        .is_err()
    );
    // Hide the broken scene feature first. Relinking a label must not
    // "repair" a separate, still-invalid scene overlay by implication.
    s.edit_scene_feature(
        &frame.scene_id,
        SceneFeatureEdit::Visible {
            feature_id: ids[1].clone(),
            visible: false,
        },
        s.revision(),
    )
    .unwrap();
    s.set_terrain_label(
        &frame.art_id,
        TerrainLabelEdit::Relink {
            id: id.clone(),
            feature_id: ids[0].clone(),
        },
        s.revision(),
    )
    .unwrap();
    let linked = stored(&review(&s, &frame));
    assert_eq!(linked.id, original.id);
    assert_eq!(linked.feature_id, ids[0]);
    assert_eq!(linked.key, "Point");
    assert_eq!(linked.text, "Lake");
    assert_eq!(linked.baseline_pt, original.baseline_pt);
    assert_eq!(linked.bend_pt, original.bend_pt);
    assert!(!linked.approved && linked.approved_anchor_pt.is_none());
    s.set_terrain_label(
        &frame.art_id,
        TerrainLabelEdit::Suppress {
            id: id.clone(),
            suppressed: true,
        },
        s.revision(),
    )
    .unwrap();
    let suppressed = stored(&review(&s, &frame));
    assert!(suppressed.suppressed && suppressed.bounds_pt.is_none());
    s.undo().unwrap();
    let mut pinned = s.project().clone();
    s.set_terrain_label(
        &frame.art_id,
        TerrainLabelEdit::Reset { id: id.clone() },
        s.revision(),
    )
    .unwrap();
    let reset = stored(&review(&s, &frame));
    assert!(!reset.pinned && reset.bend_pt.is_none() && !reset.approved);
    s.undo().unwrap();
    pinned.revision += 2;
    assert_eq!(s.project(), &pinned);
    s.set_terrain_label(&frame.art_id, TerrainLabelEdit::Detach { id }, s.revision())
        .unwrap();
    assert!(
        review(&s, &frame)
            .report()
            .labels
            .iter()
            .all(|r| r.id.is_none())
    );
    s.undo().unwrap();
    pinned.revision += 2;
    assert_eq!(s.project(), &pinned);
}

#[test]
fn cancelled_or_foreign_review_has_no_authority() {
    let (_dir, mut s, frame, ids) = fixture();
    let control = read_control();
    let prepared = s
        .snapshot_scene_labels(&frame.art_id, s.revision(), control.clone())
        .unwrap()
        .prepare()
        .unwrap();
    control.cancel();
    assert!(matches!(
        s.finish_scene_labels(prepared),
        Err(SessionError::Cancelled)
    ));
    let (_other_dir, mut other, _, _) = fixture();
    let read = review(&s, &frame);
    assert_eq!(other.revision(), s.revision());
    assert!(
        other
            .set_terrain_label_from_review(&read, pin(&ids[1]))
            .is_err()
    );
    let prepared = s
        .snapshot_scene_labels(&frame.art_id, s.revision(), read_control())
        .unwrap()
        .prepare()
        .unwrap();
    overhead(&mut s, &frame);
    assert!(s.finish_scene_labels(prepared).is_err());
    assert!(
        s.set_terrain_label_from_review(&read, pin(&ids[1]))
            .is_err()
    );
}

#[test]
fn missing_view_keeps_text_recoverable_without_using_a_substitute() {
    let (_dir, mut s, frame, ids) = fixture();
    overhead(&mut s, &frame);
    s.set_art_locked(&frame.art_id, true).unwrap();
    assert!(
        s.set_terrain_label(&frame.art_id, pin(&ids[1]), s.revision())
            .is_err()
    );
    s.set_art_locked(&frame.art_id, false).unwrap();
    s.set_terrain_label(&frame.art_id, pin(&ids[1]), s.revision())
        .unwrap();
    let raw = s.project.art_mut(frame.art_id.parse().unwrap()).unwrap();
    let ArtKind::TerrainFrame { view_id, .. } = &mut raw.kind else {
        unreachable!()
    };
    *view_id = carto_core::scene_view::SceneViewId(Uuid::new_v4());
    let mut before = s.project().clone();
    let read = review(&s, &frame);
    assert_eq!(read.report().labels.len(), 1);
    let row = stored(&read);
    assert!(row.problem.is_some() && !row.approved && row.anchor_pt.is_none());
    assert_eq!(row.baseline_pt, Some([145., 55.]));
    assert!(
        s.set_terrain_label_from_review(&read, pin(&ids[0]))
            .is_err()
    );
    assert!(
        s.set_terrain_label_from_review(
            &read,
            TerrainLabelEdit::Detach {
                id: row.id.unwrap()
            }
        )
        .unwrap()
    );
    s.undo().unwrap();
    before.revision += 2;
    assert_eq!(s.project(), &before);
}
