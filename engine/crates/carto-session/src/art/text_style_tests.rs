//! The acceptance of #867: two titles in "Heading", one with a local size;
//! editing the style reflows the other and keeps the override, as one undo
//! step that survives a save and a reopen; a range across a combining mark
//! is refused and changes nothing.

use super::*;
use crate::{PageSize, PageSpec, TextPatch, TextSpec};
use carto_core::art::FontSpec;
use carto_core::command::ChangeFacet;

fn session() -> (Session, String) {
    let mut s = Session::new("Styles");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.take_change_events();
    (s, page)
}

fn title(s: &mut Session, page: &str, content: &str, y: f64) -> String {
    s.add_text(
        page,
        TextSpec {
            name: None,
            at_pt: [60.0, y],
            content: content.into(),
            font: FontSpec::new("Helvetica", 24.0),
            align: None,
            tracking_pt: None,
            fill: None,
            index: None,
            frame: None,
        },
    )
    .unwrap()
    .node
    .id
    .to_string()
}

fn heading(size: f64) -> TextStyleSpec {
    TextStyleSpec {
        name: "Heading".into(),
        size_pt: Some(size),
        ..TextStyleSpec::default()
    }
}

fn size(s: &Session, art: &str) -> f64 {
    let ArtKind::Text { font, .. } = s.text_get(art).unwrap().record.node.kind else {
        unreachable!()
    };
    font.size_pt
}

fn width(s: &Session, art: &str) -> f64 {
    let b = s.text_layout(art).unwrap().page_bounds_pt.unwrap();
    b[2] - b[0]
}

fn state(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn path_of<T: std::fmt::Debug>(r: Result<T, SessionError>) -> String {
    match r {
        Err(SessionError::Validation(p)) => p[0].path.clone(),
        other => panic!("expected a validation error, not {other:?}"),
    }
}

/// Two titles in "Heading" (36 pt), the second set to 48 pt by hand.
fn styled() -> (Session, String, String, String) {
    let (mut s, page) = session();
    let a = title(&mut s, &page, "Larkspur Range", 120.0);
    let b = title(&mut s, &page, "Pinnacle Peak", 240.0);
    let style = s
        .text_style_add(heading(36.0))
        .unwrap()
        .style
        .id
        .to_string();
    assert!(s.text_apply_style(&a, Some("Heading"), None).unwrap());
    assert!(s.text_apply_style(&b, Some(&style), None).unwrap());
    assert_eq!((size(&s, &a), size(&s, &b)), (36.0, 36.0));
    assert!(
        s.set_text(
            &b,
            TextPatch {
                font: Some(FontPatch {
                    size_pt: Some(48.0),
                    ..FontPatch::default()
                }),
                ..TextPatch::default()
            },
        )
        .unwrap()
    );
    let record = s.text_get(&b).unwrap();
    assert_eq!(record.overrides, [TextProp::SizePt]);
    assert_eq!(record.paragraph_style.as_ref().unwrap().name, "Heading");
    (s, a, b, style)
}

#[test]
fn editing_heading_reflows_both_titles_and_keeps_the_local_override() {
    let (mut s, a, b, style) = styled();
    let helvetica = !s.text_layout(&a).unwrap().substituted;
    let (wa, wb) = (width(&s, &a), width(&s, &b));
    let before = state(&s);
    let revision = s.revision();
    s.take_change_events();
    let update = TextStyleUpdate {
        size_pt: Some(Some(60.0)),
        ..TextStyleUpdate::default()
    };
    assert!(s.text_style_set("heading", update.clone()).unwrap());
    assert_eq!(s.revision(), revision + 1, "one step");
    assert_eq!(s.undo_label(), Some("Edit text style “Heading”"));
    assert_eq!(size(&s, &a), 60.0, "reflowed");
    assert_eq!(size(&s, &b), 48.0, "the override holds");
    assert_eq!(s.text_get(&b).unwrap().overrides, [TextProp::SizePt]);
    let layout = s.text_layout(&a).unwrap();
    assert_eq!(layout.line_count, 1);
    if helvetica {
        assert!(width(&s, &a) > wa * 1.5, "{} {wa}", width(&s, &a));
        assert!((width(&s, &b) - wb).abs() < 1e-6);
    }
    let events = s.take_change_events();
    assert!(
        events
            .iter()
            .any(|e| e.document.contains(&ChangeFacet::Page))
    );
    // The same values again change nothing.
    assert!(!s.text_style_set(&style, update).unwrap());
    let after = state(&s);
    s.undo().unwrap();
    assert_eq!(state(&s), before, "one undo step");
    assert_eq!(size(&s, &a), 36.0);
    s.redo().unwrap();
    assert_eq!(state(&s), after);

    // Saved and reopened: the style, the links and the override are kept.
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("styles.bcarto");
    s.save_package(&package).unwrap();
    let raw = std::fs::read_to_string(package.join("project.json")).unwrap();
    assert!(raw.contains("\"text_styles\"") && raw.contains("\"paragraph_style\""));
    let mut reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.text_style_list(), s.text_style_list());
    assert_eq!(reopened.text_get(&b).unwrap(), s.text_get(&b).unwrap());
    // Reset the override: the style's size applies again.
    assert!(
        reopened
            .text_reset_override(&b, TextProp::SizePt, None)
            .unwrap()
    );
    assert_eq!(size(&reopened, &b), 60.0);
    assert!(reopened.text_get(&b).unwrap().overrides.is_empty());
    assert!(
        !reopened
            .text_reset_override(&b, TextProp::SizePt, None)
            .unwrap()
    );
    reopened.undo().unwrap();
    assert_eq!(size(&reopened, &b), 48.0);
}

