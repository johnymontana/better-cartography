//! Text as outlines (#862): the glyphs a text node draws, as the subpaths
//! of one path artwork in the node's own space, so a path with the text's
//! transform and fill draws what the text draws, with no font.
//!
//! The glyphs are the ones every output draws ([`crate::art_text`]'s
//! layout, placed by [`crate::text::pdf_runs`], outlined by
//! [`crate::text::run_outlines`]): an area text's overset lines and a path
//! text's glyphs off its path are not drawn, so they are not outlined.
//! Lines stay lines; a quadratic is raised to the cubic it equals; a conic
//! (which no glyph outline has, but Skia paths can) becomes quadratics as
//! the SVG writer converts it (`svg::display_path`). Glyph outlines are
//! filled by the non-zero rule, as fonts draw them.

use carto_core::art::path::{PathNode, Subpath};
use carto_core::art::{ArtKind, ArtNode};
use carto_core::display_list::{Path, PathCmd};

/// The subpaths of `node`'s glyph outlines among its page's `items`, in its
/// own space; empty when nothing of it is drawn or no glyph has an outline
/// (only spaces). `None` when `node` is not text.
pub fn text_outline(node: &ArtNode, items: &[ArtNode]) -> Option<Vec<Subpath>> {
    if !matches!(node.kind, ArtKind::Text { .. }) {
        return None;
    }
    let Some(item) = crate::art_text::drawn_text(node, items) else {
        return Some(Vec::new());
    };
    let runs = crate::text::pdf_runs(&item);
    let outlines =
        crate::text::run_outlines(&runs, &mut |_| Ok(())).expect("unlimited glyph path admission");
    let mut subpaths = Vec::new();
    let mut next_id = 1;
    for outline in &outlines {
        subpaths.extend(subpaths_of(
            &crate::svg::display_path(outline),
            &mut next_id,
        ));
    }
    Some(subpaths)
}

