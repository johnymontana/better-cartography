//! Styled text on pages (#867): text with style runs, leading, paragraph
//! spacing or an indent (`carto_core::art::text::is_styled`), laid out as
//! one Skia paragraph of its runs and drawn as one display-list
//! [`TextItem`] per segment, so no backend changes.
//!
//! # Layout
//!
//! The content is cut into spans: each style run, and the content between
//! runs, which is set in the text's own values. Every span is set in its
//! effective font, size and tracking (`carto_core::art::text_style::
//! CharBase`), and the spans are laid out together as one paragraph by the
//! shaper map labels use ([`crate::text::styled_paragraph`]), left-aligned,
//! unwrapped for point text and broken at the box's width less its inset
//! and indent for area text. Lines are then placed here:
//!
//! - **Across**: each line is moved by the text's alignment, about the
//!   anchor for point text (as unstyled point text is) and inside the box's
//!   inset for area text, then right by `indent_pt`.
//! - **Down**: the first baseline is the anchor's for point text and the
//!   first line's ascent below the inset for area text, as unstyled text
//!   sets it. Each next baseline is `leading_pt` below the one before when
//!   the text has leading, and the paragraph's own line spacing below it
//!   otherwise; a line after a hard break is moved down by `space_after_pt`
//!   and `space_before_pt` more. An area text's lines that do not fit in
//!   its box are overset, as unstyled area text's are, and `valign` moves
//!   the visible block.
//!
//! Each (line, span) piece is then one left-aligned [`TextItem`] at the x
//! the paragraph gives its first character and on its line's baseline,
//! filled with the run's colour or the text's. Every backend shapes that
//! item as it shapes a label (the SVG `<text>`, the raster and canvas
//! blobs, the PDF's glyph runs, #857), so a piece's glyphs are where the
//! paragraph put them up to the kerning across a run boundary, which is
//! not applied between two items.
//!
//! Unstyled text never comes here and is drawn byte-for-byte as before.

use std::ops::Range;

use carto_core::art::text::text_item;
use carto_core::art::text_style::CharBase;
use carto_core::art::{ArtKind, ArtNode, FontSpec, TextAlign, TextFrame, VAlign};
use carto_core::color::ColorValue;
use carto_core::display_list::TextItem;
use carto_core::style::Color;
use skia_safe::textlayout::{RectHeightStyle, RectWidthStyle};

use crate::art_text::{Drawn, LayoutFrame, Segment, TextLine};
use crate::text;

/// A span of the content set in one style.
struct Span {
    range: Range<usize>,
    style: CharBase,
    /// The run's own fill, when it sets one.
    fill: Option<ColorValue>,
}

/// The content cut into spans at the runs' ends (see the module
/// documentation).
fn spans(content: &str, base: &CharBase, runs: &[carto_core::art::TextRun]) -> Vec<Span> {
    let mut out = Vec::with_capacity(2 * runs.len() + 1);
    let mut cursor = 0;
    let plain = |range: Range<usize>| Span {
        range,
        style: base.clone(),
        fill: None,
    };
    for run in runs {
        let [a, b] = run.range;
        if a > cursor {
            out.push(plain(cursor..a));
        }
        out.push(Span {
            range: a..b,
            style: base.with(&run.props),
            fill: run.props.fill.clone(),
        });
        cursor = b;
    }
    if cursor < content.len() {
        out.push(plain(cursor..content.len()));
    }
    out
}

/// The display-list item that sets `text` in `style` at `origin`,
/// left-aligned.
fn item(text: &str, style: &CharBase, origin: [f64; 2], color: Color) -> TextItem {
    text_item(
        text,
        &FontSpec {
            family: style.font.clone(),
            size_pt: style.size_pt,
            weight: style.weight,
            italic: style.italic,
        },
        TextAlign::Left,
        style.tracking_pt,
        origin,
        color,
    )
}

/// How far a line moves for `align`: 0, half its width or all of it.
fn fraction(align: TextAlign) -> f64 {
    match align {
        TextAlign::Left => 0.0,
        TextAlign::Center => 0.5,
        TextAlign::Right => 1.0,
    }
}

/// One laid-out line.
struct Line {
    /// Byte range shown: without its break and trailing whitespace.
    range: Range<usize>,
    /// Its baseline below the first line's, spacing included.
    baseline: f64,
    ascent: f64,
    descent: f64,
    /// How far right its left end is from where the block starts.
    left: f64,
    /// The pieces drawn: their spans' indices, byte ranges and x from the
    /// block's left.
    pieces: Vec<(usize, Range<usize>, f64)>,
}

