//! Text on pages (#845, #851): the layout of a text node, by the shaper map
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
//!
//! # Area and path text (#851)
//!
//! One function, [`drawn_item`], sets every frame and is what the page
//! compiler draws and what [`layout`] measures, so the two cannot differ:
//!
//! - **Point** text is `carto_core::art::text::text_item` at its anchor.
//! - **Area** text is broken into lines no wider than its box less its
//!   inset ([`crate::text::wrap`], the label shaper with a wrap width). The
//!   lines whose descent stays inside the box's height less its inset are
//!   visible, the rest overset; the visible lines move to the top, centre or
//!   bottom of the box (`valign`) and are drawn as **one** display-list
//!   [`TextItem`] whose text is the visible lines joined by `\n`. Laid out
//!   unwrapped, that item sets the same lines at the same baselines, so the
//!   SVG writer's `<tspan>`s, the raster backend and the canvas draw area
//!   text exactly as they draw multi-line point text, with no new backend
//!   code. Overset lines stay in the content and are not drawn.
//! - **Path** text is one [`TextItem`] whose [`TextItem::path`] is the path
//!   artwork's outline, mapped into the text's own space (the text's
//!   inverse page transform after the path's page transform; either may be
//!   inside a group, #855), from `[offset, 0]`; the
//!   node's `align` says which end of the text is at the offset. A glyph
//!   whose middle is off the path is not drawn (`crate::text::on_path`) and
//!   makes the text overset. A path that is not on the page leaves the text
//!   undrawn and overset; [`overset_warning`] says so.
//!
//! Every function here takes the text node at its page transform (a node
//! inside a group placed through its groups, #855) and its page's top-level
//! items, in whose tree the path is found.
//!
//! The text's colour does not change where it goes, so [`layout`] sets a
//! black item and the page compiler one in the node's fill.

use carto_core::art::attribution::as_point_text;
use carto_core::art::group::find_placed;
use carto_core::art::path::to_ir_path;
use carto_core::art::text::text_item;
use carto_core::art::transform::{compose, invert};
use carto_core::art::{
    ArtId, ArtKind, ArtNode, TextAlign, TextFrame, VAlign, apply_transform, transformed_box,
};
use carto_core::display_list::{Path, PathCmd, TextItem};
use carto_core::style::Color;
use serde::Serialize;

use crate::text;

/// One line of a text node as laid out.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TextLine {
    /// The line without its break and trailing whitespace.
    pub text: String,
    /// The line's baseline, y down: in the node's own space for point and
    /// area text (the anchor's y for point text's first line); for path
    /// text, how far below the path it is set.
    pub baseline_y_pt: f64,
}

/// How a laid-out text is set: `point`, `area` or `on_path`, its
/// `TextFrame`'s type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayoutFrame {
    Point,
    Area,
    OnPath,
}

/// One glyph as drawn, on the page.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PlacedGlyph {
    /// The glyph's id in its run's face.
    pub glyph_id: u16,
    /// Its origin (on its baseline, at its start) on the page, in points.
    pub origin_pt: [f64; 2],
    /// The angle of its baseline on the page, in degrees, clockwise (y
    /// down): 0 for straight text in an unturned node.
    pub angle_deg: f64,
}

/// Glyphs drawn in one face, in drawing order.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct GlyphRun {
    /// The family of the face the glyphs are in (a fallback face's for
    /// characters the requested one lacks).
    pub family: String,
    pub size_pt: f64,
    pub glyphs: Vec<PlacedGlyph>,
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
    /// Point, area or path text (#851).
    pub frame: LayoutFrame,
    /// Whether some of the text is not drawn because its box or path does
    /// not hold it, or its path is not on the page (#851). The text is kept
    /// in full either way. Point text is never overset.
    pub overset: bool,
    /// The lines that are drawn, top to bottom; a blank line is an empty
    /// string. Overset lines of area text are left out.
    pub lines: Vec<TextLine>,
    /// How many lines the content is set in: with an area text's wrapping,
    /// overset lines included.
    pub line_count: usize,
    /// How many of them are drawn: all for point text, those in the box for
    /// area text, those with a glyph on the path for path text.
    pub visible_line_count: usize,
    /// Height that fits all wrapped lines with the current width, style and insets.
    #[serde(skip)]
    pub required_box_height_pt: Option<f64>,
    /// How many glyphs the content is shaped into, and how many are drawn.
    pub glyph_count: usize,
    pub visible_glyph_count: usize,
    /// The glyphs drawn, run by run, where the canvas, PNG and SVG draw
    /// them (#851): what the frozen `text_position` tolerance compares.
    /// Not serialized: one object per glyph would put an ordinary
    /// paragraph's `art.text.get` and `art.text_layout.get` results past
    /// the agent's 8192-byte result limit; the export agreement tests read
    /// it from the struct.
    #[serde(skip)]
    pub glyph_runs: Vec<GlyphRun>,
    /// `[min_x, min_y, max_x, max_y]` in the node's own space, in points:
    /// the glyphs' box for point and path text, the box itself for area
    /// text; `None` when nothing is drawn (and for area text never).
    pub local_bounds_pt: Option<[f64; 4]>,
    /// The same box through the node's transform, on the page.
    pub page_bounds_pt: Option<[f64; 4]>,
    /// `[min_x, min_y, max_x, max_y]` of the ink, the glyph outlines' tight
    /// bounds, through the node's transform, on the page: what a PNG export
    /// inks, to its anti-aliasing. `None` when no glyph has an outline.
    pub ink_bounds_pt: Option<[f64; 4]>,
}