/// `path` as Bézier subpaths (see the module documentation), node ids
/// numbered on from `next_id`. A subpath of fewer than two nodes (a lone
/// move) draws nothing and is left out.
pub(crate) fn subpaths_of(path: &Path, next_id: &mut u32) -> Vec<Subpath> {
    let mut out = Vec::new();
    let mut current: Vec<PathNode> = Vec::new();
    let mut start = [0.0f64; 2];
    let node = |p: [f64; 2], next_id: &mut u32| {
        let n = PathNode::corner(*next_id, p);
        *next_id += 1;
        n
    };
    let finish = |nodes: &mut Vec<PathNode>, closed: bool, out: &mut Vec<Subpath>| {
        let mut nodes = std::mem::take(nodes);
        if closed && nodes.len() > 2 {
            // A contour that returns to its start ends on a node on the
            // first: the closing segment is that last segment, so the
            // last node goes and its incoming handle is the first's.
            let (first, last) = (nodes[0].p, nodes[nodes.len() - 1].p);
            if first == last {
                let last = nodes.pop().expect("more than two nodes");
                nodes[0].in_handle = last.in_handle;
            }
        }
        if nodes.len() >= 2 {
            out.push(Subpath { closed, nodes });
        }
    };
    let f = |p: [f32; 2]| p.map(f64::from);
    for cmd in &path.commands {
        match *cmd {
            PathCmd::MoveTo(p) => {
                finish(&mut current, false, &mut out);
                start = f(p);
                current.push(node(start, next_id));
            }
            PathCmd::Close => finish(&mut current, true, &mut out),
            PathCmd::LineTo(p) | PathCmd::QuadTo(_, p) | PathCmd::CubicTo(_, _, p) => {
                // A segment after a close starts at the last move's point.
                if current.is_empty() {
                    current.push(node(start, next_id));
                }
                let p0 = current.last().expect("a current point").p;
                let p = f(p);
                let mut end = node(p, next_id);
                let handles = match *cmd {
                    PathCmd::QuadTo(c, _) => {
                        // The cubic a quadratic equals: c1 = p0 + 2/3 (c − p0),
                        // c2 = p + 2/3 (c − p).
                        let c = f(c);
                        let lerp = |a: [f64; 2]| {
                            [
                                a[0] + 2.0 / 3.0 * (c[0] - a[0]),
                                a[1] + 2.0 / 3.0 * (c[1] - a[1]),
                            ]
                        };
                        Some((lerp(p0), lerp(p)))
                    }
                    PathCmd::CubicTo(c1, c2, _) => Some((f(c1), f(c2))),
                    _ => None,
                };
                if let Some((c1, c2)) = handles {
                    current.last_mut().expect("a current point").out_handle = Some(c1);
                    end.in_handle = Some(c2);
                }
                current.push(end);
            }
        }
    }
    finish(&mut current, false, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use carto_core::art::path::{Segment, to_ir_path};
    use carto_core::art::text::FontSpec;
    use carto_core::art::{Appearance, FillRule, Paint, TextAlign, TextFrame};
    use carto_core::style::Color;

    use super::*;

    #[test]
    fn lines_stay_lines_quads_become_equal_cubics_and_closing_nodes_merge() {
        let mut path = Path::new();
        path.move_to([0.0, 0.0]);
        path.line_to([10.0, 0.0]);
        path.quad_to([10.0, 10.0], [0.0, 10.0]);
        path.line_to([0.0, 0.0]);
        path.close();
        // A segment after a close starts at the move's point; a lone move
        // is left out.
        path.line_to([5.0, -5.0]);
        path.move_to([50.0, 50.0]);
        let mut id = 1;
        let subpaths = subpaths_of(&path, &mut id);
        assert_eq!(subpaths.len(), 2, "{subpaths:?}");
        let ring = &subpaths[0];
        assert!(ring.closed);
        assert_eq!(
            ring.nodes.len(),
            3,
            "the node back on the start merges into it"
        );
        let segments: Vec<Segment> = ring.segments().collect();
        assert_eq!(
            segments,
            [
                Segment::Line([0.0, 0.0], [10.0, 0.0]),
                Segment::Cubic(
                    [10.0, 0.0],
                    [10.0, 2.0 / 3.0 * 10.0],
                    [2.0 / 3.0 * 10.0, 10.0],
                    [0.0, 10.0]
                ),
                Segment::Line([0.0, 10.0], [0.0, 0.0]),
            ]
        );
        let open = &subpaths[1];
        assert!(!open.closed);
        assert_eq!(open.nodes[0].p, [0.0, 0.0]);
        assert_eq!(open.nodes[1].p, [5.0, -5.0]);
        // Node ids run on across subpaths, unique.
        let ids: Vec<u32> = (subpaths.iter())
            .flat_map(|s| s.nodes.iter().map(|n| n.id))
            .collect();
        assert_eq!(ids, [1, 2, 3, 5, 6]);
        carto_core::art::path::validate_subpaths(&subpaths).unwrap();
    }

    #[test]
    fn a_title_outlines_to_the_glyph_paths_the_text_draws() {
        let mut node = ArtNode::new(
            "Title",
            ArtKind::Text {
                content: "Larkspur".into(),
                font: FontSpec::new("Helvetica", 48.0),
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
        let subpaths = text_outline(&node, &[]).unwrap();
        // Eight letters, an "a" and "p" with counters: more contours than
        // letters.
        assert!(subpaths.len() > 8, "{}", subpaths.len());
        assert!(subpaths.iter().all(|s| s.closed));
        // The outline's bounds are the text's ink.
        let ink = crate::art_text::layout(&node, &[])
            .unwrap()
            .ink_bounds_pt
            .unwrap();
        let ir = to_ir_path(&subpaths, FillRule::Nonzero);
        let b = carto_core::art::path::bounds(&subpaths, &carto_core::art::IDENTITY);
        for (got, want) in b.iter().zip(&ink) {
            assert!((got - want).abs() < 0.05, "{b:?} vs {ink:?}");
        }
        assert!(!ir.commands.is_empty());
        // Not text: none.
        let rect = ArtNode::new(
            "R",
            ArtKind::Rect {
                w: 1.0,
                h: 1.0,
                corner: 0.0,
            },
        );
        assert!(text_outline(&rect, &[]).is_none());
    }
}
