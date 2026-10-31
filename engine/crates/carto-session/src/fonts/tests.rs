//! #862 on the session: the font report of the substitution fixture names
//! the "Aventa Next" title and tells a substitution, a fallback run and a
//! missing glyph apart; replacing a family previews without a change and
//! applies as one undo step; outlining puts one compound path directly
//! above the text and hides it, as one undo step; both survive save,
//! reopen, undo and redo byte for byte.

use carto_core::art::text::FontSpec;
use carto_core::art::{PageSize, Paint};
use carto_core::{Color, art::PT_PER_MM};

use super::*;
use crate::{PageSpec, TextSpec};

const AVENTA: &str = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e6a";
const FALLBACK: &str = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e6b";

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// The fixture `page.font-substitution-a4` in a session: (session, page
/// id), or `None` with a skip notice when Helvetica is not installed.
fn fixture(test: &str) -> Option<(Session, String)> {
    let (_, bytes) = carto_testkit::m5::read("page.font-substitution-a4");
    let page: carto_core::art::Page = serde_json::from_slice(&bytes).unwrap();
    let id = page.id.to_string();
    let mut s = Session::new("Fonts");
    s.project.pages.push(page);
    if s.text_get(FALLBACK).unwrap().layout.substituted {
        eprintln!("skipped {test}: Helvetica is not installed");
        return None;
    }
    Some((s, id))
}

#[test]
fn the_report_names_the_substituted_title_and_tells_fallback_from_missing() {
    let Some((s, _)) =
        fixture("the_report_names_the_substituted_title_and_tells_fallback_from_missing")
    else {
        return;
    };
    let report = s.font_report();
    assert_eq!(report.text_count, 2);
    assert_eq!(report.truncated_fonts, 0);
    let [aventa, helvetica] = report.fonts.as_slice() else {
        panic!("{report:?}");
    };
    // The substitution first, naming its object.
    assert_eq!(aventa.requested.family, "Aventa Next");
    assert_eq!(
        (aventa.requested.weight, aventa.requested.italic),
        (400, false)
    );
    assert_eq!(aventa.status, FontStatus::Substituted);
    assert!(aventa.substituted);
    assert_eq!(aventa.objects, [AVENTA.parse::<ArtId>().unwrap()]);
    assert_ne!(aventa.resolved_family.as_deref(), Some("Aventa Next"));
    assert!(
        aventa
            .resolved
            .iter()
            .all(|f| f.role == FaceRole::Substitute)
    );
    assert!(!aventa.resolved[0].postscript_name.is_empty());
    // Helvetica is installed: its Japanese is a fallback run, not a
    // substitution, and U+10FFFD is a missing glyph.
    assert_eq!(helvetica.requested.family, "Helvetica");
    assert_eq!(helvetica.status, FontStatus::MissingGlyphs);
    assert!(!helvetica.substituted);
    assert_eq!(helvetica.objects, [FALLBACK.parse::<ArtId>().unwrap()]);
    assert_eq!(helvetica.missing_glyphs, 1);
    assert_eq!(helvetica.missing_characters, "\u{10FFFD}");
    let requested = &helvetica.resolved[0];
    assert_eq!(
        (requested.family.as_str(), requested.role),
        ("Helvetica", FaceRole::Requested)
    );
    assert!(requested.characters.starts_with("Yari"), "{requested:?}");
    let fallback: String = (helvetica.resolved.iter())
        .filter(|f| f.role == FaceRole::Fallback)
        .flat_map(|f| f.characters.chars())
        .collect();
    for c in ['槍', 'ヶ', '岳'] {
        assert!(fallback.contains(c), "{c} in {:?}", helvetica.resolved);
    }
    // Hidden text needs no font.
    let mut s = s;
    s.project.pages[0].items[0].visible = false;
    let report = s.font_report();
    assert_eq!(report.text_count, 1);
    assert_eq!(report.fonts.len(), 1);
}