/// What [`drawn_item`] sets: the item drawn (if any) and the counts that
/// tell overset text from text that fits. Styled text (#867,
/// [`crate::art_text_runs`]) is drawn as `segments` instead of one `item`.
pub(crate) struct Drawn {
    pub(crate) item: Option<TextItem>,
    /// The item's origin, exactly (the item holds it as `f32`).
    pub(crate) origin: [f64; 2],
    pub(crate) frame: LayoutFrame,
    pub(crate) line_count: usize,
    pub(crate) visible_line_count: usize,
    pub(crate) required_box_height_pt: Option<f64>,
    pub(crate) glyph_count: usize,
    pub(crate) visible_glyph_count: usize,
    /// The box of area text.
    pub(crate) area: Option<[f64; 4]>,
    /// The path id of path text whose path is not on the page.
    pub(crate) missing_path: Option<ArtId>,
    /// Styled text's pieces, one per line and run (#867); empty otherwise.
    pub(crate) segments: Vec<Segment>,
    /// Styled text's drawn lines (#867); `None` when they are `item`'s.
    pub(crate) lines: Option<Vec<TextLine>>,
}

/// One piece of styled text (#867): a left-aligned item in the text's own
/// space, filled with the run's colour when it sets one.
pub(crate) struct Segment {
    pub(crate) item: TextItem,
    /// The item's origin, exactly.
    pub(crate) origin: [f64; 2],
    pub(crate) fill: Option<carto_core::color::ColorValue>,
}

impl Drawn {
    /// An area text whose lines do not all fit, a path text whose glyphs do
    /// not all fit on its path or whose path is gone.
    fn overset(&self) -> bool {
        match self.frame {
            LayoutFrame::Point => false,
            LayoutFrame::Area => self.visible_line_count < self.line_count,
            LayoutFrame::OnPath => {
                self.missing_path.is_some() || self.visible_glyph_count < self.glyph_count
            }
        }
    }
}

fn glyphs(item: &TextItem) -> usize {
    text::shape(item).iter().map(|r| r.glyphs.len()).sum()
}

/// `path` with every point mapped through `t`.
fn map_path(path: &Path, t: &[f64; 6]) -> Path {
    let map = |p: [f32; 2]| apply_transform(t, p.map(f64::from)).map(|v| v as f32);
    Path {
        commands: (path.commands.iter())
            .map(|c| match *c {
                PathCmd::MoveTo(p) => PathCmd::MoveTo(map(p)),
                PathCmd::LineTo(p) => PathCmd::LineTo(map(p)),
                PathCmd::QuadTo(c, p) => PathCmd::QuadTo(map(c), map(p)),
                PathCmd::CubicTo(c1, c2, p) => PathCmd::CubicTo(map(c1), map(c2), map(p)),
                PathCmd::Close => PathCmd::Close,
            })
            .collect(),
        fill_rule: path.fill_rule,
    }
}