#[test]
fn removing_a_style_is_one_step_that_keeps_the_values_and_undo_relinks() {
    let (mut s, a, b, style) = styled();
    let list = s.text_style_list();
    assert_eq!((list[0].text_count, list[0].run_count), (2, 0));
    assert_eq!(list[0].resolved.char.size_pt, Some(36.0));
    let before = state(&s);
    let revision = s.revision();
    s.text_style_remove(&style).unwrap();
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Remove text style “Heading”"));
    assert!(s.text_style_list().is_empty());
    for (art, want) in [(&a, 36.0), (&b, 48.0)] {
        let record = s.text_get(art).unwrap();
        assert!(record.paragraph_style.is_none() && record.overrides.is_empty());
        assert_eq!(size(&s, art), want, "kept its value");
    }
    s.undo().unwrap();
    assert_eq!(state(&s), before, "relinked");
    // A missing style is refused at its argument.
    assert_eq!(path_of(s.text_style_remove("Nope")), "/style_id");
    assert_eq!(
        path_of(s.text_apply_style(&a, Some("Nope"), None)),
        "/style_id"
    );
}

#[test]
fn styles_refuse_cycles_duplicates_and_paragraph_values_on_character_styles() {
    let (mut s, _, _, style) = styled();
    let before = state(&s);
    let sub = s
        .text_style_add(TextStyleSpec {
            name: "Subheading".into(),
            based_on: Some("Heading".into()),
            weight: Some(700),
            ..TextStyleSpec::default()
        })
        .unwrap();
    assert_eq!(sub.resolved.char.size_pt, Some(36.0), "from its parent");
    let after_sub = state(&s);
    // A loop, a duplicate name, a bad value, a character style's leading.
    let looped = TextStyleUpdate {
        based_on: Some(Some("Subheading".into())),
        ..TextStyleUpdate::default()
    };
    assert_eq!(path_of(s.text_style_set(&style, looped)), "/based_on");
    assert_eq!(path_of(s.text_style_add(heading(12.0))), "/name");
    assert_eq!(
        path_of(s.text_style_add(TextStyleSpec {
            name: "Huge".into(),
            size_pt: Some(-1.0),
            ..TextStyleSpec::default()
        })),
        "/size_pt"
    );
    assert_eq!(
        path_of(s.text_style_add(TextStyleSpec {
            name: "Emphasis".into(),
            kind: Some(TextStyleKind::Character),
            leading_pt: Some(12.0),
            ..TextStyleSpec::default()
        })),
        "/leading_pt"
    );
    // Heading cannot go while Subheading is based on it.
    assert_eq!(path_of(s.text_style_remove("Heading")), "/style_id");
    assert_eq!(state(&s), after_sub, "nothing changed");
    s.undo().unwrap();
    assert_eq!(state(&s), before);
}

