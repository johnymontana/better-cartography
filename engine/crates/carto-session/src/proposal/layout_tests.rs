use super::*;
use crate::{ArtPatch, PagePatch};
use carto_core::art::{ArtId, PageId};

fn fixture() -> (Session, PageId, ArtId, ArtId) {
    let mut s = Session::new("Treatments");
    let page = s
        .add_page(serde_json::from_value(json!({"name":"Front","size_pt":[320,220]})).unwrap())
        .unwrap()
        .id;
    let mut text = |name: &str, y: f64| {
        let spec = serde_json::from_value(json!({
            "name":name,"content":name,"at_pt":[22,y],"font":{"family":"Helvetica","size_pt":18}
        }))
        .unwrap();
        s.add_text(&page.to_string(), spec).unwrap().node.id
    };
    let title = text("Title", 48.);
    let summit = text("Summit", 160.);
    pin(&mut s, summit);
    (s, page, title, summit)
}

fn pin(s: &mut Session, id: ArtId) {
    s.add_constraint(
        serde_json::from_value(json!({
            "kind":"pin_artwork","value":[id],"text":"Keep this label in place.",
            "scope":{"document_id":s.document_id()},"active":true,
            "provenance":{"source":"user_confirmed"},"lifetime":{"kind":"until_revoked"}
        }))
        .unwrap(),
    )
    .unwrap();
}

fn request(s: &Session, id: ArtId) -> ProposalSpec {
    serde_json::from_value(json!({
        "operation_id":"layout","base_revision":s.revision(),
        "title":"Title treatments","rationale":"Larger type with optional blue fill.",
        "steps":[{"operation":"art.text.set","arguments":{"art_id":id,"font":{"size_pt":24}}}],
        "alternative_steps":[
            {"operation":"art.text.set","arguments":{"art_id":id,"font":{"size_pt":30}}},
            {"operation":"art.node.set","arguments":{"art_id":id,"fill":"#194978"}}
        ]
    }))
    .unwrap()
}

fn options() -> ProposalPreviewOptions {
    ProposalPreviewOptions {
        width: 320,
        height: 240,
        extent: None,
    }
}