#[test]
fn the_report_keeps_the_worst_fonts_within_the_agent_result() {
    let mut s = Session::new("Many fonts");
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
    // Sixty families no Mac has, each in two texts, and one family in
    // more texts than a font lists.
    for i in 0..60 {
        for _ in 0..2 {
            s.add_text(
                &page,
                TextSpec {
                    name: None,
                    at_pt: [20.0, 20.0 + f64::from(i) * 10.0],
                    content: format!("Missing family number {i} with a long sample"),
                    font: FontSpec::new(format!("No Such Family {i:02} Condensed Display"), 9.0),
                    align: None,
                    tracking_pt: None,
                    fill: None,
                    index: None,
                    frame: None,
                },
            )
            .unwrap();
        }
    }
    for i in 0..MAX_REPORT_OBJECTS + 4 {
        s.add_text(
            &page,
            TextSpec {
                name: None,
                at_pt: [300.0, 20.0 + i as f64 * 10.0],
                content: "Many".into(),
                font: FontSpec::new("Aaa No Such Family", 9.0),
                align: None,
                tracking_pt: None,
                fill: None,
                index: None,
                frame: None,
            },
        )
        .unwrap();
    }
    let report = s.font_report();
    assert_eq!(report.text_count, 120 + MAX_REPORT_OBJECTS + 4);
    assert!(report.truncated_fonts > 0, "{} fonts", report.fonts.len());
    assert_eq!(report.fonts.len() + report.truncated_fonts, 61);
    // First by family: its texts past the cap are counted, not listed.
    let many = &report.fonts[0];
    assert_eq!(many.requested.family, "Aaa No Such Family");
    assert_eq!(
        (many.objects.len(), many.truncated_objects),
        (MAX_REPORT_OBJECTS, 4)
    );
    let bytes = serde_json::to_vec(&report).unwrap().len();
    assert!(bytes <= MAX_REPORT_BYTES, "{bytes} bytes");
    assert!(
        report
            .fonts
            .iter()
            .all(|f| f.status == FontStatus::Substituted)
    );
    // Sorted by family: the first ones are kept.
    assert_eq!(
        report.fonts[1].requested.family,
        "No Such Family 00 Condensed Display"
    );
    assert_eq!(report.fonts[1].objects.len(), 2);
    assert_eq!(report.fonts[1].truncated_objects, 0);
}

#[test]
fn a_replacement_lists_at_most_its_cap_of_changed_and_locked_texts() {
    let mut s = Session::new("Many texts");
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
    let extra = 5;
    let mut ids = Vec::new();
    for i in 0..2 * MAX_REPLACEMENT_TEXTS + extra {
        let added = s
            .add_text(
                &page,
                TextSpec {
                    name: None,
                    at_pt: [20.0, 20.0 + i as f64 * 10.0],
                    content: "Text".into(),
                    font: FontSpec::new("Nope Sans", 9.0),
                    align: None,
                    tracking_pt: None,
                    fill: None,
                    index: None,
                    frame: None,
                },
            )
            .unwrap();
        ids.push(added.node.id.to_string());
    }
    for id in &ids[..MAX_REPLACEMENT_TEXTS + extra] {
        s.set_art_locked(id, true).unwrap();
    }
    let revision = s.revision();
    let spec = |preview| FontReplaceSpec {
        from_family: "nope sans".into(),
        to_family: "Nope Serif".into(),
        page_id: None,
        preview,
    };
    let preview = s.replace_font(&spec(true)).unwrap();
    assert_eq!(
        (preview.texts.len(), preview.truncated_texts),
        (MAX_REPLACEMENT_TEXTS, 0)
    );
    assert_eq!(
        (preview.locked.len(), preview.truncated_locked),
        (MAX_REPLACEMENT_TEXTS, extra)
    );
    assert_eq!(s.revision(), revision, "a preview commits nothing");
    // Every unlocked text changes, in one step, though only the cap is listed.
    for id in &ids[..extra] {
        s.set_art_locked(id, false).unwrap();
    }
    let revision = s.revision();
    let applied = s.replace_font(&spec(false)).unwrap();
    assert!(applied.committed);
    assert_eq!(
        (applied.texts.len(), applied.truncated_texts),
        (MAX_REPLACEMENT_TEXTS, extra)
    );
    assert_eq!(
        (applied.locked.len(), applied.truncated_locked),
        (MAX_REPLACEMENT_TEXTS, 0)
    );
    assert_eq!(s.revision(), revision + 1);
    let renamed = (s.art_list(Some(&page)).unwrap().into_iter())
        .filter(
            |r| matches!(&r.node.kind, ArtKind::Text { font, .. } if font.family == "Nope Serif"),
        )
        .count();
    assert_eq!(renamed, MAX_REPLACEMENT_TEXTS + extra);
}