/// `node`, styled text, laid out in `color` (the text's fill colour; each
/// run that sets one is drawn in its own): what `art_text::drawn_item`
/// gives for it. `None` for another kind and for path text, which takes no
/// styling (`carto_core::art::text`).
pub(crate) fn drawn(node: &ArtNode, color: Color) -> Option<Drawn> {
    let ArtKind::Text {
        content,
        align,
        anchor,
        frame,
        runs,
        leading_pt,
        space_before_pt,
        space_after_pt,
        indent_pt,
        ..
    } = &node.kind
    else {
        return None;
    };
    let base = CharBase::of(node)?;
    let spans = spans(content, &base, runs);
    let items: Vec<TextItem> = spans
        .iter()
        .map(|s| item(&content[s.range.clone()], &s.style, [0.0, 0.0], color))
        .collect();
    let (wrap, area) = match *frame {
        TextFrame::Point => (None, None),
        TextFrame::Area {
            w,
            h,
            inset,
            valign,
            ..
        } => (
            Some((w - 2.0 * inset - indent_pt).max(1.0)),
            Some((w, h, inset, valign)),
        ),
        TextFrame::OnPath { .. } => return None,
    };
    let paragraph = text::styled_paragraph(&items, wrap.map(|w| w as f32))?;

    // Line metrics and rectangles count UTF-16 code units.
    let mut to_byte = Vec::with_capacity(content.len() + 1);
    let mut to_unit = vec![0; content.len() + 1];
    for (i, c) in content.char_indices() {
        to_unit[i] = to_byte.len();
        to_byte.extend(std::iter::repeat_n(i, c.len_utf16()));
    }
    to_unit[content.len()] = to_byte.len();
    to_byte.push(content.len());
    let byte = |unit: usize| to_byte.get(unit).copied().unwrap_or(content.len());

    let metrics = paragraph.get_line_metrics();
    let frac = fraction(*align);
    let room_w = wrap.unwrap_or(0.0);
    let mut lines: Vec<Line> = Vec::with_capacity(metrics.len());
    for (i, m) in metrics.iter().enumerate() {
        let baseline = match (i, lines.last()) {
            (_, None) => 0.0,
            (_, Some(prev)) => {
                let step = match leading_pt {
                    Some(l) => *l,
                    None => m.baseline - metrics[i - 1].baseline,
                };
                let gap = if metrics[i - 1].hard_break {
                    space_after_pt + space_before_pt
                } else {
                    0.0
                };
                prev.baseline + step + gap
            }
        };
        let start = byte(m.start_index);
        let end = byte(m.end_excluding_whitespaces).max(start);
        // Point text's lines sit about the anchor; area text's in the box.
        let left = match area {
            None => -m.width * frac,
            Some(_) => (room_w - m.width) * frac,
        };
        let mut pieces = Vec::new();
        for (s, span) in spans.iter().enumerate() {
            let (a, b) = (span.range.start.max(start), span.range.end.min(end));
            if a >= b {
                continue;
            }
            let rects = paragraph.get_rects_for_range(
                to_unit[a]..to_unit[b],
                RectHeightStyle::Tight,
                RectWidthStyle::Tight,
            );
            let Some(x) = rects
                .iter()
                .map(|r| f64::from(r.rect.left))
                .reduce(f64::min)
            else {
                continue;
            };
            pieces.push((s, a..b, x - m.left));
        }
        lines.push(Line {
            range: start..end,
            baseline,
            ascent: m.ascent,
            descent: m.descent,
            left,
            pieces,
        });
    }
    let ascent = lines.first().map_or(0.0, |l| l.ascent);

    // Which lines are drawn, and where the block's first baseline is.
    let [ax, ay] = *anchor;
    let (visible, x0, y0, area_box) = match area {
        None => (lines.len(), ax + indent_pt, ay, None),
        Some((w, h, inset, valign)) => {
            let room = h - 2.0 * inset;
            let bottom = |l: &Line| ascent + l.baseline + l.descent;
            let visible = lines
                .iter()
                .take_while(|l| bottom(l) <= room + 1e-6)
                .count();
            // With tight leading a large early line can descend below the
            // final baseline. Keep all visible descents inside the inset.
            let free = room - lines[..visible].iter().map(bottom).fold(0.0, f64::max);
            let shift = match valign {
                VAlign::Top => 0.0,
                VAlign::Center => free / 2.0,
                VAlign::Bottom => free,
            };
            (
                visible,
                ax + inset + indent_pt,
                ay + inset + shift + ascent,
                Some([ax, ay, ax + w, ay + h]),
            )
        }
    };

    let mut segments = Vec::new();
    let mut glyph_count = 0;
    let mut visible_glyph_count = 0;
    let mut shown = Vec::with_capacity(visible);
    for (i, line) in lines.iter().enumerate() {
        let baseline = y0 + line.baseline;
        for (s, range, x) in &line.pieces {
            let span = &spans[*s];
            let piece = item(
                &content[range.clone()],
                &span.style,
                [x0 + line.left + x, baseline],
                color,
            );
            let glyphs: usize = text::shape(&piece).iter().map(|r| r.glyphs.len()).sum();
            glyph_count += glyphs;
            if i < visible {
                visible_glyph_count += glyphs;
                segments.push(Segment {
                    item: piece,
                    origin: [x0 + line.left + x, baseline],
                    fill: span.fill.clone(),
                });
            }
        }
        if i < visible {
            shown.push(TextLine {
                text: content[line.range.clone()].to_string(),
                baseline_y_pt: baseline,
            });
        }
    }
    Some(Drawn {
        item: None,
        origin: [x0, y0],
        frame: match area {
            None => LayoutFrame::Point,
            Some(_) => LayoutFrame::Area,
        },
        line_count: lines.len(),
        visible_line_count: visible,
        required_box_height_pt: area.and_then(|(_, _, inset, _)| {
            lines
                .iter()
                .map(|l| ascent + l.baseline + l.descent + 2.0 * inset)
                .reduce(f64::max)
        }),
        glyph_count,
        visible_glyph_count,
        area: area_box,
        missing_path: None,
        segments,
        lines: Some(shown),
    })
}

/// The families `node`'s style runs ask for other than its own, once each,
/// in the order they first appear; empty for another kind.
pub(crate) fn run_families(node: &ArtNode) -> Vec<String> {
    let ArtKind::Text { font, runs, .. } = &node.kind else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for family in runs.iter().filter_map(|r| r.props.font.as_ref()) {
        if !family.eq_ignore_ascii_case(&font.family) && !out.contains(family) {
            out.push(family.clone());
        }
    }
    out
}

#[cfg(test)]
#[path = "art_text_runs_tests.rs"]
mod tests;