#[test]
fn a_range_across_a_combining_mark_is_refused_and_changes_nothing() {
    let (mut s, page) = session();
    let art = title(&mut s, &page, "e\u{301}tude", 120.0);
    let before = state(&s);
    let italic = TextStyleProps {
        italic: Some(true),
        ..TextStyleProps::default()
    };
    let refusal = s.text_set_range(&art, Some([0, 1]), italic.clone());
    let Err(SessionError::Validation(p)) = refusal else {
        panic!("{refusal:?}")
    };
    assert_eq!(p[0].path, "/range");
    assert!(p[0].message.contains("use 0 or 3"), "{}", p[0].message);
    assert_eq!(state(&s), before, "not rounded");
    // Stale or out-of-range ranges are refused too.
    for range in [[0, 99], [4, 4], [5, 2]] {
        assert_eq!(
            path_of(s.text_set_range(&art, Some(range), italic.clone())),
            "/range"
        );
    }
    assert_eq!(state(&s), before);
    // On the boundary it is one step, and the run reports its text.
    assert!(
        s.text_set_range(&art, Some([0, 3]), italic.clone())
            .unwrap()
    );
    let record = s.text_get(&art).unwrap();
    assert_eq!(record.runs.len(), 1);
    assert_eq!(record.runs[0].text, "e\u{301}");
    assert_eq!(record.runs[0].run.props.italic, Some(true));
    // A paragraph value with a range is refused at its field.
    assert_eq!(
        path_of(s.text_set_range(
            &art,
            Some([0, 3]),
            TextStyleProps {
                leading_pt: Some(30.0),
                ..TextStyleProps::default()
            }
        )),
        "/leading_pt"
    );
    // A content edit that would cut the run is refused at /content.
    assert_eq!(
        path_of(s.set_text(
            &art,
            TextPatch {
                content: Some("etude".into()),
                ..TextPatch::default()
            }
        )),
        "/content"
    );
    // art.node.set does not take the style fields.
    assert_eq!(
        path_of(s.set_art(
            &art,
            ArtPatch {
                runs: Some(Vec::new()),
                ..ArtPatch::default()
            }
        )),
        "/runs"
    );
}

#[test]
fn character_styles_apply_to_ranges_and_keep_their_run_overrides() {
    let (mut s, page) = session();
    let art = title(&mut s, &page, "Larkspur Range", 120.0);
    s.text_style_add(TextStyleSpec {
        name: "Emphasis".into(),
        kind: Some(TextStyleKind::Character),
        italic: Some(true),
        fill: Some(PaintRef::from(carto_core::Color::rgb(0xcc, 0, 0))),
        ..TextStyleSpec::default()
    })
    .unwrap();
    // A paragraph style takes no range.
    s.text_style_add(heading(36.0)).unwrap();
    assert_eq!(
        path_of(s.text_apply_style(&art, Some("Heading"), Some([0, 8]))),
        "/range"
    );
    assert!(
        s.text_apply_style(&art, Some("Emphasis"), Some([9, 14]))
            .unwrap()
    );
    let run = &s.text_get(&art).unwrap().runs[0];
    assert_eq!(run.char_style_name.as_deref(), Some("Emphasis"));
    assert_eq!(run.run.props.italic, Some(true));
    // A local size on the run is an override the style keeps.
    assert!(
        s.text_set_range(
            &art,
            Some([9, 14]),
            TextStyleProps {
                size_pt: Some(30.0),
                ..TextStyleProps::default()
            }
        )
        .unwrap()
    );
    s.text_style_set(
        "Emphasis",
        TextStyleUpdate {
            weight: Some(Some(700)),
            size_pt: Some(Some(12.0)),
            ..TextStyleUpdate::default()
        },
    )
    .unwrap();
    let run = s.text_get(&art).unwrap().runs[0].run.clone();
    assert_eq!(
        (run.props.weight, run.props.size_pt),
        (Some(700), Some(30.0))
    );
    assert_eq!(run.overrides, [TextProp::SizePt]);
    // Reset it on the range: the style's size again.
    assert!(
        s.text_reset_override(&art, TextProp::SizePt, Some([9, 14]))
            .unwrap()
    );
    let run = s.text_get(&art).unwrap().runs[0].run.clone();
    assert_eq!(run.props.size_pt, Some(12.0));
    assert!(run.overrides.is_empty());
    // Unlinking the range keeps its values.
    assert!(s.text_apply_style(&art, None, Some([9, 14])).unwrap());
    let run = s.text_get(&art).unwrap().runs[0].run.clone();
    assert_eq!((run.char_style, run.props.italic), (None, Some(true)));
    // The layout draws the styled pieces.
    let layout = s.text_layout(&art).unwrap();
    assert_eq!(layout.line_count, 1);
    assert!(layout.page_bounds_pt.is_some());
}

