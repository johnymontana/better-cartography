use super::*;
use crate::art::Page;
use crate::art::{
    Appearance, ArtKind, FontSpec, Paint, TextFrame, TextProp, TextRun, TextStyleKind,
};
use crate::command::{ArtPatch, FontPatch, History, SetArt};
use crate::style::Color;

fn content(p: &Project) -> Project {
    Project {
        revision: 0,
        ..p.clone()
    }
}

fn title(name: &str, style: TextStyleId, size_pt: f64) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Text {
            content: name.into(),
            font: FontSpec::new("Georgia", size_pt),
            align: TextAlign::Left,
            tracking_pt: 0.0,
            anchor: [0.0, 0.0],
            frame: TextFrame::Point,
            paragraph_style: Some(style),
            overrides: Vec::new(),
            runs: Vec::new(),
            leading_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            indent_pt: 0.0,
        },
    );
    node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    node
}

fn heading() -> TextStyle {
    TextStyle {
        size_pt: Some(36.0),
        ..TextStyle::new("Heading", TextStyleKind::Paragraph)
    }
}

fn size(p: &Project, id: ArtId) -> f64 {
    let Some(ArtNode {
        kind: ArtKind::Text { font, .. },
        ..
    }) = p.art(id)
    else {
        panic!("no text {id}")
    };
    font.size_pt
}

/// Two titles in "Heading", the second with its size overridden at 48 pt
/// by an `art set`, the first locked.
fn sample() -> (Project, TextStyle, ArtId, ArtId) {
    let style = heading();
    let mut p = Project::new("Styles");
    p.text_styles = vec![style.clone()];
    let mut a = title("Larkspur Range", style.id, 36.0);
    a.locked = true;
    let b = title("Pinnacle Peak", style.id, 36.0);
    let ids = (a.id, b.id);
    let mut page = Page::new("One", [595.0, 842.0]);
    page.items = vec![a, b];
    p.pages = vec![page];
    p.validate_terrain_storage().unwrap();
    // `art set --font-size 48pt` on a styled text makes the size an override.
    let mut set = SetArt::new(
        ids.1,
        ArtPatch {
            font: Some(FontPatch {
                size_pt: Some(48.0),
                ..FontPatch::default()
            }),
            ..ArtPatch::default()
        },
    );
    set.apply(&mut p).unwrap();
    let Some(ArtNode {
        kind: ArtKind::Text { overrides, .. },
        ..
    }) = p.art(ids.1)
    else {
        unreachable!()
    };
    assert_eq!(overrides, &[TextProp::SizePt]);
    (p, style, ids.0, ids.1)
}

fn round_trip(p: &mut Project, cmd: Box<dyn Command>, facets: &[ChangeFacet]) -> Project {
    let before = content(p);
    let mut h = History::new();
    h.execute(p, cmd).unwrap();
    let after = content(p);
    assert_ne!(after, before, "the command changed nothing");
    let committed = h.take_committed();
    assert_eq!(committed.len(), 1);
    assert_eq!(
        committed[0].changes.document,
        facets.iter().copied().collect()
    );
    h.undo(p).unwrap();
    assert_eq!(content(p), before, "undo");
    h.redo(p).unwrap();
    assert_eq!(content(p), after, "redo");
    h.undo(p).unwrap();
    assert_eq!(content(p), before, "undo again");
    h.redo(p).unwrap();
    after
}

#[test]
fn editing_a_style_restyles_its_texts_in_one_step_and_keeps_overrides() {
    let (mut p, style, a, b) = sample();
    let mut set = SetTextStyle::new(
        style.id,
        TextStylePatch {
            size_pt: Some(Some(60.0)),
            ..TextStylePatch::default()
        },
    );
    let after = round_trip(
        &mut p,
        Box::new(SetTextStyle::new(
            style.id,
            TextStylePatch {
                size_pt: Some(Some(60.0)),
                ..TextStylePatch::default()
            },
        )),
        &[ChangeFacet::Document, ChangeFacet::Page],
    );
    assert_eq!(size(&after, a), 60.0, "a locked text follows its style");
    assert_eq!(size(&after, b), 48.0, "the override holds");
    assert_eq!(after.text_styles[0].size_pt, Some(60.0));
    set.apply(&mut p.clone()).unwrap();
    assert_eq!(set.label(), "Edit text style “Heading”");
    // A rename touches no text.
    let before = p.pages.clone();
    let renamed = round_trip(
        &mut p,
        Box::new(SetTextStyle::new(
            style.id,
            TextStylePatch {
                name: Some("Title".into()),
                ..TextStylePatch::default()
            },
        )),
        &[ChangeFacet::Document],
    );
    assert_eq!(renamed.pages, before);
}

#[test]
fn a_style_edit_through_its_parent_reaches_texts_of_the_child() {
    let (mut p, style, a, _) = sample();
    let mut sub = TextStyle::new("Subheading", TextStyleKind::Paragraph);
    sub.based_on = Some(style.id);
    p.text_styles.push(sub.clone());
    let mut h = History::new();
    // Relink the first title to the child: it keeps the parent's size.
    let Some(node) = p.art_mut(a) else {
        unreachable!()
    };
    if let ArtKind::Text {
        paragraph_style, ..
    } = &mut node.kind
    {
        *paragraph_style = Some(sub.id);
    }
    h.execute(
        &mut p,
        Box::new(SetTextStyle::new(
            style.id,
            TextStylePatch {
                size_pt: Some(Some(30.0)),
                ..TextStylePatch::default()
            },
        )),
    )
    .unwrap();
    assert_eq!(size(&p, a), 30.0);
}

