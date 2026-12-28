use super::*;
use crate::Outcome;
use std::{path::Path, process::Command};

fn fixture() -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("broken.bcarto");
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/preflight/fixture.py");
    assert!(
        Command::new("python3")
            .arg(script)
            .arg(&package)
            .status()
            .unwrap()
            .success()
    );
    (dir, Session::open_package(&package).unwrap())
}

fn request() -> PreflightRequest {
    PreflightRequest {
        profile: PreflightProfile::Pdfx4,
        effect_dpi: None,
        include_bleed: false,
        scope: PreflightScope::Document,
        output_intent: Some("asset:test-rgb-press.icc".into()),
    }
}

fn keys(report: &PreflightReport) -> Vec<(FindingCode, FindingTarget)> {
    report.findings.iter().map(|f| (f.code, f.target)).collect()
}

#[test]
fn preflight_fixture_reports_seven_targets_and_undoable_remedies() {
    let (_dir, mut s) = fixture();
    let req = request();
    let report = s.preflight_run(&req).unwrap();
    let page = &s.project.pages[0];
    assert_eq!(report.findings.len(), 7, "{:#?}", report.findings);
    for (i, code) in [
        FindingCode::Bleed,
        FindingCode::Font,
        FindingCode::Text,
        FindingCode::Image,
        FindingCode::Color,
        FindingCode::Asset,
        FindingCode::Attribution,
    ]
    .iter()
    .enumerate()
    {
        let finding = report.findings.iter().find(|f| f.code == *code).unwrap();
        let target = if i == 0 {
            FindingTarget::Page { page_id: page.id }
        } else {
            FindingTarget::Artwork {
                page_id: page.id,
                art_id: page.items[i].id,
            }
        };
        assert_eq!(finding.target, target);
        if *code == FindingCode::Image {
            assert_eq!(finding.evidence["effective_ppi"], json!([72.0, 72.0]));
        }
        assert_eq!(
            finding.remedies.len(),
            usize::from(!matches!(code, FindingCode::Image | FindingCode::Asset))
        );
    }
    for original in &report.findings {
        let before = s.preflight_run(&req).unwrap();
        let current = before
            .findings
            .iter()
            .find(|f| f.code == original.code)
            .unwrap();
        let Some(call) = current.remedies.first() else {
            continue;
        };
        assert_eq!(call.expected_revision, Some(before.revision));
        let done = s.invoke(call.clone());
        assert!(matches!(done, Outcome::Success { .. }), "{done:?}");
        let after = s.preflight_run(&req).unwrap();
        let mut expected = keys(&before);
        expected.retain(|(code, _)| *code != original.code);
        assert_eq!(keys(&after), expected, "{:?}", original.code);
        s.undo().unwrap().unwrap();
        assert_eq!(keys(&s.preflight_run(&req).unwrap()), keys(&before));
    }
    let reply = s.invoke(InvokeRequest::new(
        "page.preflight.run",
        json!({"profile":"pdfx4","output_intent":"asset:test-rgb-press.icc"}),
    ));
    let Outcome::Success { result, .. } = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(
        result,
        serde_json::to_value(s.preflight_run(&req).unwrap()).unwrap()
    );
}

#[test]
fn preflight_snapshot_and_warning_acceptance_are_revision_bound() {
    let (_, mut s) = fixture();
    let req = request();
    let snapshot = s.preflight_snapshot();
    let mut report = s.preflight_run(&req).unwrap();
    let image = report
        .findings
        .iter()
        .find(|f| f.code == FindingCode::Image)
        .unwrap()
        .clone();
    report
        .accept_warning(s.document_id(), s.revision(), image.code, image.target)
        .unwrap();
    report
        .accept_warning(s.document_id(), s.revision(), image.code, image.target)
        .unwrap();
    assert_eq!(report.accepted_warnings.len(), 1);
    let receipt = &report.accepted_warnings[0];
    assert_eq!(
        (
            receipt.document_id,
            receipt.revision,
            receipt.code,
            receipt.target
        ),
        (s.document_id(), s.revision(), image.code, image.target)
    );
    let asset = report
        .findings
        .iter()
        .find(|f| f.code == FindingCode::Asset)
        .unwrap()
        .clone();
    assert!(
        report
            .accept_warning(s.document_id(), s.revision(), asset.code, asset.target)
            .is_err()
    );
    let font = report
        .findings
        .iter()
        .find(|f| f.code == FindingCode::Font)
        .unwrap()
        .clone();
    assert!(matches!(
        s.invoke(font.remedies[0].clone()),
        Outcome::Success { .. }
    ));
    assert!(!report.is_current(s.document_id(), s.revision()));
    assert!(matches!(
        report.accept_warning(s.document_id(), s.revision(), image.code, image.target),
        Err(SessionError::StaleRevision { .. })
    ));
    let captured = snapshot.run(&req).unwrap();
    assert_eq!(keys(&captured), keys(&report));
    assert_eq!(captured.revision, report.revision);
    assert!(matches!(
        s.invoke(font.remedies[0].clone()),
        Outcome::StaleRevision { .. }
    ));
    let missing = PreflightRequest {
        scope: PreflightScope::Page {
            page_id: PageId::new(),
        },
        ..req
    };
    assert!(matches!(
        s.preflight_run(&missing),
        Err(SessionError::PageNotFound(_))
    ));
}