/// D-4: styled text's pieces go through the PDF writer's glyph runs, so
/// the PDF's text copies out as the content, styled run included.
#[test]
fn a_styled_title_exports_to_pdf_whose_text_copies_out() {
    let test = "a_styled_title_exports_to_pdf_whose_text_copies_out";
    if std::process::Command::new("pdftotext")
        .arg("-v")
        .output()
        .is_err()
    {
        eprintln!("skipped {test}: no pdftotext");
        return;
    }
    let (mut s, page) = session();
    let art = title(&mut s, &page, "Larkspur Range", 120.0);
    if s.text_layout(&art).unwrap().substituted {
        eprintln!("skipped {test}: Helvetica is not installed");
        return;
    }
    s.text_style_add(TextStyleSpec {
        name: "Emphasis".into(),
        kind: Some(TextStyleKind::Character),
        italic: Some(true),
        size_pt: Some(30.0),
        fill: Some(PaintRef::from(carto_core::Color::rgb(0xcc, 0x33, 0x33))),
        ..TextStyleSpec::default()
    })
    .unwrap();
    s.text_apply_style(&art, Some("Emphasis"), Some([9, 14]))
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("styled.pdf");
    let options = crate::PageExportOptions {
        format: crate::PageExportFormat::Pdf,
        ..crate::PageExportOptions::default()
    };
    s.export_page(
        &page,
        &pdf,
        &options,
        crate::JobRequest::default(),
        &mut |_| true,
    )
    .unwrap();
    let out = std::process::Command::new("pdftotext")
        .arg(&pdf)
        .arg("-")
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.trim(), "Larkspur Range", "{text}");
}

#[test]
fn typography_selection_keeps_local_overrides_and_legacy_apply_replaces_them() {
    let (mut s, page) = session();
    let art = title(&mut s, &page, "Nord Pe\u{301}aks", 72.0);
    let end = "Nord Pe\u{301}aks".len();
    let peaks = [5, end];
    let props = TextStyleProps {
        size_pt: Some(60.0),
        italic: Some(true),
        ..Default::default()
    };
    s.text_set_range(&art, Some(peaks), props).unwrap();
    let inspect = |s: &Session, range| s.text_get_range(&art, range).unwrap().selection.unwrap();
    assert_eq!(
        inspect(&s, None).mixed,
        [TextProp::SizePt, TextProp::Italic]
    );
    assert_eq!(inspect(&s, Some([6, 6])).range, [6, 9]);
    assert_eq!(inspect(&s, Some([end, end])).range, [end - 1, end]);
    assert!(s.text_get_range(&art, Some([7, 7])).is_err());
    assert!(s.text_get_range(&art, Some([1, 7])).is_err());
    s.text_style_add(TextStyleSpec {
        kind: Some(TextStyleKind::Character),
        weight: Some(600),
        ..heading(52.0)
    })
    .unwrap();
    s.text_apply_style_with_overrides(&art, Some("Heading"), Some(peaks), true)
        .unwrap();
    let selected = inspect(&s, Some(peaks));
    assert_eq!(selected.common.size_pt, Some(60.0));
    assert_eq!(selected.common.weight, Some(600));
    assert_eq!(selected.overrides, [TextProp::SizePt, TextProp::Italic]);
    assert!(
        s.text_reset_override(&art, TextProp::SizePt, Some(peaks))
            .unwrap()
    );
    let selected = inspect(&s, Some(peaks));
    assert_eq!(selected.common.size_pt, Some(52.0));
    assert_eq!(selected.common.italic, Some(true));
    assert_eq!(inspect(&s, Some([0, 4])).common.size_pt, Some(24.0));
    s.undo().unwrap();
    s.text_apply_style(&art, Some("Heading"), Some(peaks))
        .unwrap();
    assert!(inspect(&s, Some(peaks)).overrides.is_empty());
    assert_eq!(inspect(&s, Some(peaks)).common.italic, Some(false));
}

