//! Point text on pages (#845): the layout of a text node, by the shaper map
//! labels use ([`crate::text`]), so what this reports is exactly where the
//! canvas, the PNG and the SVG put the glyphs.
//!
//! [`layout`] gives the lines (as the raster backend breaks them), the box
//! the glyphs take (from the first glyph's origin to the end of the last
//! glyph's advance, and from the font's ascent above the first baseline to
//! its descent below the last, as a label's box is measured), and the face
//! the text is actually set in. When the requested family is not installed
//! the shaper sets the text in the system's fallback face;
//! [`substitution_warning`] says so in words, and the page compiler
//! (`page::compile_page`) puts that on the compiled page's warnings, which a
//! page export reports. Characters the face lacks are drawn from another
//! installed font and are not a substitution (#862 reports per run).

use carto_core::art::text::text_item;
use carto_core::art::{ArtKind, ArtNode, transformed_box};
use carto_core::style::Color;
use serde::Serialize;

use crate::text;

/// One line of a text node as laid out.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TextLine {
    /// The line without its break and trailing whitespace.
    pub text: String,
    /// The line's baseline in the node's own space, y down: the anchor's y
    /// for the first line.
    pub baseline_y_pt: f64,
}

/// A text node laid out by the shared shaper.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TextLayout {
    /// The family the node asks for.
    pub requested_family: String,
    /// The family the glyphs are set in: the requested one when it is
    /// installed, otherwise the system's fallback face. `None` when no face
    /// could be found at all.
    pub resolved_family: Option<String>,
    /// Whether the text is set in another family than the one requested.
    pub substituted: bool,
    /// The lines, top to bottom; a blank line is an empty string.
    pub lines: Vec<TextLine>,
    /// `[min_x, min_y, max_x, max_y]` of the glyphs' box in the node's own
    /// space, in points; `None` when nothing is drawn.
    pub local_bounds_pt: Option<[f64; 4]>,
    /// The same box through the node's transform, on the page.
    pub page_bounds_pt: Option<[f64; 4]>,
    /// `[min_x, min_y, max_x, max_y]` of the ink, the glyph outlines' tight
    /// bounds, through the node's transform, on the page: what a PNG export
    /// inks, to its anti-aliasing. `None` when no glyph has an outline.
    pub ink_bounds_pt: Option<[f64; 4]>,
}

/// The layout of `node` when it is text; `None` for another kind.
pub fn layout(node: &ArtNode) -> Option<TextLayout> {
    let ArtKind::Text {
        content,
        font,
        align,
        tracking_pt,
        anchor,
    } = &node.kind
    else {
        return None;
    };
    let item = text_item(content, font, *align, *tracking_pt, *anchor, Color::BLACK);
    let resolved = text::family(&item);
    let substituted = resolved
        .as_deref()
        .is_none_or(|family| !family.eq_ignore_ascii_case(font.family.trim()));
    let lines = text::lines(&item)
        .into_iter()
        .map(|line| TextLine {
            text: line.text.to_string(),
            baseline_y_pt: anchor[1] + f64::from(line.baseline),
        })
        .collect();
    let local = text::measure(&item).map(|b| {
        [
            anchor[0] + f64::from(b[0]),
            anchor[1] + f64::from(b[1]),
            anchor[0] + f64::from(b[2]),
            anchor[1] + f64::from(b[3]),
        ]
    });
    let ink = text::ink_bounds(&item).map(|b| transformed_box(&node.transform, b.map(f64::from)));
    Some(TextLayout {
        requested_family: font.family.clone(),
        resolved_family: resolved,
        substituted,
        lines,
        local_bounds_pt: local,
        page_bounds_pt: local.map(|b| transformed_box(&node.transform, b)),
        ink_bounds_pt: ink,
    })
}

/// A warning when `node` is drawn text whose requested family is not the
/// one the glyphs are set in: "artwork “Title” (…) asks for the font
/// “Aventa Next”, which is not installed; it is set in “Helvetica”
/// instead". `None` for any other node, and for text that paints nothing
/// (no fill).
pub fn substitution_warning(node: &ArtNode) -> Option<String> {
    node.appearance.fill_paint()?;
    let layout = layout(node)?;
    if !layout.substituted {
        return None;
    }
    let instead = match &layout.resolved_family {
        Some(family) => format!("it is set in “{family}” instead"),
        None => "no installed face can set it".to_string(),
    };
    Some(format!(
        "artwork “{}” ({}) asks for the font “{}”, which is not installed; {instead}",
        node.name, node.id, layout.requested_family
    ))
}

#[cfg(test)]
mod tests {
    use carto_core::art::text::FontSpec;
    use carto_core::art::{Appearance, ArtNode, Paint, TextAlign};

    use super::*;

    fn title(family: &str, content: &str, align: TextAlign) -> ArtNode {
        let mut node = ArtNode::new(
            "Title",
            ArtKind::Text {
                content: content.into(),
                font: FontSpec::new(family, 48.0),
                align,
                tracking_pt: 0.0,
                anchor: [0.0, 0.0],
            },
        );
        node.transform = [1.0, 0.0, 0.0, 1.0, 85.0, 71.0];
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        node
    }