#[test]
fn preflight_uses_visible_scope_live_hashes_and_preserves_source_restrictions() {
    let (dir, s) = fixture();
    let req = request();
    let mut verso = req.clone();
    verso.scope = PreflightScope::Page {
        page_id: s.project.pages[1].id,
    };
    assert!(s.preflight_run(&verso).unwrap().findings.is_empty());

    let package = dir.path().join("broken.bcarto");
    std::fs::write(package.join("assets/gradient.png"), b"replaced contents").unwrap();
    let mut replaced = Session::open_package(&package).unwrap();
    replaced.project.pages[0].items[1].locked = true;
    replaced.project.pages[0].items[2].visible = false;
    let changed = replaced.preflight_run(&req).unwrap();
    assert!(
        changed
            .findings
            .iter()
            .any(|f| f.code == FindingCode::Asset && f.evidence["reason"] == "hash_mismatch")
    );
    assert!(
        !changed
            .findings
            .iter()
            .any(|f| matches!(f.code, FindingCode::Text | FindingCode::Image))
    );
    assert!(
        changed
            .findings
            .iter()
            .find(|f| f.code == FindingCode::Font)
            .unwrap()
            .remedies
            .is_empty()
    );

    let (mut credit_s, dir, page, _) = crate::art::attribution_tests::session();
    crate::art::attribution_tests::catalog_layer(
        &mut credit_s,
        dir.path(),
        "Test layer",
        "overture.transportation",
    );
    let block = credit_s
        .add_attribution(&page, crate::art::attribution_tests::spec())
        .unwrap();
    let report = credit_s.preflight_run(&req).unwrap();
    let finding = report
        .findings
        .iter()
        .find(|f| {
            f.target
                == FindingTarget::Artwork {
                    page_id: block.page_id,
                    art_id: block.node.id,
                }
                && f.code == FindingCode::Attribution
        })
        .unwrap();
    assert_eq!(finding.severity, FindingSeverity::Error);
}