#[test]
fn typography_paragraph_style_preserves_then_resets_a_local_character_range() {
    let (mut s, page) = session();
    let id = title(&mut s, &page, "Northern Peaks", 72.0);
    let range = Some([9, 14]);
    s.text_set_range(
        &id,
        range,
        TextStyleProps {
            size_pt: Some(60.0),
            ..Default::default()
        },
    )
    .unwrap();
    s.text_style_add(heading(52.0)).unwrap();
    s.text_apply_style_with_overrides(&id, Some("Heading"), None, true)
        .unwrap();
    let size = |s: &Session, at| {
        s.text_get_range(&id, Some(at))
            .unwrap()
            .selection
            .unwrap()
            .common
            .size_pt
    };
    assert_eq!(size(&s, [0, 9]), Some(52.0));
    assert_eq!(size(&s, [9, 14]), Some(60.0));
    assert!(s.text_reset_override(&id, TextProp::SizePt, range).unwrap());
    assert_eq!(size(&s, [9, 14]), Some(52.0));
}

#[test]
fn typography_replace_rebinds_derived_styles_and_runs_together_and_undoes() {
    let (mut s, page) = session();
    let art = title(&mut s, &page, "Peak heights", 96.0);
    for (name, based_on, size) in [
        ("Original", None, Some(21.0)),
        ("Child", Some("Original"), None),
        ("New", None, Some(30.0)),
    ] {
        s.text_style_add(TextStyleSpec {
            name: name.into(),
            kind: Some(TextStyleKind::Character),
            based_on: based_on.map(str::to_string),
            size_pt: size,
            ..Default::default()
        })
        .unwrap();
    }
    s.text_apply_style(&art, Some("Original"), Some([0, 4]))
        .unwrap();
    s.text_apply_style(&art, Some("Child"), Some([5, 12]))
        .unwrap();
    let before = state(&s);
    assert!(s.text_style_delete("Original", None).is_err());
    assert!(s.text_style_delete("Original", Some("Child")).is_err());
    assert_eq!(state(&s), before);
    let rev = s.revision();
    s.text_style_delete("Original", Some("New")).unwrap();
    assert_eq!(s.revision(), rev + 1);
    let text = s.text_get(&art).unwrap();
    assert_eq!(text.runs[0].char_style_name.as_deref(), Some("New"));
    assert_eq!(text.runs[1].char_style_name.as_deref(), Some("Child"));
    assert_eq!(text.runs[1].run.props.size_pt, Some(30.0));
    let after = state(&s);
    s.undo().unwrap();
    assert_eq!(state(&s), before);
    s.redo().unwrap();
    assert_eq!(state(&s), after);
}

#[test]
fn typography_reports_the_drawn_substitute_only_for_intersecting_character_runs() {
    let (mut s, page) = session();
    let art = title(&mut s, &page, "Northern Peaks", 72.0);
    let base_family = s
        .text_layout(&art)
        .unwrap()
        .resolved_family
        .expect("installed system font");
    s.text_set_range(
        &art,
        None,
        TextStyleProps {
            font: Some(base_family.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let missing = "CartoDefinitelyMissingFamily";
    for range in [[0, 3], [5, 7]] {
        s.text_set_range(
            &art,
            Some(range),
            TextStyleProps {
                font: Some(missing.into()),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let report = s.font_report();
    assert_eq!(report.text_count, 1);
    let missing_use = report
        .fonts
        .iter()
        .find(|f| f.requested.family == missing)
        .unwrap();
    assert!(missing_use.substituted);
    assert_eq!(missing_use.objects.len(), 1);
    let base = report
        .fonts
        .iter()
        .find(|f| f.requested.family == base_family)
        .unwrap();
    assert!(!base.substituted);
    let selected = |range| s.text_get_range(&art, range).unwrap().selection.unwrap();
    for range in [Some([0, 3]), Some([5, 5]), Some([2, 10]), None] {
        let selection = selected(range);
        assert_eq!(selection.substitutions.len(), 1);
        let warning = &selection.substitutions[0];
        assert_eq!(warning.requested, missing_use.requested);
        assert_eq!(warning.resolved_family, missing_use.resolved_family);
        assert!(warning.resolved_family.is_some());
    }
    for range in [[3, 5], [7, 14], [14, 14]] {
        assert!(selected(Some(range)).substitutions.is_empty());
    }
}

#[test]
fn typography_ranges_refuse_generated_attribution_text() {
    let (mut s, page) = session();
    let spec = serde_json::from_value(serde_json::json!({
        "at_pt":[24,24], "font":{"family":"Helvetica","size_pt":10}, "prefix":"Source: "
    }))
    .unwrap();
    let block = s.add_attribution(&page, spec).unwrap().node.id.to_string();
    assert!(s.text_get(&block).unwrap().layout.line_count > 0);
    assert_eq!(path_of(s.text_get_range(&block, None)), "/art_id");
}