/// Set `node` in `color` among the page's `items` (which a path text's
/// path is found in): the shared layout every output draws (see the module
/// documentation). `None` when `node` is not text.
fn drawn_item(node: &ArtNode, items: &[ArtNode], color: Color) -> Option<Drawn> {
    // An attribution block (#884) is the point text of its credits.
    if matches!(node.kind, ArtKind::Attribution { .. }) {
        return drawn_item(&as_point_text(node)?, items, color);
    }
    // Style runs, leading, spacing or an indent take the paragraph layout
    // (#867); everything else is set exactly as before.
    if carto_core::art::text::is_styled(&node.kind) {
        return crate::art_text_runs::drawn(node, color);
    }
    let ArtKind::Text {
        content,
        font,
        align,
        tracking_pt,
        anchor,
        frame,
        ..
    } = &node.kind
    else {
        return None;
    };
    let item = |at: [f64; 2]| text_item(content, font, *align, *tracking_pt, at, color);
    match frame {
        TextFrame::Point => {
            let point = item(*anchor);
            let lines = text::lines(&point).len();
            let count = glyphs(&point);
            Some(Drawn {
                item: Some(point),
                origin: *anchor,
                frame: LayoutFrame::Point,
                line_count: lines,
                visible_line_count: lines,
                required_box_height_pt: None,
                glyph_count: count,
                visible_glyph_count: count,
                area: None,
                missing_path: None,
                segments: Vec::new(),
                lines: None,
            })
        }
        TextFrame::Area {
            w,
            h,
            inset,
            valign,
        } => {
            let [ax, ay] = *anchor;
            let full = item([0.0, 0.0]);
            let wrapped = text::wrap(&full, (w - 2.0 * inset) as f32);
            let room = h - 2.0 * inset;
            let ascent = wrapped.first().map_or(0.0, |l| f64::from(l.ascent));
            // The visible lines are those, from the top, whose descent stays
            // in the box; a line that does not fit hides every line below.
            let bottom = |l: &text::WrappedLine| ascent + f64::from(l.baseline + l.descent);
            let visible = wrapped
                .iter()
                .take_while(|l| bottom(l) <= room + 1e-6)
                .count();
            let mut origin = [ax, ay];
            let drawn = (visible > 0).then(|| {
                let block = bottom(&wrapped[visible - 1]);
                let free = room - block;
                let shift = match valign {
                    VAlign::Top => 0.0,
                    VAlign::Center => free / 2.0,
                    VAlign::Bottom => free,
                };
                let x = match align {
                    TextAlign::Left => ax + inset,
                    TextAlign::Center => ax + w / 2.0,
                    TextAlign::Right => ax + w - inset,
                };
                let shown: Vec<&str> = wrapped[..visible].iter().map(|l| l.text).collect();
                origin = [x, ay + inset + shift + ascent];
                TextItem {
                    text: shown.join("\n"),
                    ..item(origin)
                }
            });
            // The glyphs of the content up to the last visible line, the
            // spaces the wrapping leaves at line ends included.
            let visible_glyphs = match visible {
                0 => 0,
                n => glyphs(&TextItem {
                    text: content[..wrapped[n - 1].end].to_string(),
                    ..full.clone()
                }),
            };
            Some(Drawn {
                origin,
                frame: LayoutFrame::Area,
                line_count: wrapped.len(),
                visible_line_count: visible,
                required_box_height_pt: wrapped.last().map(|l| bottom(l) + 2.0 * inset),
                glyph_count: glyphs(&full),
                visible_glyph_count: visible_glyphs,
                item: drawn,
                area: Some([ax, ay, ax + w, ay + h]),
                missing_path: None,
                segments: Vec::new(),
                lines: None,
            })
        }
        TextFrame::OnPath { path, offset } => {
            let straight = item([*offset, 0.0]);
            // The path anywhere in the page's tree, at its page transform
            // (#855); `node` is at its own page transform.
            let target = find_placed(items, *path).and_then(|(n, t)| match &n.kind {
                ArtKind::Path {
                    subpaths,
                    fill_rule,
                } => Some((t, subpaths, fill_rule)),
                _ => None,
            });
            let into_text = invert(&node.transform);
            let (Some((target, subpaths, fill_rule)), Some(into_text)) = (target, into_text) else {
                return Some(Drawn {
                    origin: [*offset, 0.0],
                    frame: LayoutFrame::OnPath,
                    line_count: text::lines(&straight).len(),
                    visible_line_count: 0,
                    required_box_height_pt: None,
                    glyph_count: glyphs(&straight),
                    visible_glyph_count: 0,
                    item: None,
                    area: None,
                    missing_path: Some(*path),
                    segments: Vec::new(),
                    lines: None,
                });
            };
            let outline = to_ir_path(subpaths, *fill_rule);
            let on_path = TextItem {
                path: Some(map_path(&outline, &compose(&into_text, &target))),
                ..straight
            };
            let fit = text::path_fit(&on_path).expect("a text on a path");
            Some(Drawn {
                origin: [*offset, 0.0],
                frame: LayoutFrame::OnPath,
                line_count: text::lines(&on_path).len(),
                visible_line_count: fit.lines_drawn,
                required_box_height_pt: None,
                glyph_count: fit.glyphs,
                visible_glyph_count: fit.placed,
                item: (fit.placed > 0).then_some(on_path),
                area: None,
                missing_path: None,
                segments: Vec::new(),
                lines: None,
            })
        }
    }
}

/// The display-list text item that draws `node` among the page's `items`,
/// in the node's own space and coloured by its fill: what the page compiler
/// puts under the node's transform. `None` when `node` is not text, has no
/// fill, or nothing of it is drawn (an area text whose first line does not
/// fit, a path text off its path or without one).
pub fn text_item_on_page(node: &ArtNode, items: &[ArtNode]) -> Option<TextItem> {
    let fill = node.appearance.fill_ir_paint()?;
    // The paint tagged with a CMYK or spot value for PDF (#868).
    (drawn_item(node, items, fill.color)?.item).map(|t| TextItem { paint: fill, ..t })
}