#[test]
fn bad_style_edits_are_refused_and_change_nothing() {
    let (mut p, style, _, _) = sample();
    let mut other = TextStyle::new("Body", TextStyleKind::Paragraph);
    other.based_on = Some(style.id);
    p.text_styles.push(other.clone());
    let before = p.clone();
    for patch in [
        // A loop: Heading based on Body, which is based on Heading.
        TextStylePatch {
            based_on: Some(Some(other.id)),
            ..TextStylePatch::default()
        },
        TextStylePatch {
            name: Some("body".into()),
            ..TextStylePatch::default()
        },
        TextStylePatch {
            size_pt: Some(Some(-4.0)),
            ..TextStylePatch::default()
        },
    ] {
        let mut cmd = SetTextStyle::new(style.id, patch.clone());
        assert!(cmd.apply(&mut p).is_err(), "{patch:?}");
        assert_eq!(p, before, "{patch:?}");
    }
    let mut add = AddTextStyle {
        style: TextStyle::new("Body", TextStyleKind::Paragraph),
    };
    assert!(add.apply(&mut p).is_err(), "a duplicate name");
    assert_eq!(p, before);
    // A style another is based on cannot be removed.
    let error = RemoveTextStyle::new(style.id)
        .apply(&mut p)
        .unwrap_err()
        .to_string();
    assert!(error.contains("“Body” is based on it"), "{error}");
    assert_eq!(p, before);
}

#[test]
fn removing_a_style_unlinks_its_texts_keeping_their_values_and_undo_relinks() {
    let (mut p, style, a, b) = sample();
    let mut emphasis = TextStyle::new("Emphasis", TextStyleKind::Character);
    emphasis.italic = Some(true);
    p.text_styles.push(emphasis.clone());
    let Some(node) = p.art_mut(b) else {
        unreachable!()
    };
    if let ArtKind::Text { runs, .. } = &mut node.kind {
        runs.push(TextRun {
            char_style: Some(emphasis.id),
            props: crate::art::CharProps {
                italic: Some(true),
                ..crate::art::CharProps::default()
            },
            ..TextRun::plain([0, 8])
        });
    }
    let mut remove = RemoveTextStyle::new(style.id);
    remove.apply(&mut p.clone()).unwrap();
    assert_eq!(remove.label(), "Remove text style “Heading”");
    let after = round_trip(
        &mut p,
        Box::new(RemoveTextStyle::new(style.id)),
        &[ChangeFacet::Document, ChangeFacet::Page],
    );
    assert_eq!(after.text_styles, vec![emphasis.clone()]);
    for (id, want) in [(a, 36.0), (b, 48.0)] {
        assert_eq!(size(&after, id), want);
        let Some(ArtNode {
            kind:
                ArtKind::Text {
                    paragraph_style,
                    overrides,
                    ..
                },
            ..
        }) = after.art(id)
        else {
            unreachable!()
        };
        assert!(paragraph_style.is_none() && overrides.is_empty());
    }
    // The character style's run keeps its italic, unlinked.
    let after = round_trip(
        &mut p,
        Box::new(RemoveTextStyle::new(emphasis.id)),
        &[ChangeFacet::Document, ChangeFacet::Page],
    );
    let Some(ArtNode {
        kind: ArtKind::Text { runs, .. },
        ..
    }) = after.art(b)
    else {
        unreachable!()
    };
    assert_eq!(
        (runs[0].char_style, runs[0].props.italic),
        (None, Some(true))
    );
    after.validate_terrain_storage().unwrap();
}

#[test]
fn a_file_with_a_style_loop_or_a_dangling_link_is_refused_when_read() {
    let (p, style, a, _) = sample();
    let json = p.to_json().unwrap();
    assert!(json.contains("\"text_styles\""));
    let back: Project = serde_json::from_str(&json).unwrap();
    back.validate_terrain_storage().unwrap();
    assert_eq!(back.text_styles, p.text_styles);
    // A document without styles writes no `text_styles` key.
    let plain = Project::new("Plain").to_json().unwrap();
    assert!(!plain.contains("text_styles"), "{plain}");
    // A dangling link.
    let mut dangling = p.clone();
    dangling.text_styles.clear();
    assert!(
        dangling
            .validate_terrain_storage()
            .unwrap_err()
            .contains("does not exist")
    );
    // A loop.
    let mut looped = p.clone();
    looped.text_styles[0].based_on = Some(style.id);
    assert!(looped.validate_terrain_storage().is_err());
    // A link to a style of the wrong kind, made by an edit.
    let mut wrong = p;
    wrong.text_styles[0].kind = TextStyleKind::Character;
    wrong.text_styles[0].size_pt = Some(36.0);
    let mut set = SetArt::new(
        a,
        ArtPatch {
            name: Some("x".into()),
            ..ArtPatch::default()
        },
    );
    let mut unlocked = wrong.clone();
    if let Some(n) = unlocked.art_mut(a) {
        n.locked = false;
    }
    assert!(set.apply(&mut unlocked).is_err());
}