#[test]
fn a_replacement_previews_without_a_change_and_applies_as_one_undo_step() {
    let Some((mut s, page)) =
        fixture("a_replacement_previews_without_a_change_and_applies_as_one_undo_step")
    else {
        return;
    };
    let before = content(&s);
    let revision = s.revision();
    let spec = FontReplaceSpec {
        from_family: " aventa next ".into(),
        to_family: "Helvetica".into(),
        page_id: Some(page.clone()),
        preview: true,
    };
    let preview = s.replace_font(&spec).unwrap();
    assert!(preview.preview && !preview.committed);
    assert_eq!(preview.from_family, "aventa next");
    assert_eq!(preview.texts.len(), 1);
    let text = &preview.texts[0];
    assert_eq!(text.art_id.to_string(), AVENTA);
    assert_eq!(text.resolved_family.as_deref(), Some("Helvetica"));
    assert!(!text.substituted);
    assert_eq!(s.revision(), revision, "a preview commits nothing");
    assert_eq!(content(&s), before);
    assert_eq!(s.undo_label(), None);

    let applied = s
        .replace_font(&FontReplaceSpec {
            preview: false,
            ..spec.clone()
        })
        .unwrap();
    assert!(applied.committed);
    assert_eq!(applied.texts, preview.texts);
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert_eq!(
        s.undo_label(),
        Some("Replace font “aventa next” with “Helvetica”")
    );
    let after = content(&s);
    assert_eq!(
        after["pages"][0]["items"][0]["kind"]["font"]["family"],
        "Helvetica"
    );
    // The other text and everything else are as they were.
    assert_eq!(
        after["pages"][0]["items"][1],
        before["pages"][0]["items"][1]
    );
    let report = s.font_report();
    assert!(report.fonts.iter().all(|f| !f.substituted), "{report:?}");
    // Save, reopen, undo and redo, byte for byte.
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("f.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(content(&reopened), after);
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    s.redo().unwrap();
    assert_eq!(content(&s), after);

    // Nothing in the family: no change, no step.
    let revision = s.revision();
    let none = s.replace_font(&spec).unwrap();
    assert!(none.texts.is_empty() && !none.committed);
    assert_eq!(s.revision(), revision);
    // A locked text is left as it is and listed.
    s.undo().unwrap();
    s.set_art_locked(AVENTA, true).unwrap();
    let revision = s.revision();
    let locked = s
        .replace_font(&FontReplaceSpec {
            preview: false,
            ..spec.clone()
        })
        .unwrap();
    assert_eq!(locked.locked, [AVENTA.parse::<ArtId>().unwrap()]);
    assert!(locked.texts.is_empty() && !locked.committed);
    assert_eq!(s.revision(), revision);
    // Bad requests change nothing.
    for (bad, at) in [
        (
            FontReplaceSpec {
                from_family: " ".into(),
                ..spec.clone()
            },
            "/from_family",
        ),
        (
            FontReplaceSpec {
                to_family: "".into(),
                ..spec.clone()
            },
            "/to_family",
        ),
    ] {
        match s.replace_font(&bad) {
            Err(SessionError::Validation(p)) => assert_eq!(p[0].path, at),
            other => panic!("{other:?}"),
        }
    }
    assert!(matches!(
        s.replace_font(&FontReplaceSpec {
            page_id: Some("00000000-0000-0000-0000-000000000000".into()),
            ..spec
        }),
        Err(SessionError::PageNotFound(_))
    ));
    assert_eq!(s.revision(), revision);
}

#[test]
fn outlining_puts_one_compound_path_above_the_hidden_text_as_one_undo_step() {
    let Some((mut s, page)) =
        fixture("outlining_puts_one_compound_path_above_the_hidden_text_as_one_undo_step")
    else {
        return;
    };
    let before = content(&s);
    let revision = s.revision();
    let text_before = s.art_get(FALLBACK).unwrap();
    let done = s.outline_text(&[FALLBACK, FALLBACK]).unwrap();
    assert_eq!(done.outlined.len(), 1, "a repeated id counts once");
    let outlined = &done.outlined[0];
    assert_eq!(outlined.text_id.to_string(), FALLBACK);
    assert!(outlined.subpath_count > 5 && outlined.node_count > outlined.subpath_count);
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert_eq!(s.undo_label(), Some("Outline text"));
    let items = s.art_list(Some(&page)).unwrap();
    assert_eq!(items.len(), 3);
    // The outline sits directly above the text, which is hidden and kept.
    let text = &items[1];
    assert_eq!(text.node.id.to_string(), FALLBACK);
    assert!(!text.node.visible);
    assert_eq!(text.node.kind, text_before.node.kind, "the text is kept");
    let outline = &items[2];
    assert_eq!(outline.node.id, outlined.outline_id);
    assert_eq!(outline.node.name, "Fallback line outlines");
    assert!(outline.node.visible);
    assert_eq!(outline.node.transform, text.node.transform);
    assert_eq!(
        outline.node.appearance.fill_paint().map(Paint::color),
        Some(Color::BLACK)
    );
    let ArtKind::Path {
        subpaths,
        fill_rule,
    } = &outline.node.kind
    else {
        panic!("{:?}", outline.node.kind);
    };
    assert_eq!(*fill_rule, FillRule::Nonzero);
    assert_eq!(subpaths.len(), outlined.subpath_count);
    // Its box is the text's ink, on the page.
    let ink = carto_render::art_text::layout(&text_before.node, &[])
        .unwrap()
        .ink_bounds_pt
        .unwrap();
    for (got, want) in outline.bounds_pt.iter().zip(&ink) {
        assert!(
            (got - want).abs() < 0.05,
            "{:?} vs {ink:?}",
            outline.bounds_pt
        );
    }
    assert!(outline.bounds_pt[0] > 30.0 * PT_PER_MM - 1.0);
    // Save, reopen, undo and redo, byte for byte.
    let after = content(&s);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("o.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(content(&reopened), after);
    s.undo().unwrap();
    assert_eq!(content(&s), before, "one undo step restores everything");
    s.redo().unwrap();
    assert_eq!(content(&s), after);
    // The report no longer needs the outlined text's fonts.
    assert_eq!(s.font_report().text_count, 1);

    // Refusals change nothing: hidden, not text, locked, missing.
    let revision = s.revision();
    let refused = |s: &mut Session, ids: &[&str]| match s.outline_text(ids) {
        Err(SessionError::Validation(p)) => p[0].code.clone(),
        Err(SessionError::Locked(_)) => "locked".into(),
        Err(SessionError::ArtNotFound(_)) => "missing".into(),
        other => panic!("{other:?}"),
    };
    let outline_id = outlined.outline_id.to_string();
    assert_eq!(refused(&mut s, &[AVENTA, FALLBACK]), "range", "hidden");
    assert_eq!(refused(&mut s, &[outline_id.as_str()]), "type");
    s.set_art_locked(AVENTA, true).unwrap();
    let revision_locked = s.revision();
    assert_eq!(refused(&mut s, &[AVENTA]), "locked");
    assert_eq!(
        refused(&mut s, &["00000000-0000-0000-0000-000000000000"]),
        "missing"
    );
    assert_eq!(s.revision(), revision_locked);
    assert_eq!(revision_locked, revision + 1);
    assert!(s.outline_text(&[]).unwrap().outlined.is_empty());
    assert_eq!(s.revision(), revision_locked);
}

/// Text in a group (#855): the report reads it, a replacement leaves it
/// when its group is locked, and its outline goes into the group directly
/// above it, where it is on the page, as one undo step.
#[test]
fn text_in_a_group_is_reported_replaced_and_outlined_in_its_group() {
    let Some((mut s, page)) =
        fixture("text_in_a_group_is_reported_replaced_and_outlined_in_its_group")
    else {
        return;
    };
    let group = s
        .art_group(&[AVENTA.to_string(), FALLBACK.to_string()], Some("Titles"))
        .unwrap()
        .node
        .id
        .to_string();
    // Move the group, so its children's page transforms are not their own.
    s.set_art(
        &group,
        carto_core::command::ArtPatch {
            transform: Some([1.0, 0.0, 0.0, 1.0, 12.0, 30.0]),
            ..Default::default()
        },
    )
    .unwrap();
    let report = s.font_report();
    assert_eq!(report.text_count, 2);
    assert_eq!(report.fonts[0].objects, [AVENTA.parse::<ArtId>().unwrap()]);

    let before = content(&s);
    let ink_before = s.text_get(FALLBACK).unwrap().layout.ink_bounds_pt.unwrap();
    let done = s.outline_text(&[FALLBACK]).unwrap();
    let outline = done.outlined[0].outline_id;
    let location = s.project.art_location(outline).unwrap();
    assert_eq!(
        location.parent(),
        Some(group.parse().unwrap()),
        "in the text's group"
    );
    let text_at = s.project.art_location(FALLBACK.parse().unwrap()).unwrap();
    assert_eq!(location.index, text_at.index + 1, "directly above the text");
    // Where the text was on the page.
    let bounds = s.art_get(&outline.to_string()).unwrap().bounds_pt;
    for (got, want) in bounds.iter().zip(&ink_before) {
        assert!((got - want).abs() < 0.05, "{bounds:?} vs {ink_before:?}");
    }
    assert_eq!(s.undo_label(), Some("Outline text"));
    s.undo().unwrap();
    assert_eq!(content(&s), before);

    // A locked group keeps its text's font.
    s.set_art_locked(&group, true).unwrap();
    let locked = s
        .replace_font(&FontReplaceSpec {
            from_family: "Aventa Next".into(),
            to_family: "Georgia".into(),
            page_id: Some(page),
            preview: false,
        })
        .unwrap();
    assert_eq!(locked.locked, [AVENTA.parse::<ArtId>().unwrap()]);
    assert!(!locked.committed);
    assert!(matches!(
        s.outline_text(&[AVENTA]),
        Err(SessionError::Locked(_))
    ));
}

/// A text with an emoji is refused: its colour glyphs have no outlines, so
/// the outline would leave them out while the text is hidden.
#[test]
fn outlining_refuses_text_with_colour_glyphs_without_a_change() {
    let test = "outlining_refuses_text_with_colour_glyphs_without_a_change";
    let Some((mut s, _)) = fixture(test) else {
        return;
    };
    s.set_art(
        FALLBACK,
        carto_core::command::ArtPatch {
            content: Some("Summit \u{1F600}".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let node = s.art_get(FALLBACK).unwrap().node;
    let fonts = carto_render::font_report::node_fonts(&node, &[]).unwrap();
    let Some(emoji) =
        (fonts.faces.iter()).find(|f| f.glyphs > 0 && f.embeddable == Embeddability::NoOutlines)
    else {
        eprintln!("skipped {test}: no colour emoji face is installed");
        return;
    };
    let before = content(&s);
    let revision = s.revision();
    let Err(SessionError::Validation(problems)) = s.outline_text(&[FALLBACK]) else {
        panic!("the emoji is outlined to nothing");
    };
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/art_ids", "range")
    );
    let message = &problems[0].message;
    assert!(
        message.contains(&format!("is set partly in “{}”", emoji.family)),
        "{message}"
    );
    assert!(message.contains("no outlines"), "{message}");
    assert_eq!(s.revision(), revision);
    assert_eq!(content(&s), before);
    // Without the emoji it outlines.
    s.set_art(
        FALLBACK,
        carto_core::command::ArtPatch {
            content: Some("Summit".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.outline_text(&[FALLBACK]).unwrap().outlined.len(), 1);
}