/// Every display-list text item that draws `node` among the page's
/// `items`, in the node's own space: [`text_item_on_page`]'s one item, or
/// styled text's pieces (#867), each filled with its run's colour (tagged
/// for PDF as the text's fill is, #868) or the text's. Empty when nothing
/// is drawn or the text has no fill.
pub fn text_items_on_page(node: &ArtNode, items: &[ArtNode]) -> Vec<TextItem> {
    let Some(fill) = node.appearance.fill_ir_paint() else {
        return Vec::new();
    };
    let Some(drawn) = drawn_item(node, items, fill.color) else {
        return Vec::new();
    };
    let one = drawn.item.map(|t| TextItem {
        paint: fill.clone(),
        ..t
    });
    let pieces = drawn.segments.into_iter().map(|s| TextItem {
        paint: match &s.fill {
            Some(value) => carto_core::display_list::Paint {
                overprint: fill.overprint,
                ..carto_core::display_list::Paint::tagged(Color::from(value), value)
            },
            None => fill.clone(),
        },
        ..s.item
    });
    one.into_iter().chain(pieces).collect()
}

/// The display-list text item `node` draws among the page's `items`, in
/// its own space, in black whatever its fill: what the font report and
/// outlining (#862) read. `None` for another kind or when nothing is drawn.
pub(crate) fn drawn_text(node: &ArtNode, items: &[ArtNode]) -> Option<TextItem> {
    drawn_item(node, items, Color::BLACK)?.item
}

/// The layout of `node` among the page's `items` (a path text's path is
/// one of them) when it is text or an attribution block with something to
/// say; `None` for another kind.
pub fn layout(node: &ArtNode, items: &[ArtNode]) -> Option<TextLayout> {
    // An attribution block (#884) lays out as the point text of its
    // credits; one with nothing to say has no layout.
    if matches!(node.kind, ArtKind::Attribution { .. }) {
        return layout(&as_point_text(node)?, items);
    }
    let ArtKind::Text { font, .. } = &node.kind else {
        return None;
    };
    let drawn = drawn_item(node, items, Color::BLACK)?;
    // The face is the item's whether or not anything is drawn.
    let face = text_item("x", font, TextAlign::Left, 0.0, [0.0, 0.0], Color::BLACK);
    let resolved = text::family(&face);
    let substituted = resolved
        .as_deref()
        .is_none_or(|family| !family.eq_ignore_ascii_case(font.family.trim()));
    let overset = drawn.overset();
    let mut glyph_runs = drawn
        .item
        .as_ref()
        .map_or_else(Vec::new, |item| glyph_runs(item, &node.transform));
    for s in &drawn.segments {
        glyph_runs.extend(self::glyph_runs(&s.item, &node.transform));
    }
    let (lines, glyph_box, ink) = match &drawn.item {
        // Styled text (#867): the pieces' boxes and ink together.
        None if drawn.lines.is_some() => {
            let (glyph_box, ink) = segment_bounds(&drawn.segments, &node.transform);
            (drawn.lines.clone().unwrap_or_default(), glyph_box, ink)
        }
        None => (Vec::new(), None, None),
        Some(item) => {
            // Point and area text's baselines in the node's space; path
            // text's below its path.
            let base = match drawn.frame {
                LayoutFrame::OnPath => 0.0,
                LayoutFrame::Point | LayoutFrame::Area => drawn.origin[1],
            };
            let lines = text::lines(item)
                .into_iter()
                .map(|line| TextLine {
                    text: line.text.to_string(),
                    baseline_y_pt: base + f64::from(line.baseline),
                })
                .collect();
            let glyph_box = match drawn.frame {
                LayoutFrame::OnPath => {
                    let quads = text::text_quads(item);
                    quads.iter().flatten().fold(None, |b: Option<[f64; 4]>, p| {
                        let [x, y] = p.map(f64::from);
                        Some(match b {
                            None => [x, y, x, y],
                            Some(b) => [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)],
                        })
                    })
                }
                // The straight box around the origin, as #845 measures it.
                LayoutFrame::Point | LayoutFrame::Area => text::measure(item).map(|b| {
                    let [ox, oy] = drawn.origin;
                    [
                        ox + f64::from(b[0]),
                        oy + f64::from(b[1]),
                        ox + f64::from(b[2]),
                        oy + f64::from(b[3]),
                    ]
                }),
            };
            let ink =
                text::ink_bounds(item).map(|b| transformed_box(&node.transform, b.map(f64::from)));
            (
                lines,
                glyph_box.filter(|b| b.iter().all(|v| v.is_finite())),
                ink,
            )
        }
    };
    let local = drawn.area.or(glyph_box);
    Some(TextLayout {
        requested_family: font.family.clone(),
        resolved_family: resolved,
        substituted,
        frame: drawn.frame,
        overset,
        lines,
        line_count: drawn.line_count,
        visible_line_count: drawn.visible_line_count,
        required_box_height_pt: drawn.required_box_height_pt,
        glyph_count: drawn.glyph_count,
        visible_glyph_count: drawn.visible_glyph_count,
        glyph_runs,
        local_bounds_pt: local,
        page_bounds_pt: local.map(|b| transformed_box(&node.transform, b)),
        ink_bounds_pt: ink,
    })
}