#[test]
fn live_locator_and_legend_translation_respects_pins_and_page_changes() {
    let _guard = tests::proposal_test_guard();
    let (mut s, page, _, _) = fixture();
    let front = page.to_string();
    let main = s
        .add_frame(
            &front,
            serde_json::from_value(
                json!({"size_pt":[160,100],"center":[0,0],"scale_denominator":250000}),
            )
            .unwrap(),
        )
        .unwrap()
        .node
        .id;
    let locator = s
        .add_locator_frame(&front, Some(&main.to_string()))
        .unwrap()
        .node
        .id;
    let legend = s
        .add_legend(
            &front,
            serde_json::from_value(json!({"frame":main,"at_pt":[80,80]})).unwrap(),
        )
        .unwrap()
        .record
        .node
        .id;
    let placement = |s: &Session, operation: &str| -> ProposalSpec {
        serde_json::from_value(json!({
            "operation_id":operation,"base_revision":s.revision(),
            "title":"Side column","rationale":"Keep both elements clear of the route.",
            "steps":[
                {"operation":"art.node.set","arguments":{"art_id":locator,"transform":[1,0,0,1,200,80]}},
                {"operation":"art.node.set","arguments":{"art_id":legend,"transform":[1,0,0,1,200,155]}}
            ]
        })).unwrap()
    };
    let mut scaled = placement(&s, "scaled");
    scaled.steps[0].arguments["transform"][0] = json!(0.5);
    assert!(s.begin_proposal(scaled).is_err());
    let before = s.project.clone();
    s.begin_proposal(placement(&s, "translate")).unwrap();
    s.preview_proposal("translate", options()).unwrap();
    s.apply_proposal("translate").unwrap();
    assert_eq!(s.project.art(main), before.art(main));
    for id in [legend, locator] {
        let moved = s.project.art(id).unwrap();
        assert_eq!(moved.transform[4], 200.);
        assert_eq!(moved.kind, before.art(id).unwrap().kind);
    }
    s.undo().unwrap();
    assert_eq!(s.project.pages, before.pages);
    s.begin_proposal(placement(&s, "rotate")).unwrap();
    s.set_page(
        &front,
        PagePatch {
            size_pt: Some([220., 320.]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        s.check_proposal("rotate").unwrap().validity,
        ProposalValidity::OutOfDate
    );
    s.cancel_proposal("rotate").unwrap();
    pin(&mut s, legend);
    assert!(s.begin_proposal(placement(&s, "pinned")).is_err());
}

#[test]
fn layout_variants_respect_pins_and_compensate_only_reviewed_values() {
    let _guard = tests::proposal_test_guard();
    let (mut s, page, title, summit) = fixture();
    let before = s.project.clone();
    let mut bad = request(&s, title);
    bad.alternative_steps.as_mut().unwrap()[1].arguments["art_id"] = json!(summit);
    assert!(s.begin_proposal(bad).is_err());
    assert!(s.proposal_slot_empty());
    let proposal = request(&s, title);
    assert!(s.begin_change_set(changeset(&proposal)).is_err());
    let record = s.begin_proposal(proposal).unwrap();
    assert_eq!(record.steps.len(), 1);
    assert_eq!(record.alternative_steps.as_ref().unwrap().len(), 2);
    assert!(s.apply_proposal_variant("layout", Some("B")).is_err());
    {
        let images = s.preview_proposal("layout", options()).unwrap();
        assert!(images.before_png.starts_with(b"\x89PNG"));
        assert_ne!(images.after_png, images.before_png);
        assert_ne!(images.alternative_png.as_ref().unwrap(), &images.after_png);
    }
    assert!(s.apply_proposal("layout").is_err());
    assert_eq!(s.project, before);

    s.set_page(
        &page.to_string(),
        PagePatch {
            name: Some("Manual".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(s.apply_proposal_variant("layout", Some("B")).is_err());
    assert_eq!(
        s.check_proposal("layout").unwrap().validity,
        ProposalValidity::RefreshRequired
    );
    s.retry_proposal(ProposalRetrySpec {
        operation_id: "layout".into(),
        replacement_operation_id: "review".into(),
        base_revision: s.revision(),
        preview: options(),
    })
    .unwrap();
    let base = s.revision();
    assert!(matches!(
        s.apply_proposal_variant("review", Some("B")).unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert!(s.apply_proposal_variant("review", Some("A")).is_err());
    assert_eq!(s.revision(), base + 1);
    assert!(s.commit_change_set("review").is_err());
    assert!(s.revert_change_set("review").is_err());
    let applied = s.project.pages.clone();
    let status = s.check_proposal("review").unwrap();
    assert_eq!(status.record.chosen_variant.as_deref(), Some("B"));
    assert_eq!(status.rows[0].after.as_ref().unwrap()["size_pt"], 30.);
    assert_eq!(status.rows[1].after.as_ref().unwrap(), "#194978");
    assert_eq!(s.project.art(summit), before.art(summit));
    assert_eq!(s.project.page(page).unwrap().name, "Manual");

    // A manual write on this same object must survive colour-only compensation.
    s.set_art(
        &title.to_string(),
        ArtPatch {
            name: Some("Manual title".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let key = ProposalRowRevertSpec {
        operation_id: "revert-colour".into(),
        proposal_operation_id: "review".into(),
        row_id: 1,
        expected_revision: s.revision(),
    };
    assert!(matches!(
        s.revert_proposal_row(key.clone()).unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(
        s.project.art(title).unwrap().appearance,
        before.art(title).unwrap().appearance
    );
    assert_eq!(s.project.art(title).unwrap().name, "Manual title");
    assert_eq!(s.project.art(title).unwrap().kind, applied[0].items[0].kind);
    assert!(matches!(
        s.revert_proposal_row(key).unwrap(),
        ChangeSetOutcome::AlreadyCommitted(_)
    ));
    s.undo().unwrap();
    assert_eq!(s.project.art(title).unwrap().name, "Manual title");
    s.undo().unwrap();
    assert_eq!(s.project.pages, applied);
    s.undo().unwrap();
    assert_eq!(s.project.page(page).unwrap().name, "Manual");
    assert_eq!(s.project.art(title), before.art(title));
    s.redo().unwrap();
    assert_eq!(s.project.pages, applied);
}

#[test]
fn stopping_a_registered_page_read_keeps_the_title_and_allows_fresh_comparison() {
    let _guard = tests::proposal_test_guard();
    let (mut s, _, title, _) = fixture();
    let revision = s.revision();
    s.begin_proposal(request(&s, title)).unwrap();
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let crate::PreparedInvocation::ProposalPreview(read) = s.prepare_agent_invocation(
        &run,
        crate::InvokeRequest::new(
            "agent.proposal.preview",
            json!({"operation_id":"layout","width":320,"height":240}),
        ),
    ) else {
        panic!("off-lock page read")
    };
    // Stop only after the engine registered the cancellation lease.
    run.stop();
    assert!(read.run().is_err());
    assert_eq!(s.revision(), revision);
    let next = s.preview_proposal("layout", options()).unwrap();
    assert!(next.alternative_png.is_some());
    assert_eq!(s.revision(), revision);
    s.apply_proposal_variant("layout", Some("B")).unwrap();
    assert_eq!(s.revision(), revision + 1);
}

#[test]
fn layout_proposal_checks_scope_locks_new_pins_and_same_value_rewrites() {
    let _guard = tests::proposal_test_guard();
    let (mut s, page, title, _) = fixture();
    let control = s
        .begin_agent_run_scoped(
            &s.document_id().to_string(),
            Some(vec!["agent.proposal.begin".into(), "art.text.set".into()]),
            false,
        )
        .unwrap();
    let result = s.invoke_agent_controlled(
        &control,
        crate::InvokeRequest::new(
            "agent.proposal.begin",
            serde_json::to_value(request(&s, title)).unwrap(),
        ),
    );
    assert!(matches!(result, Outcome::Unavailable { .. }));
    control.stop();
    assert!(s.proposal_slot_empty());
    s.set_art_locked(&title.to_string(), true).unwrap();
    assert!(s.begin_proposal(request(&s, title)).is_err());
    s.set_art_locked(&title.to_string(), false).unwrap();
    let mut spec = request(&s, title);
    spec.steps.push(ChangeStep {
        operation: "page.setup.set".into(),
        arguments: json!({"page_id":page,"patch":{"bleed_pt":3}}),
    });
    s.begin_proposal(spec).unwrap();
    drop(s.preview_proposal("layout", options()).unwrap());
    pin(&mut s, title);
    assert!(s.apply_proposal_variant("layout", Some("A")).is_err());
    s.cancel_proposal("layout").unwrap();

    let (mut s, _, title, _) = fixture();
    s.begin_proposal(request(&s, title)).unwrap();
    drop(s.preview_proposal("layout", options()).unwrap());
    s.apply_proposal_variant("layout", Some("B")).unwrap();
    for color in ["#aa0033", "#194978"] {
        s.set_art(
            &title.to_string(),
            serde_json::from_value(json!({"fill":color})).unwrap(),
        )
        .unwrap();
    }
    let rows = s.check_proposal("layout").unwrap().rows;
    assert_eq!(rows[1].revert_state, ProposalRowRevertState::Conflict);
    assert_eq!(rows[0].revert_state, ProposalRowRevertState::Available);
}

#[test]
fn registered_detail_uses_reviewed_scene_and_union_of_trim_boxes() {
    let _guard = tests::proposal_test_guard();
    let (mut s, page, title, _) = fixture();
    let mut spec = request(&s, title);
    spec.alternative_steps = Some(vec![ChangeStep {
        operation: "page.setup.set".into(),
        arguments: json!({"page_id": page, "patch":{"size_pt":[420,200]}}),
    }]);
    s.begin_proposal(spec).unwrap();
    s.preview_proposal("layout", options()).unwrap();
    let owner = s.agent_document_control().incarnation_id().to_string();
    let control = carto_terrain::TerrainReadControl::new(128 << 20).unwrap();
    let capture = |variant| {
        s.capture_page_detail(&owner, s.revision(), "layout", &page.to_string(), variant)
            .unwrap()
    };
    let a = capture("A");
    let b = capture("B");
    assert_eq!(a.bounds, [420., 220.]);
    assert_eq!(a.generation, b.generation);
    assert_eq!(b.bounds, a.bounds);
    let rect = [360, 30, 10, 10];
    assert_eq!(
        a.render(rect, 1., &control).unwrap(),
        [71, 71, 71, 255].repeat(100)
    );
    assert_eq!(b.render(rect, 1., &control).unwrap(), [255; 400]);
    let png = capture("Original")
        .render_png([0, 0, 300, 100], 2., &control)
        .unwrap();
    assert_eq!(&png[16..24], &[0, 0, 1, 44, 0, 0, 0, 100]);
}
