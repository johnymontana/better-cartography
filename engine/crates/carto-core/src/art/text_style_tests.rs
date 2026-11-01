use super::*;
use crate::art::{Appearance, FontSpec, TextFrame};
use crate::style::Color;

fn heading() -> TextStyle {
    TextStyle {
        size_pt: Some(36.0),
        weight: Some(700),
        align: Some(TextAlign::Center),
        ..TextStyle::new("Heading", TextStyleKind::Paragraph)
    }
}

fn text(content: &str) -> ArtNode {
    let mut node = ArtNode::new(
        "Title",
        ArtKind::Text {
            content: content.into(),
            font: FontSpec::new("Georgia", 24.0),
            align: TextAlign::Left,
            tracking_pt: 0.0,
            anchor: [0.0, 0.0],
            frame: TextFrame::Point,
            paragraph_style: None,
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

fn kind_mut(
    node: &mut ArtNode,
) -> (
    &mut Option<TextStyleId>,
    &mut Vec<TextProp>,
    &mut Vec<TextRun>,
) {
    let ArtKind::Text {
        paragraph_style,
        overrides,
        runs,
        ..
    } = &mut node.kind
    else {
        unreachable!()
    };
    (paragraph_style, overrides, runs)
}

fn font_of(node: &ArtNode) -> &FontSpec {
    let ArtKind::Text { font, .. } = &node.kind else {
        unreachable!()
    };
    font
}

fn runs_of(node: &ArtNode) -> &[TextRun] {
    let ArtKind::Text { runs, .. } = &node.kind else {
        unreachable!()
    };
    runs
}

#[test]
fn styles_and_runs_round_trip_as_json_and_unstyled_text_writes_none_of_it() {
    let mut style = heading();
    style.fill = Some(ColorValue::cmyk(0.0, 100.0, 100.0, 0.0));
    let json = serde_json::to_value(&style).unwrap();
    assert_eq!(json["kind"], "paragraph");
    assert_eq!(json["size_pt"], 36.0);
    assert_eq!(json["align"], "center");
    assert!(json.get("based_on").is_none() && json.get("leading_pt").is_none());
    let back: TextStyle = serde_json::from_value(json).unwrap();
    assert_eq!(back, style);
    // A field this build does not know is refused, not dropped.
    let mut unknown = serde_json::to_value(&style).unwrap();
    unknown["kerning"] = true.into();
    assert!(serde_json::from_value::<TextStyle>(unknown).is_err());

    // Unstyled text is written exactly as #845/#851 wrote it.
    let plain = serde_json::to_string(&text("Larkspur").kind).unwrap();
    for absent in [
        "paragraph_style",
        "overrides",
        "runs",
        "leading_pt",
        "space_",
        "indent_pt",
    ] {
        assert!(!plain.contains(absent), "{plain}");
    }
    // A styled text round-trips its links, overrides and runs.
    let mut node = text("Larkspur Range");
    let (ps, ov, runs) = kind_mut(&mut node);
    *ps = Some(style.id);
    *ov = vec![TextProp::SizePt];
    *runs = vec![TextRun {
        range: [9, 14],
        char_style: None,
        props: CharProps {
            italic: Some(true),
            ..CharProps::default()
        },
        overrides: Vec::new(),
    }];
    let json = serde_json::to_value(&node.kind).unwrap();
    assert_eq!(json["overrides"], serde_json::json!(["size_pt"]));
    assert_eq!(
        json["runs"],
        serde_json::json!([{"range": [9, 14], "props": {"italic": true}}])
    );
    let back: ArtKind = serde_json::from_value(json).unwrap();
    assert_eq!(back, node.kind);
    assert_eq!("leading".parse::<TextProp>(), Ok(TextProp::LeadingPt));
    assert_eq!("Size".parse::<TextProp>(), Ok(TextProp::SizePt));
    assert!(
        "kerning"
            .parse::<TextProp>()
            .unwrap_err()
            .contains("size_pt")
    );
}

#[test]
fn cycles_missing_parents_duplicates_and_deep_chains_are_refused() {
    let base = heading();
    let mut sub = TextStyle::new("Subheading", TextStyleKind::Paragraph);
    sub.based_on = Some(base.id);
    validate_text_styles(&[base.clone(), sub.clone()]).unwrap();
    // Resolution overlays the chain root first.
    sub.size_pt = Some(18.0);
    let r = resolve(&[base.clone(), sub.clone()], sub.id).unwrap();
    assert_eq!((r.char.size_pt, r.char.weight), (Some(18.0), Some(700)));
    assert_eq!(r.para.align, Some(TextAlign::Center));

    // A loop.
    let mut looped = base.clone();
    looped.based_on = Some(sub.id);
    let e = validate_text_styles(&[looped, sub.clone()]).unwrap_err();
    assert_eq!(e.field, "based_on");
    assert!(e.message.contains("loop"), "{e}");
    let mut own = base.clone();
    own.based_on = Some(own.id);
    assert_eq!(validate_text_styles(&[own]).unwrap_err().field, "based_on");
    // A missing parent.
    let mut orphan = sub.clone();
    orphan.based_on = Some(TextStyleId::new());
    let e = validate_text_styles(&[orphan]).unwrap_err();
    assert!(e.message.contains("does not exist"), "{e}");
    // A duplicate name, ignoring case, and a duplicate id.
    let mut twin = TextStyle::new("heading", TextStyleKind::Character);
    let e = validate_text_styles(&[base.clone(), twin.clone()]).unwrap_err();
    assert_eq!(e.field, "name");
    twin.name = "Other".into();
    twin.id = base.id;
    assert_eq!(
        validate_text_styles(&[base.clone(), twin])
            .unwrap_err()
            .field,
        "id"
    );
    // A character style based on a paragraph style.
    let mut emphasis = TextStyle::new("Emphasis", TextStyleKind::Character);
    emphasis.based_on = Some(base.id);
    let e = validate_text_styles(&[base.clone(), emphasis]).unwrap_err();
    assert!(e.message.contains("of its own kind"), "{e}");
    // A chain of 16 is fine; 17 is refused.
    let mut chain_of = vec![TextStyle::new("S0", TextStyleKind::Paragraph)];
    for i in 1..MAX_STYLE_DEPTH {
        let mut s = TextStyle::new(format!("S{i}"), TextStyleKind::Paragraph);
        s.based_on = Some(chain_of[i - 1].id);
        chain_of.push(s);
    }
    validate_text_styles(&chain_of).unwrap();
    let mut s = TextStyle::new("Too deep", TextStyleKind::Paragraph);
    s.based_on = Some(chain_of.last().unwrap().id);
    chain_of.push(s);
    let e = validate_text_styles(&chain_of).unwrap_err();
    assert!(e.message.contains("more than 16"), "{e}");
}

#[test]
fn a_character_style_refuses_paragraph_properties_at_their_field() {
    for (edit, field) in [
        (
            &(|s: &mut TextStyle| s.leading_pt = Some(12.0)) as &dyn Fn(&mut TextStyle),
            "leading_pt",
        ),
        (&|s| s.align = Some(TextAlign::Right), "align"),
        (&|s| s.space_before_pt = Some(2.0), "space_before_pt"),
        (&|s| s.space_after_pt = Some(2.0), "space_after_pt"),
        (&|s| s.indent_pt = Some(2.0), "indent_pt"),
    ] {
        let mut style = TextStyle::new("Emphasis", TextStyleKind::Character);
        edit(&mut style);
        assert_eq!(check_style(&style).unwrap_err().field, field);
        // A paragraph style takes it.
        style.kind = TextStyleKind::Paragraph;
        check_style(&style).unwrap();
    }
    // Values are bounded at their field.
    for (edit, field) in [
        (
            &(|s: &mut TextStyle| s.size_pt = Some(0.0)) as &dyn Fn(&mut TextStyle),
            "size_pt",
        ),
        (&|s| s.weight = Some(1001), "weight"),
        (&|s| s.font = Some("  ".into()), "font"),
        (&|s| s.tracking_pt = Some(f64::NAN), "tracking_pt"),
        (&|s| s.leading_pt = Some(-1.0), "leading_pt"),
        (&|s| s.indent_pt = Some(-1.0), "indent_pt"),
        (
            &|s| s.fill = Some(ColorValue::cmyk(0.0, 0.0, 0.0, 120.0)),
            "fill",
        ),
        (&|s| s.name = String::new(), "name"),
    ] {
        let mut style = TextStyle::new("Body", TextStyleKind::Paragraph);
        edit(&mut style);
        assert_eq!(check_style(&style).unwrap_err().field, field);
    }
}

#[test]
fn a_range_across_a_combining_mark_is_refused_with_the_nearest_boundaries() {
    // "e" + COMBINING ACUTE ACCENT is one character of three bytes.
    let content = "e\u{301}tude";
    assert_eq!(grapheme_boundaries(content), [0, 3, 4, 5, 6, 7]);
    let e = check_range(content, [0, 1]).unwrap_err();
    assert_eq!(e.field, ArtField::RunsRange);
    assert!(e.message.contains("byte 1"), "{e}");
    assert!(e.message.contains("use 0 or 3"), "{e}");
    check_range(content, [0, 3]).unwrap();
    // Out of range, empty and backwards ranges, and a multi-byte character.
    for range in [[0, 9], [3, 3], [5, 4]] {
        assert_eq!(
            check_range(content, range).unwrap_err().field,
            ArtField::RunsRange
        );
    }
    let e = check_range("槍ヶ岳", [0, 2]).unwrap_err();
    assert!(e.message.contains("use 0 or 3"), "{e}");
    // An edit is not rounded: nothing changes when it is refused.
    assert!(edit_range(content, &[], [1, 4], |r| r.props.italic = Some(true)).is_err());
}

#[test]
fn range_edits_split_merge_and_drop_runs_deterministically() {
    let content = "Larkspur Range";
    let node = text(content);
    let base = CharBase::of(&node).unwrap();
    let italic = |r: &mut TextRun| r.props.italic = Some(true);
    // Italic "Range", then italic "spur Ra": one merged italic run.
    let runs = edit_range(content, &[], [9, 14], italic).unwrap();
    let runs = normalize_runs(content, runs, &base).unwrap();
    assert_eq!(runs.len(), 1);
    let runs = edit_range(content, &runs, [4, 11], italic).unwrap();
    let runs = normalize_runs(content, runs, &base).unwrap();
    assert_eq!(runs.iter().map(|r| r.range).collect::<Vec<_>>(), [[4, 14]]);
    // Bold "spur": the italic run splits in two around a bold-italic one.
    let runs = edit_range(content, &runs, [4, 8], |r| r.props.weight = Some(700)).unwrap();
    let runs = normalize_runs(content, runs, &base).unwrap();
    assert_eq!(
        runs.iter().map(|r| r.range).collect::<Vec<_>>(),
        [[4, 8], [8, 14]]
    );
    assert_eq!(runs[0].props.weight, Some(700));
    assert_eq!(runs[0].props.italic, Some(true));
    assert_eq!(runs[1].props.weight, None);
    // Setting the base's own values again drops every run.
    let runs = edit_range(content, &runs, [0, 14], |r| {
        r.props.italic = Some(false);
        r.props.weight = Some(400);
    })
    .unwrap();
    assert!(normalize_runs(content, runs, &base).unwrap().is_empty());
    // Overlapping runs are refused; more than 256 runs are refused.
    let overlapping = vec![TextRun::plain([0, 5]), TextRun::plain([3, 8])];
    let mut italic_runs = overlapping.clone();
    for r in &mut italic_runs {
        r.props.italic = Some(true);
    }
    assert_eq!(
        normalize_runs(content, italic_runs, &base)
            .unwrap_err()
            .field,
        ArtField::RunsRange
    );
    let long = "ab".repeat(300);
    let many: Vec<TextRun> = (0..300)
        .map(|i| TextRun {
            range: [2 * i, 2 * i + 1],
            props: CharProps {
                italic: Some(true),
                ..CharProps::default()
            },
            ..TextRun::plain([0, 0])
        })
        .collect();
    assert_eq!(
        normalize_runs(&long, many, &base).unwrap_err().field,
        ArtField::Runs
    );
}

#[test]
fn a_content_edit_that_would_cut_a_run_is_refused() {
    let runs = vec![TextRun {
        props: CharProps {
            italic: Some(true),
            ..CharProps::default()
        },
        ..TextRun::plain([9, 14])
    }];
    // Appending keeps the run's text where it was.
    runs_survive("Larkspur Range", "Larkspur Range Lake", &runs).unwrap();
    for cut in ["Larkspur Ran", "Larkspur Peaks", "Larkspur"] {
        let e = runs_survive("Larkspur Range", cut, &runs).unwrap_err();
        assert_eq!(e.field, ArtField::Content, "{cut}");
        assert!(e.message.contains("9–14"), "{e}");
    }
}

#[test]
fn restyling_takes_the_styles_values_but_keeps_overrides() {
    let style = heading();
    let mut emphasis = TextStyle::new("Emphasis", TextStyleKind::Character);
    emphasis.italic = Some(true);
    emphasis.fill = Some(ColorValue::rgb(Color::rgb(0xcc, 0, 0)));
    let styles = vec![style.clone(), emphasis.clone()];
    let mut a = text("Larkspur Range");
    let (ps, _, runs) = kind_mut(&mut a);
    *ps = Some(style.id);
    *runs = vec![TextRun {
        char_style: Some(emphasis.id),
        ..TextRun::plain([9, 14])
    }];
    let mut b = a.clone();
    kind_mut(&mut b).1.push(TextProp::SizePt);
    if let ArtKind::Text { font, .. } = &mut b.kind {
        font.size_pt = 48.0;
    }
    let a = restyle_node(&a, &styles).unwrap().unwrap();
    let b = restyle_node(&b, &styles).unwrap().unwrap();
    assert_eq!(font_of(&a).size_pt, 36.0);
    assert_eq!(font_of(&b).size_pt, 48.0, "the override holds");
    assert_eq!(font_of(&a).weight, 700);
    let ArtKind::Text { align, .. } = &a.kind else {
        unreachable!()
    };
    assert_eq!(*align, TextAlign::Center);
    let run = &runs_of(&a)[0];
    assert_eq!(run.props.italic, Some(true));
    assert_eq!(run.props.fill, emphasis.fill);
    assert_eq!(run.props.size_pt, None, "the paragraph's size");
    // Restyling again changes nothing.
    assert!(restyle_node(&a, &styles).unwrap().is_none());
    // A missing style is refused.
    assert!(restyle_node(&a, &styles[..1]).is_err());
    // Unlinking keeps the values.
    let unlinked = unlink_node(&a, style.id).unwrap().unwrap();
    assert_eq!(font_of(&unlinked).size_pt, 36.0);
    let ArtKind::Text {
        paragraph_style, ..
    } = &unlinked.kind
    else {
        unreachable!()
    };
    assert!(paragraph_style.is_none());
    let unlinked = unlink_node(&unlinked, emphasis.id).unwrap().unwrap();
    let run = &runs_of(&unlinked)[0];
    assert_eq!((run.char_style, run.props.italic), (None, Some(true)));
    assert!(unlink_node(&unlinked, style.id).unwrap().is_none());
}

#[test]
fn links_must_name_styles_of_the_right_kind() {
    let style = heading();
    let mut node = text("Larkspur");
    kind_mut(&mut node).0.replace(style.id);
    check_node_links(&node, std::slice::from_ref(&style)).unwrap();
    let e = check_node_links(&node, &[]).unwrap_err();
    assert_eq!(e.field, ArtField::ParagraphStyle);
    let mut node = text("Larkspur");
    kind_mut(&mut node).2.push(TextRun {
        char_style: Some(style.id),
        ..TextRun::plain([0, 4])
    });
    let e = check_node_links(&node, &[style]).unwrap_err();
    assert!(e.message.contains("as a character style"), "{e}");
}

#[test]
fn path_text_refuses_runs_and_paragraph_spacing_as_unavailable() {
    let mut node = text("Larkspur");
    if let ArtKind::Text {
        frame, leading_pt, ..
    } = &mut node.kind
    {
        *frame = TextFrame::OnPath {
            path: crate::art::ArtId::new(),
            offset: 0.0,
        };
        *leading_pt = Some(30.0);
    }
    let e = node.validate().unwrap_err();
    assert_eq!(e.field, ArtField::Runs);
    assert!(e.unavailable_until.is_some(), "{e:?}");
    // Point text takes them; bad values are refused at their field.
    let set = |node: &mut ArtNode, leading: Option<f64>, indent: f64| {
        if let ArtKind::Text {
            frame,
            leading_pt,
            indent_pt,
            ..
        } = &mut node.kind
        {
            *frame = TextFrame::Point;
            *leading_pt = leading;
            *indent_pt = indent;
        }
    };
    set(&mut node, Some(30.0), 0.0);
    node.validate().unwrap();
    set(&mut node, Some(0.0), 0.0);
    assert_eq!(node.validate().unwrap_err().field, ArtField::LeadingPt);
    set(&mut node, None, -2.0);
    assert_eq!(node.validate().unwrap_err().field, ArtField::IndentPt);
}

#[test]
fn cmyk_fills_of_styles_and_runs_are_found_and_rewritten_by_profile_conversion() {
    use crate::color_profile::{ColorLocation, cmyk_values, map_node_cmyk, set_value_at, value_at};
    let red = ColorValue::cmyk(0.0, 100.0, 100.0, 0.0);
    let mut style = TextStyle::new("Emphasis", TextStyleKind::Character);
    style.fill = Some(red.clone());
    let mut node = text("Larkspur Range");
    kind_mut(&mut node).2.push(TextRun {
        char_style: Some(style.id),
        props: CharProps {
            fill: Some(red.clone()),
            ..CharProps::default()
        },
        ..TextRun::plain([0, 8])
    });
    let mut p = crate::project::Project::new("Inks");
    p.text_styles = vec![style.clone()];
    let mut page = Page::new("One", [595.0, 842.0]);
    page.items = vec![node.clone()];
    p.pages = vec![page];
    p.validate_terrain_storage().unwrap();
    let found: Vec<ColorLocation> = cmyk_values(&p).into_iter().map(|(l, _)| l).collect();
    let style_at = ColorLocation::TextStyle { style: style.id };
    let run_at = ColorLocation::TextRun {
        art: node.id,
        run: 0,
    };
    assert_eq!(found, [style_at, run_at]);
    let darker = ColorValue::cmyk(0.0, 90.0, 90.0, 10.0);
    for at in [style_at, run_at] {
        assert!(set_value_at(&mut p, at, darker.clone()));
        assert_eq!(value_at(&p, at), Some(&darker));
    }
    // The display mapping reaches a run's fill too.
    let mapped = map_node_cmyk(&node, &mut |_, _| Some(darker.clone())).unwrap();
    assert_eq!(runs_of(&mapped)[0].props.fill, Some(darker));
}