/// The union of `segments`' boxes in the text's own space (each measured
/// as [`layout`] measures one item, about its origin) and of their ink on
/// the page through `transform` (#867).
fn segment_bounds(
    segments: &[Segment],
    transform: &[f64; 6],
) -> (Option<[f64; 4]>, Option<[f64; 4]>) {
    let union = |a: Option<[f64; 4]>, b: [f64; 4]| {
        Some(match a {
            None => b,
            Some(a) => [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ],
        })
    };
    let mut glyph_box = None;
    let mut ink = None;
    for s in segments {
        if let Some(b) = text::measure(&s.item) {
            let [ox, oy] = s.origin;
            let b = [
                ox + f64::from(b[0]),
                oy + f64::from(b[1]),
                ox + f64::from(b[2]),
                oy + f64::from(b[3]),
            ];
            glyph_box = union(glyph_box, b);
        }
        if let Some(b) = text::ink_bounds(&s.item) {
            ink = union(ink, transformed_box(transform, b.map(f64::from)));
        }
    }
    (glyph_box.filter(|b| b.iter().all(|v| v.is_finite())), ink)
}

/// The glyphs `item` draws, mapped onto the page through `transform`.
fn glyph_runs(item: &TextItem, transform: &[f64; 6]) -> Vec<GlyphRun> {
    let [a, b, c, d, ..] = *transform;
    text::placed_glyphs(item)
        .into_iter()
        .map(|(font, glyphs)| GlyphRun {
            family: font.typeface().family_name(),
            size_pt: f64::from(font.size()),
            glyphs: glyphs
                .into_iter()
                .map(|(glyph_id, m)| {
                    let origin = [f64::from(m.translate_x()), f64::from(m.translate_y())];
                    // The baseline's direction, glyph space's x axis.
                    let [dx, dy] = [f64::from(m.scale_x()), f64::from(m.skew_y())];
                    let (px, py) = (a * dx + c * dy, b * dx + d * dy);
                    PlacedGlyph {
                        glyph_id,
                        origin_pt: apply_transform(transform, origin),
                        angle_deg: py.atan2(px).to_degrees(),
                    }
                })
                .collect(),
        })
        .collect()
}

/// A warning when `node` is drawn text whose requested family is not the
/// one the glyphs are set in: "artwork “Title” (…) asks for the font
/// “Aventa Next”, which is not installed; it is set in “Helvetica”
/// instead". `None` for any other node, and for text that paints nothing
/// (no fill).
pub fn substitution_warning(node: &ArtNode, items: &[ArtNode]) -> Option<String> {
    node.appearance.fill_paint()?;
    let layout = layout(node, items)?;
    // A style run's family (#867) is reported too, never silently.
    let runs: Vec<String> = crate::art_text_runs::run_families(node)
        .into_iter()
        .filter(|family| {
            let probe = text_item(
                "x",
                &carto_core::art::FontSpec::new(family.clone(), 12.0),
                TextAlign::Left,
                0.0,
                [0.0, 0.0],
                Color::BLACK,
            );
            text::family(&probe).is_none_or(|f| !f.eq_ignore_ascii_case(family.trim()))
        })
        .map(|family| format!("“{family}”"))
        .collect();
    let in_runs = match runs.as_slice() {
        [] => String::new(),
        _ => format!(
            "; its style runs ask for {}, which {} not installed and {} set in the fallback face",
            runs.join(", "),
            if runs.len() == 1 { "is" } else { "are" },
            if runs.len() == 1 { "is" } else { "are" },
        ),
    };
    if !layout.substituted {
        if in_runs.is_empty() {
            return None;
        }
        return Some(format!(
            "artwork “{}” ({}) is set in “{}”{in_runs}",
            node.name, node.id, layout.requested_family
        ));
    }
    let instead = match &layout.resolved_family {
        Some(family) => format!("it is set in “{family}” instead"),
        None => "no installed face can set it".to_string(),
    };
    Some(format!(
        "artwork “{}” ({}) asks for the font “{}”, which is not installed; {instead}{in_runs}",
        node.name, node.id, layout.requested_family
    ))
}

/// A warning when `node` is filled text that is overset (#851): what is
/// not drawn, and that its text is kept. `None` for any other node, for
/// text that fits and for text that paints nothing.
pub fn overset_warning(node: &ArtNode, items: &[ArtNode]) -> Option<String> {
    node.appearance.fill_paint()?;
    let drawn = drawn_item(node, items, Color::BLACK)?;
    if !drawn.overset() {
        return None;
    }
    let what = match (drawn.frame, drawn.missing_path) {
        (_, Some(path)) => format!(
            "is set on the path {path}, which is not on its page, so none of its text is drawn"
        ),
        (LayoutFrame::OnPath, None) => format!(
            "is overset: {} of its {} glyphs fit on its path",
            drawn.visible_glyph_count, drawn.glyph_count
        ),
        (LayoutFrame::Area | LayoutFrame::Point, None) => format!(
            "is overset: {} of its {} lines fit in its box",
            drawn.visible_line_count, drawn.line_count
        ),
    };
    Some(format!(
        "artwork “{}” ({}) {what}; the text is kept",
        node.name, node.id
    ))
}