    /// The system default face, as the shaper resolves it.
    fn default_family() -> String {
        let probe = title("No Such Font Family 4c1d", "x", TextAlign::Left);
        layout(&probe).unwrap().resolved_family.unwrap()
    }

    #[test]
    fn a_title_is_laid_out_on_its_anchor_by_the_label_shaper() {
        let node = title("Helvetica", "Larkspur Range", TextAlign::Left);
        let l = layout(&node).unwrap();
        assert_eq!(l.requested_family, "Helvetica");
        if l.substituted {
            eprintln!("skipped: Helvetica is not installed");
            return;
        }
        assert_eq!(l.resolved_family.as_deref(), Some("Helvetica"));
        assert_eq!(
            l.lines,
            [TextLine {
                text: "Larkspur Range".into(),
                baseline_y_pt: 0.0
            }]
        );
        let [x0, y0, x1, y1] = l.local_bounds_pt.unwrap();
        // From the anchor rightwards, ascent above the baseline and descent
        // below it, about a 48 pt em high.
        assert!(x0.abs() < 1e-3, "{x0}");
        assert!(x1 > 200.0 && x1 < 500.0, "{x1}");
        assert!(y0 < -30.0 && y1 > 5.0 && y1 - y0 < 70.0, "{y0} {y1}");
        // The box is what the shared shaper measures for the same item.
        let item = text_item(
            "Larkspur Range",
            &FontSpec::new("Helvetica", 48.0),
            TextAlign::Left,
            0.0,
            [0.0, 0.0],
            Color::BLACK,
        );
        let quads = text::text_quads(&item);
        let last = quads.last().unwrap();
        assert!((f64::from(last[1][0]) - x1).abs() < 1e-3);
        assert_eq!(
            l.page_bounds_pt.unwrap(),
            [x0 + 85.0, y0 + 71.0, x1 + 85.0, y1 + 71.0]
        );
        assert!(substitution_warning(&node).is_none());
        // The ink sits inside the layout box, and reaches above the
        // baseline by about a cap height.
        let [i0, i1, i2, i3] = l.ink_bounds_pt.unwrap();
        let [p0, p1, p2, p3] = l.page_bounds_pt.unwrap();
        assert!(
            i0 >= p0 - 1.0 && i2 <= p2 + 1.0 && i1 >= p1 && i3 <= p3,
            "{i0} {i1} {i2} {i3}"
        );
        assert!(i1 < 71.0 - 30.0 && i3 > 71.0, "{i1} {i3}: the g descends");
    }

    #[test]
    fn alignment_and_line_breaks_move_the_lines_about_the_anchor() {
        let left = layout(&title("Helvetica", "Larkspur", TextAlign::Left)).unwrap();
        let width = left.local_bounds_pt.unwrap()[2];
        for (align, start) in [
            (TextAlign::Center, -width / 2.0),
            (TextAlign::Right, -width),
        ] {
            let b = layout(&title("Helvetica", "Larkspur", align))
                .unwrap()
                .local_bounds_pt
                .unwrap();
            assert!((b[0] - start).abs() < 1e-2, "{align}: {b:?}");
        }
        let two = layout(&title("Helvetica", "Larkspur\nRange", TextAlign::Left)).unwrap();
        assert_eq!(two.lines.len(), 2);
        assert_eq!(two.lines[0].baseline_y_pt, 0.0);
        let gap = two.lines[1].baseline_y_pt;
        assert!(gap > 40.0 && gap < 80.0, "a line about an em below: {gap}");
        let b = two.local_bounds_pt.unwrap();
        assert!(b[3] > gap, "the box reaches below the second baseline");
    }

    #[test]
    fn an_unknown_family_is_set_in_the_fallback_and_named_as_substituted() {
        let node = title("Aventa Next 4c1d", "Larkspur Range", TextAlign::Left);
        let l = layout(&node).unwrap();
        assert!(l.substituted);
        assert_eq!(l.resolved_family, Some(default_family()));
        assert!(l.local_bounds_pt.is_some(), "still drawn");
        let warning = substitution_warning(&node).unwrap();
        assert!(
            warning.contains("asks for the font “Aventa Next 4c1d”, which is not installed"),
            "{warning}"
        );
        assert!(warning.contains(&node.id.to_string()), "{warning}");
        assert!(
            warning.contains(&format!("“{}”", default_family())),
            "{warning}"
        );
        // Text that paints nothing is not drawn, so nothing was substituted.
        let mut unpainted = node.clone();
        unpainted.appearance = Appearance::none();
        assert!(substitution_warning(&unpainted).is_none());
        // The family is compared without regard to case or outer spaces.
        let lower = title(" helvetica ", "x", TextAlign::Left);
        if !layout(&title("Helvetica", "x", TextAlign::Left))
            .unwrap()
            .substituted
        {
            assert!(!layout(&lower).unwrap().substituted);
        }
        // Not text: no layout.
        let rect = ArtNode::new(
            "Box",
            ArtKind::Rect {
                w: 1.0,
                h: 1.0,
                corner: 0.0,
            },
        );
        assert!(layout(&rect).is_none() && substitution_warning(&rect).is_none());
    }
}
