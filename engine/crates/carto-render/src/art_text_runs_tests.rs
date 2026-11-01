use carto_core::art::{Appearance, CharProps, Paint, TextRun};

use super::*;
use crate::art_text::{layout, text_item_on_page, text_items_on_page};

const PARAGRAPHS: &str = "Larkspur Range is a long ridge of granite peaks. Its passes are \
    high and its lakes are cold.\nThe second paragraph wraps too, and keeps going.";

fn styled(content: &str, frame: TextFrame) -> ArtNode {
    let mut node = ArtNode::new(
        "Body",
        ArtKind::Text {
            content: content.into(),
            font: FontSpec::new("Helvetica", 14.0),
            align: TextAlign::Left,
            tracking_pt: 0.0,
            anchor: [0.0, 0.0],
            frame,
            paragraph_style: None,
            overrides: Vec::new(),
            runs: Vec::new(),
            leading_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            indent_pt: 0.0,
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, 85.0, 71.0];
    node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    node
}

fn edit(
    node: &mut ArtNode,
    f: impl FnOnce(&mut Vec<TextRun>, &mut Option<f64>, &mut f64, &mut f64),
) {
    let ArtKind::Text {
        runs,
        leading_pt,
        space_after_pt,
        indent_pt,
        ..
    } = &mut node.kind
    else {
        unreachable!()
    };
    f(runs, leading_pt, space_after_pt, indent_pt);
}

fn run(range: [usize; 2], props: CharProps) -> TextRun {
    TextRun {
        props,
        ..TextRun::plain(range)
    }
}

fn helvetica() -> bool {
    let ok = !layout(&styled("x", TextFrame::Point), &[])
        .unwrap()
        .substituted;
    if !ok {
        eprintln!("skipped: Helvetica is not installed");
    }
    ok
}

fn area() -> TextFrame {
    TextFrame::Area {
        w: 200.0,
        h: 400.0,
        inset: 6.0,
        valign: VAlign::Top,
    }
}

#[test]
fn mixed_run_area_text_wraps_and_draws_one_item_per_line_and_run() {
    if !helvetica() {
        return;
    }
    let plain = layout(&styled(PARAGRAPHS, area()), &[]).unwrap();
    // "granite peaks" bold at 22 pt, "lakes" red.
    let bold = PARAGRAPHS.find("granite peaks").unwrap();
    let lakes = PARAGRAPHS.find("lakes").unwrap();
    let red = carto_core::color::ColorValue::rgb(Color::rgb(0xcc, 0, 0));
    let mut node = styled(PARAGRAPHS, area());
    edit(&mut node, |runs, _, _, _| {
        runs.push(run(
            [bold, bold + "granite peaks".len()],
            CharProps {
                weight: Some(700),
                size_pt: Some(22.0),
                ..CharProps::default()
            },
        ));
        runs.push(run(
            [lakes, lakes + 5],
            CharProps {
                fill: Some(red.clone()),
                ..CharProps::default()
            },
        ));
    });
    let l = layout(&node, &[]).unwrap();
    assert_eq!(l.frame, crate::art_text::LayoutFrame::Area);
    assert!(!l.overset, "{l:?}");
    assert!(l.line_count > 3, "wrapped: {:?}", l.lines);
    assert!(
        l.line_count >= plain.line_count,
        "bigger glyphs take at least as many lines"
    );
    // The lines are the content, in order, with nothing lost.
    let joined: String = l
        .lines
        .iter()
        .map(|x| x.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(
        joined.split_whitespace().collect::<Vec<_>>(),
        PARAGRAPHS.split_whitespace().collect::<Vec<_>>()
    );
    // Baselines go down; the bold line is taller than the plain spacing.
    assert!(
        l.lines
            .windows(2)
            .all(|w| w[1].baseline_y_pt > w[0].baseline_y_pt)
    );
    let items = text_items_on_page(&node, &[]);
    assert!(
        items.len() > l.lines.len(),
        "more pieces than lines: {}",
        items.len()
    );
    assert!(text_item_on_page(&node, &[]).is_none(), "no single item");
    let big: Vec<&TextItem> = items.iter().filter(|t| t.size == 22.0).collect();
    assert!(!big.is_empty() && big.iter().all(|t| t.font.weight == 700));
    let coloured: Vec<&TextItem> = items
        .iter()
        .filter(|t| t.paint.color == Color::rgb(0xcc, 0, 0))
        .collect();
    assert_eq!(coloured.len(), 1);
    assert_eq!(coloured[0].text, "lakes");
    // Pieces of one line do not overlap and keep inside the inset.
    for item in &items {
        let [x0, _, x1, _] = text::measure(item).unwrap();
        let left = f64::from(item.origin[0] + x0);
        let right = f64::from(item.origin[0] + x1);
        assert!(
            left >= 6.0 - 0.5 && right <= 200.0 - 6.0 + 1.0,
            "{} {left} {right}",
            item.text
        );
    }
    let mut by_line: Vec<(f32, f32, f32)> = items
        .iter()
        .map(|t| {
            let [x0, _, x1, _] = text::measure(t).unwrap();
            (t.origin[1], t.origin[0] + x0, t.origin[0] + x1)
        })
        .collect();
    by_line.sort_by(|a, b| a.partial_cmp(b).unwrap());
    for w in by_line.windows(2) {
        if (w[0].0 - w[1].0).abs() < 1e-3 {
            assert!(w[1].1 >= w[0].2 - 0.5, "{w:?}");
        }
    }
    // The model box is the box; the ink is inside it on the page.
    assert_eq!(l.local_bounds_pt, Some([0.0, 0.0, 200.0, 400.0]));
    let [i0, i1, i2, i3] = l.ink_bounds_pt.unwrap();
    assert!(i0 >= 85.0 && i2 <= 85.0 + 200.0 && i1 >= 71.0 && i3 <= 71.0 + 400.0);
    assert!(!l.glyph_runs.is_empty());
    assert_eq!(l.visible_glyph_count, l.glyph_count);
}

#[test]
fn leading_paragraph_spacing_and_indent_place_the_lines() {
    if !helvetica() {
        return;
    }
    let natural = layout(&styled("Larkspur\nRange", TextFrame::Point), &[]).unwrap();
    let gap = natural.lines[1].baseline_y_pt - natural.lines[0].baseline_y_pt;
    let mut node = styled("Larkspur\nRange", TextFrame::Point);
    edit(&mut node, |_, leading, _, _| *leading = Some(40.0));
    let l = layout(&node, &[]).unwrap();
    assert_eq!(l.lines[0].baseline_y_pt, 0.0, "the anchor's baseline");
    assert!((l.lines[1].baseline_y_pt - 40.0).abs() < 1e-6, "{l:?}");
    // Space after a paragraph adds to the natural spacing.
    let mut node = styled("Larkspur\nRange", TextFrame::Point);
    edit(&mut node, |_, _, after, _| *after = 10.0);
    let l = layout(&node, &[]).unwrap();
    let spaced = l.lines[1].baseline_y_pt - l.lines[0].baseline_y_pt;
    assert!((spaced - gap - 10.0).abs() < 1e-3, "{spaced} {gap}");
    // The same text without styling is one item at the anchor, as before.
    let item = text_item_on_page(&styled("Larkspur\nRange", TextFrame::Point), &[]).unwrap();
    assert_eq!(item.text, "Larkspur\nRange");
    // An indent moves every line of area text right.
    let left_of = |node: &ArtNode| layout(node, &[]).unwrap().ink_bounds_pt.unwrap()[0];
    let mut indented = styled(PARAGRAPHS, area());
    edit(&mut indented, |_, _, _, indent| *indent = 24.0);
    let shift = left_of(&indented) - left_of(&styled(PARAGRAPHS, area()));
    assert!((shift - 24.0).abs() < 1.0, "{shift}");
    // Centred point text with a run sits about its anchor.
    let mut centred = styled("Larkspur Range", TextFrame::Point);
    if let ArtKind::Text { align, .. } = &mut centred.kind {
        *align = TextAlign::Center;
    }
    edit(&mut centred, |runs, _, _, _| {
        runs.push(run(
            [9, 14],
            CharProps {
                italic: Some(true),
                ..CharProps::default()
            },
        ));
    });
    let [x0, _, x1, _] = layout(&centred, &[]).unwrap().local_bounds_pt.unwrap();
    assert!((x0 + x1).abs() < 1.0, "{x0} {x1}");
}

#[test]
fn a_tight_box_oversets_styled_lines_and_keeps_the_text() {
    if !helvetica() {
        return;
    }
    let mut node = styled(
        PARAGRAPHS,
        TextFrame::Area {
            w: 200.0,
            h: 40.0,
            inset: 6.0,
            valign: VAlign::Top,
        },
    );
    edit(&mut node, |_, leading, _, _| *leading = Some(18.0));
    let l = layout(&node, &[]).unwrap();
    assert!(l.overset, "{l:?}");
    assert!(l.visible_line_count >= 1 && l.visible_line_count < l.line_count);
    assert_eq!(l.lines.len(), l.visible_line_count);
    assert!(l.visible_glyph_count < l.glyph_count);
    let warning = crate::art_text::overset_warning(&node, &[]).unwrap();
    assert!(warning.contains("lines fit in its box"), "{warning}");
}

#[test]
fn a_style_runs_missing_family_is_reported_not_silent() {
    let mut node = styled("Larkspur Range", TextFrame::Point);
    edit(&mut node, |runs, _, _, _| {
        runs.push(run(
            [9, 14],
            CharProps {
                font: Some("No Such Font Family 4c1d".into()),
                ..CharProps::default()
            },
        ));
    });
    let warning = crate::art_text::substitution_warning(&node, &[]).unwrap();
    assert!(
        warning.contains("its style runs ask for “No Such Font Family 4c1d”"),
        "{warning}"
    );
}