#[cfg(test)]
mod tests {
    use carto_core::art::text::FontSpec;
    use carto_core::art::{Appearance, ArtNode, Paint, TextAlign};
    use carto_core::display_list::PathCmd;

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
        node.transform = [1.0, 0.0, 0.0, 1.0, 85.0, 71.0];
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        node
    }

    /// The system default face, as the shaper resolves it.
    fn default_family() -> String {
        let probe = title("No Such Font Family 4c1d", "x", TextAlign::Left);
        layout(&probe, &[]).unwrap().resolved_family.unwrap()
    }

    #[test]
    fn a_title_is_laid_out_on_its_anchor_by_the_label_shaper() {
        let node = title("Helvetica", "Larkspur Range", TextAlign::Left);
        let l = layout(&node, &[]).unwrap();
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
        assert!(substitution_warning(&node, &[]).is_none());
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
        let left = layout(&title("Helvetica", "Larkspur", TextAlign::Left), &[]).unwrap();
        let width = left.local_bounds_pt.unwrap()[2];
        for (align, start) in [
            (TextAlign::Center, -width / 2.0),
            (TextAlign::Right, -width),
        ] {
            let b = layout(&title("Helvetica", "Larkspur", align), &[])
                .unwrap()
                .local_bounds_pt
                .unwrap();
            assert!((b[0] - start).abs() < 1e-2, "{align}: {b:?}");
        }
        let two = layout(&title("Helvetica", "Larkspur\nRange", TextAlign::Left), &[]).unwrap();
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
        let l = layout(&node, &[]).unwrap();
        assert!(l.substituted);
        assert_eq!(l.resolved_family, Some(default_family()));
        assert!(l.local_bounds_pt.is_some(), "still drawn");
        let warning = substitution_warning(&node, &[]).unwrap();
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
        assert!(substitution_warning(&unpainted, &[]).is_none());
        // The family is compared without regard to case or outer spaces.
        let lower = title(" helvetica ", "x", TextAlign::Left);
        if !layout(&title("Helvetica", "x", TextAlign::Left), &[])
            .unwrap()
            .substituted
        {
            assert!(!layout(&lower, &[]).unwrap().substituted);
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
        assert!(layout(&rect, &[]).is_none() && substitution_warning(&rect, &[]).is_none());
    }

    const PARAGRAPHS: &str = "Larkspur Range is a long ridge of granite peaks. Its passes are \
        high and its lakes are cold.\n\nThe second paragraph wraps too, and keeps going.";

    fn boxed(content: &str, w: f64, h: f64, inset: f64, valign: VAlign) -> ArtNode {
        let mut node = title("Helvetica", content, TextAlign::Left);
        let ArtKind::Text { font, frame, .. } = &mut node.kind else {
            unreachable!()
        };
        font.size_pt = 14.0;
        *frame = TextFrame::Area {
            w,
            h,
            inset,
            valign,
        };
        node
    }

    fn helvetica() -> bool {
        let ok = !layout(&title("Helvetica", "x", TextAlign::Left), &[])
            .unwrap()
            .substituted;
        if !ok {
            eprintln!("skipped: Helvetica is not installed");
        }
        ok
    }

    #[test]
    fn area_text_wraps_inside_its_inset_and_hides_what_does_not_fit() {
        if !helvetica() {
            return;
        }
        let roomy = layout(&boxed(PARAGRAPHS, 200.0, 400.0, 6.0, VAlign::Top), &[]).unwrap();
        assert_eq!(roomy.frame, LayoutFrame::Area);
        assert!(!roomy.overset, "{roomy:?}");
        assert!(roomy.line_count > 3, "wrapped: {:?}", roomy.lines);
        assert_eq!(roomy.visible_line_count, roomy.line_count);
        assert_eq!(roomy.visible_glyph_count, roomy.glyph_count);
        // The blank line between the paragraphs is kept.
        assert!(roomy.lines.iter().any(|l| l.text.is_empty()), "{roomy:?}");
        // The box is the node's bounds; every line's ink is inside the inset.
        assert_eq!(roomy.local_bounds_pt, Some([0.0, 0.0, 200.0, 400.0]));
        let [i0, i1, i2, _] = roomy.ink_bounds_pt.unwrap();
        assert!(
            i0 >= 85.0 + 6.0 - 1.0 && i2 <= 85.0 + 200.0 - 6.0 + 0.5,
            "{i0} {i2}"
        );
        assert!(i1 >= 71.0 + 6.0, "{i1}");
        // The first baseline is the first line's ascent below the inset.
        let first = roomy.lines[0].baseline_y_pt;
        assert!(first > 6.0 + 9.0 && first < 6.0 + 16.0, "{first}");

        // A box two lines high: the rest is overset, kept in the content,
        // not drawn.
        let tight = boxed(PARAGRAPHS, 200.0, 40.0, 6.0, VAlign::Top);
        let l = layout(&tight, &[]).unwrap();
        assert!(l.overset);
        assert_eq!(l.line_count, roomy.line_count);
        assert!(
            l.visible_line_count >= 1 && l.visible_line_count < l.line_count,
            "{l:?}"
        );
        assert_eq!(l.lines.len(), l.visible_line_count);
        assert!(l.visible_glyph_count < l.glyph_count);
        let item = text_item_on_page(&tight, &[]).unwrap();
        let shown: Vec<&str> = l.lines.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(item.text, shown.join("\n"), "one item of the visible lines");
        let [_, _, _, ink_bottom] = l.ink_bounds_pt.unwrap();
        assert!(ink_bottom <= 71.0 + 40.0 - 6.0 + 0.5, "{ink_bottom}");
        let warning = overset_warning(&tight, &[]).unwrap();
        assert!(
            warning.contains(&format!(
                "{} of its {} lines fit in its box",
                l.visible_line_count, l.line_count
            )) && warning.contains("the text is kept"),
            "{warning}"
        );
        assert!(overset_warning(&boxed(PARAGRAPHS, 200.0, 400.0, 6.0, VAlign::Top), &[]).is_none());

        // A box too short for one line draws nothing and is overset.
        let none = boxed(PARAGRAPHS, 200.0, 5.0, 0.0, VAlign::Top);
        let l = layout(&none, &[]).unwrap();
        assert!(l.overset && l.lines.is_empty() && l.visible_line_count == 0);
        assert!(text_item_on_page(&none, &[]).is_none());
        assert_eq!(l.local_bounds_pt, Some([0.0, 0.0, 200.0, 5.0]));
    }

    #[test]
    fn vertical_and_horizontal_alignment_move_the_visible_block_in_the_box() {
        if !helvetica() {
            return;
        }
        let baseline = |v| {
            layout(&boxed("Larkspur", 200.0, 100.0, 5.0, v), &[])
                .unwrap()
                .lines[0]
                .baseline_y_pt
        };
        let (top, middle, bottom) = (
            baseline(VAlign::Top),
            baseline(VAlign::Center),
            baseline(VAlign::Bottom),
        );
        assert!(top < middle && middle < bottom, "{top} {middle} {bottom}");
        assert!(((middle - top) - (bottom - middle)).abs() < 1e-6);
        // Right-aligned lines end at the inset's right edge.
        let mut right = boxed("Larkspur", 200.0, 100.0, 5.0, VAlign::Top);
        let ArtKind::Text { align, .. } = &mut right.kind else {
            unreachable!()
        };
        *align = TextAlign::Right;
        let item = text_item_on_page(&right, &[]).unwrap();
        assert_eq!(item.origin[0], 195.0);
        let [_, _, x1, _] = text::measure(&item).unwrap();
        assert!(x1.abs() < 1e-3, "the line ends at the origin: {x1}");
    }

    fn arc(id: ArtId) -> ArtNode {
        let subpaths = carto_core::art::path::parse_svg_d("M0 100 C150 0 350 0 500 100").unwrap();
        let mut node = ArtNode::new(
            "Arc",
            ArtKind::Path {
                subpaths,
                fill_rule: carto_core::art::FillRule::Nonzero,
            },
        );
        node.id = id;
        node.transform = [1.0, 0.0, 0.0, 1.0, 40.0, 300.0];
        node
    }

    fn on_path(path: ArtId, offset: f64, content: &str) -> ArtNode {
        let mut node = title("Helvetica", content, TextAlign::Center);
        let ArtKind::Text { frame, .. } = &mut node.kind else {
            unreachable!()
        };
        *frame = TextFrame::OnPath { path, offset };
        node
    }

    #[test]
    fn path_text_follows_its_path_wherever_the_text_node_is() {
        let id = ArtId::new();
        let page = [arc(id)];
        let text = on_path(id, 250.0, "Larkspur");
        let l = layout(&text, &page).unwrap();
        assert_eq!(l.frame, LayoutFrame::OnPath);
        assert!(!l.overset, "{l:?}");
        assert_eq!((l.visible_line_count, l.line_count), (1, 1));
        // The glyphs are along the arc on the page (its top is at y 325
        // through its transform; 48 pt glyphs stand on it), not at the text
        // node's own (85, 71).
        let [x0, y0, x1, y1] = l.page_bounds_pt.unwrap();
        assert!(x0 > 40.0 + 100.0 && x1 < 40.0 + 400.0, "{x0} {x1}");
        assert!(y0 > 325.0 - 48.0 && y1 < 300.0 + 110.0, "{y0} {y1}");
        let item = text_item_on_page(&text, &page).unwrap();
        assert_eq!(item.origin, [250.0, 0.0]);
        assert!(item.path.is_some());
        // The path in the text's space: the arc's start, (40, 400) on the
        // page, is (-45, 329) from the text's origin.
        let Some(PathCmd::MoveTo(start)) = item.path.as_ref().unwrap().commands.first().copied()
        else {
            panic!("{:?}", item.path);
        };
        assert_eq!(start, [-45.0, 329.0]);
        // Moving the path moves the text; the text node's own transform
        // does not change where it is on the page.
        let mut moved = arc(id);
        moved.transform[5] += 50.0;
        let b = layout(&text, &[moved]).unwrap().page_bounds_pt.unwrap();
        assert!((b[1] - (y0 + 50.0)).abs() < 1e-3, "{b:?}");
        let mut shifted = text.clone();
        shifted.transform[4] += 30.0;
        let b = layout(&shifted, &page).unwrap().page_bounds_pt.unwrap();
        assert!((b[0] - x0).abs() < 1e-3, "{b:?}");
    }

    #[test]
    fn path_text_off_its_path_or_without_one_is_overset_and_kept() {
        let id = ArtId::new();
        let page = [arc(id)];
        // Centred at the path's start: half the glyphs have nowhere to go.
        let l = layout(&on_path(id, 0.0, "Larkspur Range"), &page).unwrap();
        assert!(l.overset);
        assert!(
            l.visible_glyph_count > 0 && l.visible_glyph_count < l.glyph_count,
            "{l:?}"
        );
        let warning = overset_warning(&on_path(id, 0.0, "Larkspur Range"), &page).unwrap();
        assert!(warning.contains("glyphs fit on its path"), "{warning}");
        // The path is gone (removed, or on another page): nothing is drawn,
        // nothing is lost, and the warning says why.
        let orphan = on_path(id, 250.0, "Larkspur");
        let l = layout(&orphan, &[]).unwrap();
        assert!(l.overset && l.lines.is_empty() && l.visible_glyph_count == 0);
        assert_eq!(l.line_count, 1);
        assert!(l.page_bounds_pt.is_none());
        assert!(text_item_on_page(&orphan, &[]).is_none());
        let warning = overset_warning(&orphan, &[]).unwrap();
        assert!(
            warning.contains(&format!("the path {id}, which is not on its page")),
            "{warning}"
        );
        // A text, not a path, of that id is not a path either.
        let mut impostor = title("Helvetica", "x", TextAlign::Left);
        impostor.id = id;
        assert!(layout(&orphan, &[impostor]).unwrap().overset);
    }

    /// An attribution block (#884) lays out as the point text of its
    /// composed credits, through the same shaper, and reports a substituted
    /// font the same way; an empty block draws and warns nothing.
    #[test]
    fn an_attribution_block_lays_out_its_composed_credits_as_point_text() {
        use carto_core::art::{AttributionScope, AttributionTextStyle};
        let block = |family: &str, credits: &[&str]| {
            let mut node = ArtNode::new(
                "Credits",
                ArtKind::Attribution {
                    scope: AttributionScope::Page,
                    text_style: AttributionTextStyle {
                        font: FontSpec::new(family, 7.0),
                        align: TextAlign::Left,
                        tracking_pt: 0.0,
                    },
                    anchor: [0.0, 0.0],
                    separator: "\n".into(),
                    prefix: "Sources: ".into(),
                    suffix: String::new(),
                    credits: credits.iter().map(|c| c.to_string()).collect(),
                },
            );
            node.transform = [1.0, 0.0, 0.0, 1.0, 40.0, 800.0];
            node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
            node
        };
        let node = block(
            "Helvetica",
            &["© Overture Maps Foundation", "Made with Natural Earth"],
        );
        let laid = layout(&node, &[]).unwrap();
        let lines: Vec<&str> = laid.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(
            lines,
            [
                "Sources: © Overture Maps Foundation",
                "Made with Natural Earth"
            ]
        );
        assert_eq!(laid.frame, LayoutFrame::Point);
        let [x0, y0, x1, y1] = laid.page_bounds_pt.unwrap();
        assert!(x0 >= 40.0 - 1e-6 && x1 > x0 + 50.0 && y0 < 800.0 && y1 > 800.0);
        let item = text_item_on_page(&node, &[]).unwrap();
        assert_eq!(
            item.text,
            "Sources: © Overture Maps Foundation\nMade with Natural Earth"
        );
        let missing = block("No Such Font Family 4c1d", &["Made with Natural Earth"]);
        assert!(
            substitution_warning(&missing, &[])
                .unwrap()
                .contains("“No Such Font Family 4c1d”")
        );
        assert!(overset_warning(&node, &[]).is_none());
        let mut empty = block("No Such Font Family 4c1d", &[]);
        if let ArtKind::Attribution { prefix, .. } = &mut empty.kind {
            prefix.clear();
        }
        assert!(layout(&empty, &[]).is_none());
        assert!(text_item_on_page(&empty, &[]).is_none());
        assert!(substitution_warning(&empty, &[]).is_none());
    }
}