#[test]
fn preflight_checks_the_drawn_fonts_and_spot_inks_of_styled_ranges() {
    let (_dir, mut s) = fixture();
    let title = s.project.pages[0].items[1].id;
    s.text_set_range(
        &title.to_string(),
        Some([0, 4]),
        serde_json::from_value(json!({
            "font":"Imaginary Lookout Serif",
            "fill":{"model":"spot","name":"Range Ink","tint":100.0,"alternate":"#001489"}
        }))
        .unwrap(),
    )
    .unwrap();
    let report = s.preflight_run(&request()).unwrap();
    let target = FindingTarget::Artwork {
        page_id: s.project.pages[0].id,
        art_id: title,
    };
    let font = report
        .findings
        .iter()
        .find(|f| f.target == target && f.code == FindingCode::Font)
        .unwrap();
    assert!(
        font.evidence["font_uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["requested"] == "Imaginary Lookout Serif")
    );
    assert!(font.remedies.is_empty());
    let colour = report
        .findings
        .iter()
        .find(|f| f.target == target && f.code == FindingCode::Color)
        .unwrap();
    assert_eq!(colour.evidence["inks"][0]["name"], "Range Ink");
    assert!(colour.remedies.is_empty());
}

#[test]
fn preflight_checks_spot_paints_emitted_by_the_frame_grid() {
    use carto_core::art::{Appearance, FrameGrid, GridInterval, Paint, Stroke};
    use carto_core::color::ColorValue;
    let (dir, mut session) = fixture();
    let id = session.project.pages[1].id;
    let spec = serde_json::from_value(json!({
        "name":"Graticule","at_pt":[20.0,25.0],"size_pt":[300.0,200.0],
        "center":[0.0,0.0],"scale_denominator":10000000.0
    }))
    .unwrap();
    let frame = session.add_frame(&id.to_string(), spec).unwrap().node.id;
    let mut grid = FrameGrid::graticule(GridInterval::Auto);
    let ink = ColorValue::spot("Grid Ink", 100.0, ColorValue::rgb(carto_core::Color::BLACK));
    grid.style = Appearance::none().with_stroke(Some(Stroke::new(Paint::from_value(ink), 0.5)));
    session
        .set_frame_grids(&frame.to_string(), vec![grid])
        .unwrap();
    let mut req = request();
    req.scope = PreflightScope::Page { page_id: id };
    let report = session.preflight_snapshot().run(&req).unwrap();
    let target = FindingTarget::Artwork {
        page_id: id,
        art_id: frame,
    };
    let f = report
        .findings
        .iter()
        .find(|f| f.code == FindingCode::Color && f.target == target)
        .unwrap();
    assert_eq!(f.severity, FindingSeverity::Error);
    assert_eq!(f.evidence["inks"][0]["name"], "Grid Ink");
    assert!(f.remedies.is_empty());
    drop(dir);
}

#[test]
fn preflight_does_not_certify_a_credit_clipped_by_a_rounded_corner() {
    let (_dir, mut s) = fixture();
    let page = &mut s.project.pages[0];
    let mut credit = page.items.pop().unwrap();
    credit.transform[4] = 1.0;
    credit.transform[5] = 4.0;
    let ArtKind::Attribution {
        text_style,
        credits,
        ..
    } = &mut credit.kind
    else {
        panic!("credit")
    };
    text_style.font.size_pt = 2.0;
    *credits = vec!["C".into()];
    let target = FindingTarget::Artwork {
        page_id: page.id,
        art_id: credit.id,
    };
    let clip = ArtNode::new(
        "Rounded clip",
        ArtKind::Rect {
            w: 100.0,
            h: 100.0,
            corner: 45.0,
        },
    );
    let clip_id = clip.id;
    page.items.push(ArtNode::new(
        "Clipped credits",
        ArtKind::Group {
            children: vec![clip, credit],
            clip: Some(clip_id),
            mask: None,
        },
    ));
    let report = s.preflight_run(&request()).unwrap();
    let note = report
        .findings
        .iter()
        .find(|f| f.code == FindingCode::Attribution && f.target == target)
        .unwrap();
    assert_eq!(note.evidence["ink_box_fully_visible"], false);
}

#[test]
fn preflight_checks_every_gradient_stop_and_the_actual_pattern_tile_at_trim() {
    use carto_core::art::{Appearance, Paint};
    let (_dir, mut s) = fixture();
    s.project.pages[0].items.truncate(1);
    let rect = s.project.pages[0].items[0].id;
    let clear_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red" opacity="0"/></svg>"#;
    s.assets.insert("clear.svg", clear_svg.to_vec()).unwrap();
    let gradient = |last| json!({"type":"gradient","shape":"linear","units":"object","start":[0,0],"end":[0,1],"stops":[{"offset":0,"color":"#00000000"},{"offset":1,"color": last}]});
    let pattern = |asset| json!({"type":"pattern","asset":asset,"scale":0.5,"origin_pt":[0,0],"rotation_deg":15});
    for (paint, enabled, opacity, visible) in [
        (gradient("#991100"), true, 1., true),
        (gradient("#99110000"), true, 1., false),
        (gradient("#991100"), false, 1., false),
        (pattern("gradient.png"), true, 1., true),
        (pattern("gradient.png"), true, 0., false),
        (pattern("clear.svg"), true, 1., false),
    ] {
        let mut slot = s.project.art(rect).unwrap().appearance.slots()[0].clone();
        slot.paint = serde_json::from_value::<Paint>(paint.clone()).unwrap();
        slot.enabled = enabled;
        slot.opacity = opacity;
        s.project.art_mut(rect).unwrap().appearance = Appearance::from_slots(vec![slot]);
        let report = s.preflight_run(&request()).unwrap();
        assert_eq!(
            report
                .findings
                .iter()
                .any(|f| f.code == FindingCode::Bleed && f.evidence["art_id"] == json!(rect)),
            visible,
            "{paint}, enabled {enabled}, opacity {opacity}"
        );
    }
}

#[test]
fn detailed_stroke_ink_at_the_trim_matches_the_printed_outline_and_endpoints() {
    let (_dir, mut session) = fixture();
    let page = &mut session.project.pages[0];
    page.bleed_pt = 0.;
    let mut rect = ArtNode::new(
        "Inside stroke",
        ArtKind::Rect {
            w: 20.,
            h: 20.,
            corner: 0.,
        },
    );
    rect.transform[4] = 1.;
    rect.transform[5] = 12.;
    let ink = |kind| {
        serde_json::from_value(json!({"slots":[{
            "id":"00000000-0000-4000-8000-000000000010", "kind":kind,
            "paint":{"type":"solid","color":"#113399"},
            "opacity":1.,"blend":"normal","enabled":true
        }]}))
        .unwrap()
    };
    rect.appearance = ink(json!({"type":"stroke","width_pt":4.,"align":"inside"}));
    page.items = vec![rect];
    let request = request();
    let bleed = |session: &Session| {
        session
            .preflight_run(&request)
            .unwrap()
            .findings
            .into_iter()
            .any(|f| f.code == FindingCode::Bleed)
    };
    assert!(!bleed(&session), "all ink is at least 1 pt inside the trim");

    // A zero-width centerline can still draw its explicitly sized arrow tip.
    let mut ray = ArtNode::new(
        "Marker at trim",
        ArtKind::Path {
            subpaths: carto_core::art::path::parse_svg_d("M4 20 L24 20").unwrap(),
            fill_rule: carto_core::art::FillRule::Nonzero,
        },
    );
    ray.appearance = ink(json!({"type":"stroke","width_pt":0.,
        "markers":{"start":{"shape":"triangle","size_pt":12.}}}));
    assert!(ray.page_bounds()[0] < 0.);
    session.project.pages[0].items = vec![ray];
    assert!(bleed(&session), "the visible arrow crosses the trim");
}

#[test]
fn page_review_reports_the_clipped_label_and_ignores_editor_hiding() {
    use carto_core::display_list::{
        Group, LabelDecision, LabelDiagnostics, LabelReason, LabelState,
    };
    let (_dir, s) = fixture();
    let mut report = s.preflight_run(&request()).unwrap();
    let page_id = s.project.pages[0].id;
    let frame = ArtId::new();
    let layer_id = carto_core::LayerId::new();
    let decision = |feature_id, state, reason| LabelDecision {
        id: format!("town:{feature_id}"),
        layer_id,
        feature_id,
        rule: 0,
        symbol: 0,
        text: "Town".into(),
        state,
        reason,
        overridden: state == LabelState::Hidden,
        placed: 0,
        candidates: 0,
        other_label: None,
        obstacle: None,
        obstacle_layer: None,
        obstacle_box: None,
    };
    let group = Group {
        id: Some(format!("frame-{frame}")),
        label_diagnostics: Some(
            LabelDiagnostics {
                total: 2,
                hidden: 1,
                clipped: 1,
                decisions: vec![
                    decision(1, LabelState::Hidden, LabelReason::HiddenByEditor),
                    decision(3, LabelState::Clipped, LabelReason::OutsideViewport),
                ],
                ..Default::default()
            }
            .into(),
        ),
        ..Default::default()
    };
    inspect_map_labels(&group, page_id, None, &mut report);
    let last = report.findings.last().unwrap();
    assert_eq!(last.code, FindingCode::Label);
    assert_eq!(
        last.target,
        FindingTarget::Artwork {
            page_id,
            art_id: frame
        }
    );
    assert_eq!(last.evidence["clipped"], 1);
    assert_eq!(last.evidence["examples"].as_array().unwrap().len(), 1);
    assert_eq!(last.evidence["examples"][0]["id"], "town:3");
}
