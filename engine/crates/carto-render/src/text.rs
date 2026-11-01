//! Text layout for [`TextItem`]s: shaping and glyph placement.
//!
//! Text is shaped with Skia's `textlayout` module (SkParagraph over HarfBuzz)
//! against the system font manager, so any installed font works, variable
//! fonts included, and characters a face lacks fall back to one that has
//! them. The shaped glyphs are then placed either on a straight baseline or
//! along the item's path, and returned as one [`TextBlob`] that the backend
//! draws with any paint; the halo is that blob stroked before it is filled.
//! The SVG writer sets the same text as `<text>` from the same layout
//! ([`lines`], [`family`]), so a viewer draws it where the raster does, or
//! writes the same glyphs as outlines ([`glyph_paths`]). The PDF writer
//! sets the same glyphs, each under its own matrix and with the text it
//! shows ([`pdf_runs`], #857), so nothing is shaped twice.

use std::ops::Range;

use carto_core::display_list::{FontSpec, TextAlign, TextItem};
use skia_safe::font_arguments::VariationPosition;
use skia_safe::font_arguments::variation_position::Coordinate;
use skia_safe::font_style::{Slant, Weight, Width};
use skia_safe::textlayout::{
    FontCollection, Paragraph, ParagraphBuilder, ParagraphStyle, TextAlign as SkTextAlign,
    TextStyle,
};
use skia_safe::{
    ContourMeasure, ContourMeasureIter, Font, FontArguments, FontMgr, FontStyle, FourByteTag,
    GlyphId, Matrix, Path as SkPath, PathBuilder, Point, RSXform, TextBlob, TextBlobBuilder,
    Vector,
};

use crate::raster::sk_path;

thread_local! {
    /// Font matching and shaping results are cached in the collection, so
    /// one per thread serves every frame drawn on it (the canvas draws on the
    /// main thread; exports and tests on their own).
    static FONTS: FontCollection = {
        let mut fonts = FontCollection::new();
        fonts.set_default_font_manager(FontMgr::new(), None);
        fonts
    };
}

/// Glyphs in one font, positioned relative to the anchor: `x` along the
/// baseline, `y` below it (zero on the first line).
pub(crate) struct GlyphRun {
    pub font: Font,
    pub glyphs: Vec<GlyphId>,
    pub positions: Vec<Point>,
    /// Each glyph's cluster: the byte range of the item's text it shows
    /// (from Skia's UTF-8 cluster starts), empty for every glyph of a
    /// cluster after its first.
    pub clusters: Vec<Range<usize>>,
}

/// One glyph run as the PDF writer sets it (#857): each glyph with the
/// matrix from glyph space (the font's units at its size, y down) to
/// output, placed as [`glyph_paths`] places it, straight or along the
/// item's path, and the text it shows.
pub(crate) struct PdfRun {
    pub font: Font,
    pub glyphs: Vec<GlyphId>,
    pub matrices: Vec<Matrix>,
    /// Byte ranges of the item's text ([`GlyphRun::clusters`]).
    pub clusters: Vec<Range<usize>>,
}

/// The item laid out in output coordinates, or `None` when nothing would be
/// drawn (empty text, a non-positive size, every glyph off its path).
pub(crate) fn text_blob(t: &TextItem) -> Option<TextBlob> {
    let runs = shape(t);
    match &t.path {
        None => straight_blob(&runs, t.origin),
        Some(path) => path_blob(&on_path(&runs, &sk_path(path), t.origin)),
    }
}

/// The glyphs of `t` as outlines in output coordinates, placed as
/// [`text_blob`] places them (straight, or along the item's path): one path
/// per glyph run, so per font, in drawing order. A run whose glyphs have no
/// outline (spaces) is left out; empty when nothing would be drawn.
pub(crate) fn glyph_paths(t: &TextItem) -> Vec<SkPath> {
    glyph_paths_admitted(t, &mut |_| Ok(())).expect("unlimited glyph path admission")
}

/// Export supplies admission before growing combined paths or converting them
/// to Rust commands/XML. Individual cached font outlines remain native font
/// baseline; the accumulated export paths and copies are charged here.
pub(crate) fn glyph_paths_admitted(
    t: &TextItem,
    admit: &mut dyn FnMut(u64) -> Result<(), crate::RenderError>,
) -> Result<Vec<SkPath>, crate::RenderError> {
    admit(t.text.len() as u64 * 512 + 4096)?;
    run_outlines(&pdf_runs(t), admit)
}

/// The outlines of placed runs ([`pdf_runs`]), one path per run that has
/// any, as [`glyph_paths_admitted`] returns them.
pub(crate) fn run_outlines(
    placed: &[PdfRun],
    admit: &mut dyn FnMut(u64) -> Result<(), crate::RenderError>,
) -> Result<Vec<SkPath>, crate::RenderError> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(placed.len())
        .map_err(|e| crate::RenderError::Build(e.to_string()))?;
    for run in placed {
        let font = &run.font;
        let mut builder = PathBuilder::new();
        for (&glyph, matrix) in run.glyphs.iter().zip(&run.matrices) {
            admit(0)?;
            if let Some(outline) = font.get_path(glyph) {
                // A conic converts to at most four quads in SVG; allow path
                // builder growth, conversion and XML/escaped copies together.
                admit((outline.count_verbs() as u64 + outline.count_points() as u64) * 1024 + 256)?;
                builder.add_path_with_transform(&outline, matrix, None);
            }
        }
        let path = builder.detach();
        if !path.is_empty() {
            output.push(path);
        }
    }
    Ok(output)
}

/// Each glyph run of `t` as drawn, straight or along its path: its font
/// and its glyphs, each with the matrix from glyph space to output (its
/// origin on the baseline maps to the glyph's origin). What
/// [`glyph_paths`] outlines and the raster backend draws.
pub(crate) fn placed_glyphs(t: &TextItem) -> Vec<(Font, Vec<(GlyphId, Matrix)>)> {
    (pdf_runs(t).into_iter())
        .map(|run| (run.font, run.glyphs.into_iter().zip(run.matrices).collect()))
        .collect()
}

/// The glyphs of `t` placed as [`text_blob`] places them (straight, or
/// along the item's path), one run per shaped run that keeps a glyph, in
/// drawing order: what [`glyph_paths`] outlines and the PDF writer sets.
pub(crate) fn pdf_runs(t: &TextItem) -> Vec<PdfRun> {
    let runs = shape(t);
    match &t.path {
        None => {
            let [ox, oy] = t.origin;
            (runs.into_iter())
                .map(|run| PdfRun {
                    matrices: (run.positions.iter())
                        .map(|p| Matrix::translate((ox + p.x, oy + p.y)))
                        .collect(),
                    font: run.font,
                    glyphs: run.glyphs,
                    clusters: run.clusters,
                })
                .collect()
        }
        Some(path) => (on_path(&runs, &sk_path(path), t.origin).into_iter())
            .map(|run| PdfRun {
                matrices: run.xforms.iter().map(rsxform_matrix).collect(),
                font: run.font,
                glyphs: run.glyphs,
                clusters: run.clusters,
            })
            .collect(),
    }
}

/// Each glyph's cluster from Skia's `utf8_starts` (one start a glyph and
/// the run's end, byte offsets into `text`): from the glyph's start to the
/// next greater start, so a ligature shows every character it joins, and
/// empty for a glyph whose cluster an earlier glyph of the run shows.
fn clusters(starts: &[u32], text: &str) -> Vec<Range<usize>> {
    let count = starts.len().saturating_sub(1);
    let mut bounds: Vec<usize> = (starts.iter())
        .map(|&s| s as usize)
        .filter(|&s| s <= text.len() && text.is_char_boundary(s))
        .collect();
    bounds.sort_unstable();
    bounds.dedup();
    let mut seen = std::collections::HashSet::new();
    (starts.iter().take(count))
        .map(|&start| {
            let start = start as usize;
            if !seen.insert(start) || !text.is_char_boundary(start) {
                return start..start;
            }
            // The run's end is one of the starts; past every start, the
            // cluster still shows its character.
            let next = bounds.partition_point(|&b| b <= start);
            let end = bounds.get(next).copied().unwrap_or_else(|| {
                text[start..]
                    .chars()
                    .next()
                    .map_or(start, |c| start + c.len_utf8())
            });
            start..end
        })
        .collect()
}

/// The matrix Skia applies for an [`RSXform`]: rotate and scale by
/// `(scos, ssin)`, then translate by `(tx, ty)`.
fn rsxform_matrix(x: &RSXform) -> Matrix {
    Matrix::new_all(x.scos, -x.ssin, x.tx, x.ssin, x.scos, x.ty, 0.0, 0.0, 1.0)
}

/// `t` laid out as one paragraph line per hard break, never wrapped, or
/// with `wrap` also broken where a line would grow wider than `wrap` (area
/// text, #851); `None` when there is nothing to lay out (empty text, a size
/// that is not positive and finite). Point text and labels pass `None` and
/// are laid out exactly as before.
fn paragraph(t: &TextItem, wrap: Option<f32>) -> Option<Paragraph> {
    if t.text.is_empty() || !(t.size.is_finite() && t.size > 0.0) {
        return None;
    }
    let style = text_style(t);
    let mut paragraph_style = ParagraphStyle::new();
    paragraph_style
        .set_text_style(&style)
        .set_text_align(SkTextAlign::Left)
        // Exact advances, not widths rounded for Flutter's line breaking.
        .set_apply_rounding_hack(false)
        // Tracking after each character, as SVG's `letter-spacing` does,
        // rather than split around it.
        .set_letter_spacing_by_css_spec(true);
    let mut paragraph = FONTS.with(|fonts| {
        let mut builder = ParagraphBuilder::new(&paragraph_style, fonts.clone());
        builder.push_style(&style);
        builder.add_text(&t.text);
        builder.build()
    });
    // One line per hard break unless a width is given.
    paragraph.layout(
        wrap.filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(f32::INFINITY),
    );
    Some(paragraph)
}

/// One paragraph of `spans` (#867, `crate::art_text_runs`): their texts in
/// order, each set in its own item's font, size and tracking as [`shape`]
/// sets an item, laid out left-aligned with the same settings as
/// [`paragraph`], unwrapped or broken at `wrap`. `None` when there is
/// nothing to lay out.
pub(crate) fn styled_paragraph(spans: &[TextItem], wrap: Option<f32>) -> Option<Paragraph> {
    let first = spans.first()?;
    if spans
        .iter()
        .any(|t| t.text.is_empty() || !(t.size.is_finite() && t.size > 0.0))
    {
        return None;
    }
    let base = text_style(first);
    let mut paragraph_style = ParagraphStyle::new();
    paragraph_style
        .set_text_style(&base)
        .set_text_align(SkTextAlign::Left)
        .set_apply_rounding_hack(false)
        .set_letter_spacing_by_css_spec(true);
    let mut paragraph = FONTS.with(|fonts| {
        let mut builder = ParagraphBuilder::new(&paragraph_style, fonts.clone());
        for span in spans {
            builder.push_style(&text_style(span));
            builder.add_text(&span.text);
            builder.pop();
        }
        builder.build()
    });
    paragraph.layout(
        wrap.filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(f32::INFINITY),
    );
    Some(paragraph)
}

/// Shape `t` into glyph runs aligned on its anchor (see [`GlyphRun`]).
pub(crate) fn shape(t: &TextItem) -> Vec<GlyphRun> {
    layout(t).runs
}

/// One line of a laid-out [`TextItem`], for writers that set text rather
/// than draw glyphs (SVG).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Line<'a> {
    /// What the line shows: its text without the line break and without
    /// trailing whitespace, which takes no part in alignment. Empty for a
    /// blank line.
    pub text: &'a str,
    /// The line's baseline below the first line's, in output units: where
    /// [`shape`] puts the line's first glyph run.
    pub baseline: f32,
}

/// The lines `t` is laid out in, top to bottom: broken where the raster
/// backend breaks them (`\n`, `\r\n` and Unicode's other hard breaks) and
/// spaced as it spaces them. Empty when nothing would be drawn.
pub(crate) fn lines(t: &TextItem) -> Vec<Line<'_>> {
    layout(t)
        .lines
        .into_iter()
        .map(|(range, baseline)| Line {
            text: &t.text[range],
            baseline,
        })
        .collect()
}

/// One line of [`wrap`]: what it shows (as [`Line::text`]) and its
/// metrics, in output units.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WrappedLine<'a> {
    pub text: &'a str,
    /// The byte offset in the content just past the line, its break and
    /// trailing whitespace included: the content up to here is this line
    /// and every line above it.
    pub end: usize,
    /// The baseline below the first line's.
    pub baseline: f32,
    /// How far the line reaches above and below its baseline, both
    /// positive.
    pub ascent: f32,
    pub descent: f32,
}

/// The lines `t` breaks into when no line may be wider than `width`, top
/// to bottom: at its hard breaks and, between them, where the shaper
/// breaks a line that would not fit (between words, or within a word
/// wider than `width`). The shaper, font and spacing are [`shape`]'s, so
/// the visible lines joined by `\n` and laid out unwrapped set the same
/// lines at the same baselines (area text, #851). Empty when nothing would
/// be drawn.
pub(crate) fn wrap(t: &TextItem, width: f32) -> Vec<WrappedLine<'_>> {
    let Some(paragraph) = paragraph(t, Some(width)) else {
        return Vec::new();
    };
    let mut offsets = Vec::with_capacity(t.text.len() + 1);
    for (i, c) in t.text.char_indices() {
        offsets.extend(std::iter::repeat_n(i, c.len_utf16()));
    }
    offsets.push(t.text.len());
    let byte = |unit: usize| offsets.get(unit).copied().unwrap_or(t.text.len());
    let metrics = paragraph.get_line_metrics();
    let first = metrics.first().map_or(0.0, |m| m.baseline);
    metrics
        .iter()
        .map(|line| {
            let start = byte(line.start_index);
            let end = byte(line.end_excluding_whitespaces).max(start);
            WrappedLine {
                text: &t.text[start..end],
                end: byte(line.end_including_newline).max(end),
                baseline: (line.baseline - first) as f32,
                ascent: line.ascent as f32,
                descent: line.descent as f32,
            }
        })
        .collect()
}

/// How much of a text on a path ([`TextItem::path`]) its path holds: of
/// its `glyphs`, how many are `placed` (their middle on the path, as
/// [`on_path`] places them) and on how many of its lines at least one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PathFit {
    pub glyphs: usize,
    pub placed: usize,
    pub lines_drawn: usize,
}

/// [`PathFit`] of `t`; `None` for text without a path.
pub(crate) fn path_fit(t: &TextItem) -> Option<PathFit> {
    let path = t.path.as_ref()?;
    let contours = contours(&sk_path(path));
    let mut fit = PathFit {
        glyphs: 0,
        placed: 0,
        lines_drawn: 0,
    };
    let mut baselines: Vec<f32> = Vec::new();
    for run in shape(t) {
        let mut widths = vec![0.0; run.glyphs.len()];
        run.font.get_widths(&run.glyphs, &mut widths);
        for (p, w) in run.positions.iter().zip(&widths) {
            fit.glyphs += 1;
            if pos_tan(&contours, t.origin[0] + p.x + w / 2.0).is_some() {
                fit.placed += 1;
                // Runs of one line share its baseline within a fraction of
                // a unit (a fallback face's run can sit a little off it).
                if !baselines.iter().any(|b| (b - p.y).abs() < 0.5) {
                    baselines.push(p.y);
                }
            }
        }
    }
    fit.lines_drawn = baselines.len();
    Some(fit)
}

#[derive(Default)]
struct Layout {
    runs: Vec<GlyphRun>,
    /// Each line's byte range in the text (see [`Line::text`]) and baseline.
    lines: Vec<(Range<usize>, f32)>,
}

fn layout(t: &TextItem) -> Layout {
    let Some(mut paragraph) = paragraph(t, None) else {
        return Layout::default();
    };
    let anchor = match t.align {
        TextAlign::Start => 0.0,
        TextAlign::Center => 0.5,
        TextAlign::End => 1.0,
    };
    // Line metrics count UTF-16 code units; map them to byte offsets.
    let mut offsets = Vec::with_capacity(t.text.len() + 1);
    for (i, c) in t.text.char_indices() {
        offsets.extend(std::iter::repeat_n(i, c.len_utf16()));
    }
    offsets.push(t.text.len());
    let byte = |unit: usize| offsets.get(unit).copied().unwrap_or(t.text.len());
    let metrics: Vec<(f32, f32, Range<usize>)> = paragraph
        .get_line_metrics()
        .iter()
        .map(|line| {
            let start = byte(line.start_index);
            let end = byte(line.end_excluding_whitespaces).max(start);
            (
                -(line.left + line.width * anchor) as f32,
                line.baseline as f32,
                start..end,
            )
        })
        .collect();
    // How far `line`'s baseline is below the first line's, by the metrics.
    let line_offset = |line: usize| metrics.get(line).map_or(0.0, |m| m.1 - metrics[0].1);

    let mut runs = Vec::new();
    let mut first_baseline = None;
    // Where each line's first run sits. A run in a fallback font can sit a
    // fraction of a pixel off the line's metric baseline.
    let mut run_baselines = vec![None; metrics.len()];
    paragraph.visit(|line, info| {
        let Some(info) = info else {
            return; // end of a line
        };
        if info.count() == 0 {
            return;
        }
        // Positions are relative to the run's origin, which sits on its
        // line's baseline. The first line's baseline is found from the first
        // run, which is on a later line when the text starts with a break.
        let origin = info.origin();
        let baseline = *first_baseline.get_or_insert(origin.y - line_offset(line));
        let dx = origin.x + metrics.get(line).map_or(0.0, |m| m.0);
        let dy = origin.y - baseline;
        let mut font = info.font().clone();
        // Fractional baselines, not snapped to whole pixels: map labels sit
        // wherever their features put them, and a baseline that jumped a
        // pixel as the view moved a fraction of one would make text twitch
        // while panning.
        font.set_baseline_snap(false);
        if let Some(slot) = run_baselines.get_mut(line) {
            slot.get_or_insert(dy);
        }
        runs.push(GlyphRun {
            font,
            clusters: clusters(info.utf8_starts(), &t.text),
            glyphs: info.glyphs().to_vec(),
            positions: info
                .positions()
                .iter()
                .map(|p| Point::new(p.x + dx, p.y + dy))
                .collect(),
        });
    });
    let lines = metrics
        .iter()
        .zip(run_baselines)
        .enumerate()
        .map(|(i, ((_, _, range), run))| (range.clone(), run.unwrap_or_else(|| line_offset(i))))
        .collect();
    Layout { runs, lines }
}

/// The family `t` is set in: [`FontSpec::family`] when it is installed,
/// otherwise the system default that the raster backend falls back to.
/// (Characters that face lacks are drawn from another font.)
pub(crate) fn family(t: &TextItem) -> Option<String> {
    let style = text_style(t);
    let families = style.font_families();
    let families: Vec<&str> = families.iter().collect();
    FONTS.with(|fonts| {
        fonts
            .clone()
            .find_typefaces(&families, style.font_style())
            .first()
            .map(|typeface| typeface.family_name())
            .filter(|family| !family.is_empty())
    })
}

/// Each glyph's advance and its font's ascent and descent (negative above
/// the baseline, positive below).
fn glyph_metrics(run: &GlyphRun) -> (Vec<f32>, f32, f32) {
    let mut widths = vec![0.0; run.glyphs.len()];
    run.font.get_widths(&run.glyphs, &mut widths);
    let (_, metrics) = run.font.metrics();
    (widths, metrics.ascent, metrics.descent)
}

/// The box of `t` laid out as straight text around its anchor at the
/// origin (`t.origin` and `t.path` are ignored): from the first glyph's
/// origin to the end of the last glyph's advance, and from the font's
/// ascent above the first baseline to its descent below the last.
/// `[min_x, min_y, max_x, max_y]`, halo not included; `None` when nothing
/// would be drawn.
pub(crate) fn measure(t: &TextItem) -> Option<[f32; 4]> {
    let mut extent: Option<[f32; 4]> = None;
    for run in shape(t) {
        let (widths, ascent, descent) = glyph_metrics(&run);
        for (p, w) in run.positions.iter().zip(&widths) {
            let g = [p.x, p.y + ascent, p.x + w, p.y + descent];
            extent = Some(match extent {
                None => g,
                Some(e) => [
                    e[0].min(g[0]),
                    e[1].min(g[1]),
                    e[2].max(g[2]),
                    e[3].max(g[3]),
                ],
            });
        }
    }
    extent.filter(|e| e.iter().all(|v| v.is_finite()))
}

/// The ink box of `t`: the tight bounds of its glyphs' outlines as
/// [`glyph_paths`] places them (straight or on its path, at `t.origin`),
/// `[min_x, min_y, max_x, max_y]` in output units, halo not included;
/// `None` when no glyph has an outline. What the raster backend inks, to
/// its anti-aliasing (#845).
pub(crate) fn ink_bounds(t: &TextItem) -> Option<[f32; 4]> {
    let mut extent: Option<[f32; 4]> = None;
    for path in glyph_paths(t) {
        let r = path.compute_tight_bounds();
        let g = [r.left, r.top, r.right, r.bottom];
        extent = Some(match extent {
            None => g,
            Some(e) => [
                e[0].min(g[0]),
                e[1].min(g[1]),
                e[2].max(g[2]),
                e[3].max(g[3]),
            ],
        });
    }
    extent.filter(|e| e.iter().all(|v| v.is_finite()))
}

/// Every glyph of `t` as drawn, straight or along its path: its advance
/// times the font's ascent to descent, as four corners in output
/// coordinates (clockwise from the top left of the glyph). The halo is not
/// included. For hit testing and for checking label placement.
pub fn text_quads(t: &TextItem) -> Vec<[[f32; 2]; 4]> {
    let runs = shape(t);
    let mut quads = Vec::new();
    match &t.path {
        None => {
            let [ox, oy] = t.origin;
            for run in &runs {
                let (widths, ascent, descent) = glyph_metrics(run);
                for (p, w) in run.positions.iter().zip(&widths) {
                    let (x0, x1) = (ox + p.x, ox + p.x + w);
                    let (y0, y1) = (oy + p.y + ascent, oy + p.y + descent);
                    quads.push([[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
                }
            }
        }
        Some(path) => {
            for run in on_path(&runs, &sk_path(path), t.origin) {
                let mut widths = vec![0.0; run.glyphs.len()];
                run.font.get_widths(&run.glyphs, &mut widths);
                let (_, metrics) = run.font.metrics();
                let (ascent, descent) = (metrics.ascent, metrics.descent);
                for (x, w) in run.xforms.iter().zip(&widths) {
                    // Glyph space to output, as Skia applies an RSXform.
                    let map = |gx: f32, gy: f32| {
                        [
                            x.scos * gx - x.ssin * gy + x.tx,
                            x.ssin * gx + x.scos * gy + x.ty,
                        ]
                    };
                    quads.push([
                        map(0.0, ascent),
                        map(*w, ascent),
                        map(*w, descent),
                        map(0.0, descent),
                    ]);
                }
            }
        }
    }
    quads
}

fn text_style(t: &TextItem) -> TextStyle {
    let FontSpec {
        family,
        weight,
        italic,
        variations,
        features,
    } = &t.font;
    let mut style = TextStyle::new();
    style.set_font_size(t.size);
    // Glyph positions are kept fractional, so text placed along a path or
    // drawn under a zoom transform does not snap to whole pixels.
    style.set_subpixel(true);
    style.set_letter_spacing(if t.tracking.is_finite() {
        t.tracking
    } else {
        0.0
    });
    style.set_font_style(FontStyle::new(
        Weight::from(i32::from((*weight).clamp(1, 1000))),
        Width::NORMAL,
        if *italic {
            Slant::Italic
        } else {
            Slant::Upright
        },
    ));
    if let Some(family) = family {
        style.set_font_families(&[family]);
    }
    for (tag, value) in features {
        if four_byte_tag(tag).is_some() {
            style.add_font_feature(tag, i32::try_from(*value).unwrap_or(i32::MAX));
        }
    }
    let coordinates: Vec<Coordinate> = variations
        .iter()
        .filter(|(_, value)| value.is_finite())
        .filter_map(|(tag, value)| {
            Some(Coordinate {
                axis: four_byte_tag(tag)?,
                value: *value,
            })
        })
        .collect();
    if !coordinates.is_empty() {
        let arguments = FontArguments::new().set_variation_design_position(VariationPosition {
            coordinates: &coordinates,
        });
        style.set_font_arguments(&arguments);
    }
    style
}

/// An OpenType tag from four ASCII characters.
fn four_byte_tag(tag: &str) -> Option<FourByteTag> {
    match tag.as_bytes() {
        &[a, b, c, d] if tag.is_ascii() => Some(FourByteTag::from((
            char::from(a),
            char::from(b),
            char::from(c),
            char::from(d),
        ))),
        _ => None,
    }
}

fn straight_blob(runs: &[GlyphRun], origin: [f32; 2]) -> Option<TextBlob> {
    let mut builder = TextBlobBuilder::new();
    for run in runs.iter().filter(|r| !r.glyphs.is_empty()) {
        let (glyphs, points) = builder.alloc_run_pos(&run.font, run.glyphs.len(), None);
        glyphs.copy_from_slice(&run.glyphs);
        for (point, p) in points.iter_mut().zip(&run.positions) {
            *point = Point::new(p.x + origin[0], p.y + origin[1]);
        }
    }
    builder.make()
}

/// Glyphs in one font, each with its own rotation and translation.
pub(crate) struct PlacedRun {
    pub font: Font,
    pub glyphs: Vec<GlyphId>,
    pub xforms: Vec<RSXform>,
    /// [`GlyphRun::clusters`] of the glyphs kept.
    pub clusters: Vec<Range<usize>>,
}

/// Place shaped glyphs along `path`: the anchor at distance `origin[0]`, the
/// baseline `origin[1]` off the path. Each glyph is centred on the point
/// its advance midpoint reaches and rotated to the tangent there; glyphs
/// whose midpoint is off the path are dropped.
pub(crate) fn on_path(runs: &[GlyphRun], path: &SkPath, origin: [f32; 2]) -> Vec<PlacedRun> {
    let contours = contours(path);
    let mut placed = Vec::new();
    for run in runs {
        let mut widths = vec![0.0; run.glyphs.len()];
        run.font.get_widths(&run.glyphs, &mut widths);
        let mut glyphs = Vec::new();
        let mut xforms = Vec::new();
        let mut kept = Vec::new();
        for (((&glyph, p), half), cluster) in run
            .glyphs
            .iter()
            .zip(&run.positions)
            .zip(widths.iter().map(|w| w / 2.0))
            .zip(&run.clusters)
        {
            let Some((at, tangent)) = pos_tan(&contours, origin[0] + p.x + half) else {
                continue;
            };
            // Glyph space: x along the tangent, y (down) along its normal
            // (-tangent.y, tangent.x), which is where y points when the
            // path runs left to right.
            let y = p.y + origin[1];
            glyphs.push(glyph);
            kept.push(cluster.clone());
            xforms.push(RSXform::new(
                tangent.x,
                tangent.y,
                (
                    at.x - half * tangent.x - y * tangent.y,
                    at.y - half * tangent.y + y * tangent.x,
                ),
            ));
        }
        if !glyphs.is_empty() {
            placed.push(PlacedRun {
                font: run.font.clone(),
                glyphs,
                xforms,
                clusters: kept,
            });
        }
    }
    placed
}

/// How finely curves are measured along: Skia flattens a curve to within
/// 0.5 / this of a unit before measuring it, so 1/32 of a point here.
/// At 1 a glyph on a curved page path landed up to 0.2 pt along it from
/// where SVG's `<textPath>` puts it (#851), past the 0.1 pt text position
/// tolerance.
const PATH_MEASURE_RES_SCALE: f32 = 16.0;

/// The contours of `path` with the distance each starts at, joined end to
/// end (moves between subpaths add no length).
fn contours(path: &SkPath) -> Vec<(f32, ContourMeasure)> {
    let mut contours = Vec::new();
    let mut length = 0.0;
    for contour in ContourMeasureIter::new(path, false, PATH_MEASURE_RES_SCALE) {
        let start = length;
        length += contour.length();
        contours.push((start, contour));
    }
    contours
}

/// The point and unit tangent at `distance` along the joined contours.
fn pos_tan(contours: &[(f32, ContourMeasure)], distance: f32) -> Option<(Point, Vector)> {
    // Before the start, or NaN.
    if distance.is_nan() || distance < 0.0 {
        return None;
    }
    contours
        .iter()
        .find(|(start, contour)| distance - start <= contour.length())
        .and_then(|(start, contour)| contour.pos_tan(distance - start))
}

fn path_blob(runs: &[PlacedRun]) -> Option<TextBlob> {
    let mut builder = TextBlobBuilder::new();
    for run in runs {
        let (glyphs, xforms) = builder.alloc_run_rsxform(&run.font, run.glyphs.len());
        glyphs.copy_from_slice(&run.glyphs);
        xforms.copy_from_slice(&run.xforms);
    }
    builder.make()
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::Path;
    use carto_core::style::Color;

    const SEA: &str = "Mediterranean Sea";

    fn item(text: &str) -> TextItem {
        TextItem::new(text, [0.0, 0.0], 24.0, Color::BLACK)
    }

    fn xs(runs: &[GlyphRun]) -> Vec<f32> {
        runs.iter()
            .flat_map(|r| r.positions.iter().map(|p| p.x))
            .collect()
    }

    fn glyph_count(runs: &[GlyphRun]) -> usize {
        runs.iter().map(|r| r.glyphs.len()).sum()
    }

    /// Advance of the whole (single-line) text.
    fn advance(t: &TextItem) -> f32 {
        let end = TextItem {
            align: TextAlign::End,
            ..t.clone()
        };
        -xs(&shape(&end))[0]
    }

    #[test]
    fn clusters_run_to_the_next_start_and_later_glyphs_of_a_cluster_are_empty() {
        // "fi ffi" set as fi, space, f, fi.
        assert_eq!(
            clusters(&[0, 2, 3, 4, 6], "fi ffi"),
            [0..2, 2..3, 3..4, 4..6]
        );
        // A base and its mark as two glyphs of one cluster; a right-to-left
        // run's starts descend.
        assert_eq!(clusters(&[0, 0, 3], "e\u{301}x"), [0..3, 0..0]);
        assert_eq!(clusters(&[2, 1, 0, 3], "abc"), [2..3, 1..2, 0..1]);
        // A start inside a character shows nothing.
        assert_eq!(clusters(&[1, 2], "é"), vec![Range { start: 1, end: 1 }]);
        let runs = shape(&item("Sea"));
        let shown: Vec<&str> = (runs.iter())
            .flat_map(|r| r.clusters.iter().map(|c| &"Sea"[c.clone()]))
            .collect();
        assert_eq!(shown, ["S", "e", "a"]);
    }

    #[test]
    fn pdf_runs_place_glyphs_as_the_outlines_are_placed() {
        let mut t = item(SEA);
        t.origin = [10.0, 20.0];
        let runs = pdf_runs(&t);
        let straight = shape(&t);
        let m = &runs[0].matrices[1];
        assert_eq!(
            (m.translate_x(), m.translate_y()),
            (10.0 + straight[0].positions[1].x, 20.0)
        );
        t.path = Some(Path::polyline(&[[0.0, 0.0], [400.0, 0.0]]));
        let placed = pdf_runs(&t);
        let count: usize = placed.iter().map(|r| r.glyphs.len()).sum();
        assert_eq!(count, SEA.chars().count());
        assert!(placed.iter().all(|r| r.clusters.len() == r.glyphs.len()));
    }

    #[test]
    fn shapes_one_glyph_per_letter_on_the_baseline() {
        let runs = shape(&item(SEA));
        assert_eq!(glyph_count(&runs), SEA.chars().count());
        let xs = xs(&runs);
        assert!(xs[0].abs() < 1e-3, "starts at the anchor, got {}", xs[0]);
        assert!(xs.windows(2).all(|w| w[1] > w[0]), "advances left to right");
        assert!(
            runs.iter().flat_map(|r| &r.positions).all(|p| p.y == 0.0),
            "on the baseline"
        );
    }

    #[test]
    fn nothing_to_shape_is_not_an_error() {
        assert!(shape(&item("")).is_empty());
        assert!(text_blob(&item("")).is_none());
        let no_size = TextItem {
            size: f32::NAN,
            ..item(SEA)
        };
        assert!(shape(&no_size).is_empty());
    }

    #[test]
    fn an_unknown_family_falls_back_to_the_default() {
        let mut t = item(SEA);
        t.font.family = Some("No Such Font Family 4c1d".into());
        assert_eq!(glyph_count(&shape(&t)), SEA.chars().count());
        assert!(text_blob(&t).is_some());
    }

    #[test]
    fn a_named_family_is_used() {
        let mut t = item(SEA);
        t.font.family = Some("Georgia".into());
        let runs = shape(&t);
        let family = runs[0].font.typeface().family_name();
        if family != "Georgia" {
            eprintln!("skipped: Georgia is not installed (got {family})");
            return;
        }
        assert_ne!(
            advance(&t),
            advance(&item(SEA)),
            "Georgia measures differently from the default"
        );
    }

    #[test]
    fn alignment_moves_the_text_onto_the_anchor() {
        let start = item(SEA);
        let width = advance(&start);
        assert!(width > 100.0, "17 letters at 24 px, got {width}");
        for (align, expected) in [
            (TextAlign::Start, 0.0),
            (TextAlign::Center, -width / 2.0),
            (TextAlign::End, -width),
        ] {
            let t = TextItem {
                align,
                ..start.clone()
            };
            let first = xs(&shape(&t))[0];
            assert!(
                (first - expected).abs() < 1e-2,
                "{align:?}: first glyph at {first}, expected {expected}"
            );
        }
    }

    #[test]
    fn tracking_adds_space_after_each_character() {
        let plain = item(SEA);
        let tracked = TextItem {
            tracking: 3.0,
            ..plain.clone()
        };
        let (a, b) = (xs(&shape(&plain)), xs(&shape(&tracked)));
        for (i, (a, b)) in a.iter().zip(&b).enumerate() {
            let expected = a + 3.0 * i as f32;
            assert!(
                (b - expected).abs() < 1e-2,
                "glyph {i} at {b}, expected {expected}"
            );
        }
        let n = SEA.chars().count() as f32;
        let grown = advance(&tracked) - advance(&plain);
        assert!(
            (grown - 3.0 * n).abs() < 1e-2,
            "the advance grows by 3 px per character, got {grown}"
        );
    }

    #[test]
    fn opentype_features_reach_the_shaper() {
        // Ligatures are on by default: "fi" is one glyph in a font with an
        // fi ligature and two with `liga` off.
        for family in ["Hoefler Text", "Baskerville", "Times New Roman", "Georgia"] {
            let mut t = item("fifi");
            t.font.family = Some(family.into());
            let ligated = shape(&t);
            if ligated[0].font.typeface().family_name() != family || glyph_count(&ligated) == 4 {
                continue;
            }
            t.font.features = vec![("liga".into(), 0)];
            assert_eq!(glyph_count(&shape(&t)), 4, "{family} with liga off");
            // A malformed tag is ignored rather than passed on.
            t.font.features = vec![("li".into(), 0)];
            assert_eq!(glyph_count(&shape(&t)), glyph_count(&ligated));
            return;
        }
        eprintln!("skipped: no installed font with an fi ligature");
    }

    #[test]
    fn variation_axes_reach_the_typeface() {
        let mut t = item(SEA);
        t.font.family = Some("Skia".into());
        let Some(axis) = FontMgr::new()
            .match_family_style("Skia", FontStyle::normal())
            .and_then(|tf| tf.variation_design_parameters())
            .and_then(|axes| axes.into_iter().find(|a| a.tag == Coordinate::wght))
        else {
            eprintln!("skipped: no Skia variable font with a wght axis");
            return;
        };
        t.font.variations = vec![("wght".into(), axis.max)];
        let runs = shape(&t);
        let position = runs[0]
            .font
            .typeface()
            .variation_design_position()
            .unwrap_or_default();
        let wght = position.iter().find(|c| c.axis == Coordinate::wght);
        // The face stores axis values as 16.16 fixed point.
        assert!(
            wght.is_some_and(|c| (c.value - axis.max).abs() < 1e-3),
            "wght {wght:?}, expected {}",
            axis.max
        );
    }

    #[test]
    fn line_breaks_stack_lines_each_aligned_on_the_anchor() {
        let t = TextItem {
            align: TextAlign::Center,
            ..item("Mediterranean\nSea")
        };
        let runs = shape(&t);
        let lines: Vec<(f32, f32, f32)> = runs
            .iter()
            .map(|r| {
                let first = r.positions[0];
                (first.y, first.x, r.positions.last().unwrap().x)
            })
            .collect();
        assert!(lines.len() >= 2, "two lines, got {lines:?}");
        assert_eq!(lines[0].0, 0.0, "the first line is on the baseline");
        let last = lines[lines.len() - 1];
        assert!(last.0 > 20.0, "the second line is below, got {last:?}");
        assert!(lines[0].1 < last.1, "the shorter line starts further right");
    }

    #[test]
    fn lines_are_broken_and_spaced_as_the_glyphs_are() {
        // CRLF, a blank line, a Unicode line separator, non-ASCII text (the
        // metrics count UTF-16 units, the emoji two of them) and trailing
        // spaces.
        let t = TextItem {
            align: TextAlign::Center,
            ..item("Zürich\r\nGenève  \n\n日本 😀\u{2028}Sea")
        };
        let laid_out = lines(&t);
        let texts: Vec<&str> = laid_out.iter().map(|l| l.text).collect();
        assert_eq!(texts, ["Zürich", "Genève", "", "日本 😀", "Sea"]);
        assert_eq!(laid_out[0].baseline, 0.0);
        assert!(
            laid_out
                .windows(2)
                .all(|w| w[1].baseline > w[0].baseline + 20.0),
            "{laid_out:?}"
        );
        // Each line's first run is on its baseline; the runs after it (the
        // emoji) within a fraction of a pixel.
        let runs = shape(&t);
        for line in laid_out.iter().filter(|l| !l.text.is_empty()) {
            let first = runs
                .iter()
                .find(|r| (r.positions[0].y - line.baseline).abs() < 0.5);
            assert!(
                first.is_some_and(|r| r.positions[0].y == line.baseline),
                "no run on {line:?}"
            );
        }
        // Trailing spaces take no part in alignment, which is why `lines`
        // leaves them out.
        let end = |text: &str| {
            xs(&shape(&TextItem {
                align: TextAlign::End,
                ..item(text)
            }))[0]
        };
        assert_eq!(end("Sea  "), end("Sea"));
        assert!(lines(&item("")).is_empty());
    }

    #[test]
    fn a_leading_break_starts_the_text_a_line_down() {
        let t = item("\nSea");
        let line = lines(&t)[1].baseline;
        assert!(line > 20.0, "{line}");
        let runs = shape(&t);
        assert!(
            runs.iter()
                .flat_map(|r| &r.positions)
                .all(|p| (p.y - line).abs() < 1e-3),
            "on the second line"
        );
    }

    #[test]
    fn family_names_the_face_the_glyphs_are_in() {
        let drawn = |t: &TextItem| shape(t)[0].font.typeface().family_name();
        let plain = item(SEA);
        assert_eq!(family(&plain), Some(drawn(&plain)));
        let mut t = item(SEA);
        t.font.family = Some("No Such Font Family 4c1d".into());
        assert_eq!(family(&t), Some(drawn(&plain)), "the default");
        t.font.family = Some("Georgia".into());
        assert_eq!(family(&t), Some(drawn(&t)));
    }

    fn horizontal(x0: f32, x1: f32, y: f32) -> SkPath {
        sk_path(&Path::polyline(&[[x0, y], [x1, y]]))
    }

    #[test]
    fn on_a_straight_path_glyphs_land_where_straight_text_would() {
        let runs = shape(&item(SEA));
        let placed = on_path(&runs, &horizontal(10.0, 1000.0, 50.0), [5.0, 0.0]);
        let xforms: Vec<RSXform> = placed.iter().flat_map(|r| r.xforms.clone()).collect();
        assert_eq!(xforms.len(), SEA.chars().count());
        for (x, straight) in xforms.iter().zip(xs(&runs)) {
            assert!(
                (x.scos - 1.0).abs() < 1e-5 && x.ssin.abs() < 1e-5,
                "unrotated"
            );
            assert!((x.tx - (15.0 + straight)).abs() < 1e-3, "x {x:?}");
            assert!((x.ty - 50.0).abs() < 1e-3, "on the path, {x:?}");
        }
    }

    #[test]
    fn the_perpendicular_offset_follows_the_normal() {
        // A path running downwards: the glyphs' "down" is the normal
        // (-tangent.y, tangent.x) = (-1, 0), so a positive offset moves
        // the baseline left.
        let path = sk_path(&Path::polyline(&[[100.0, 0.0], [100.0, 1000.0]]));
        let placed = on_path(&shape(&item("I")), &path, [0.0, 6.0]);
        let x = placed[0].xforms[0];
        assert!(x.scos.abs() < 1e-5 && (x.ssin - 1.0).abs() < 1e-5, "{x:?}");
        assert!((x.tx - 94.0).abs() < 1e-3, "{x:?}");
    }

    #[test]
    fn glyphs_off_either_end_of_the_path_are_dropped() {
        let n = SEA.chars().count();
        let placed = |t: &TextItem, path: &SkPath| -> Vec<RSXform> {
            on_path(&shape(t), path, [0.0, 0.0])
                .iter()
                .flat_map(|r| r.xforms.clone())
                .collect()
        };
        let past_end = placed(&item(SEA), &horizontal(0.0, 40.0, 50.0));
        assert!(
            !past_end.is_empty() && past_end.len() < n,
            "{} glyphs fit in 40 px",
            past_end.len()
        );
        assert!(past_end.iter().all(|x| x.tx < 40.0), "{past_end:?}");

        // Centred on the start of a long path: the first half has nowhere
        // to go.
        let centred = TextItem {
            align: TextAlign::Center,
            ..item(SEA)
        };
        let before_start = placed(&centred, &horizontal(0.0, 1000.0, 50.0));
        assert!(
            !before_start.is_empty() && before_start.len() < n,
            "{} glyphs after the start",
            before_start.len()
        );
        assert!(
            before_start.iter().all(|x| x.tx > -24.0),
            "{before_start:?}"
        );

        assert!(placed(&item(SEA), &SkPath::new()).is_empty(), "no path");
    }

    #[test]
    fn measure_spans_the_advance_and_the_font_height() {
        let centred = TextItem {
            align: TextAlign::Center,
            ..item(SEA)
        };
        let [x0, y0, x1, y1] = measure(&centred).unwrap();
        let width = advance(&item(SEA));
        assert!((x1 - x0 - width).abs() < 0.5, "{x0}..{x1} vs {width}");
        assert!((x0 + x1).abs() < 0.5, "centred on the anchor: {x0}..{x1}");
        assert!(y0 < -12.0 && y1 > 3.0, "24 px font: {y0}..{y1}");
        assert!(y1 - y0 < 36.0, "one line: {y0}..{y1}");
        let two_lines = measure(&TextItem {
            align: TextAlign::Center,
            ..item("Mediterranean\nSea")
        })
        .unwrap();
        assert!(two_lines[3] > y1 + 20.0, "the second line adds height");
        assert!(measure(&item("")).is_none());
    }

    #[test]
    fn quads_cover_straight_and_curved_glyphs() {
        let mut t = TextItem {
            align: TextAlign::Center,
            ..item(SEA)
        };
        t.origin = [200.0, 100.0];
        let quads = text_quads(&t);
        assert_eq!(quads.len(), SEA.chars().count());
        let m = measure(&t).unwrap();
        let (xs, ys): (Vec<f32>, Vec<f32>) = quads.iter().flatten().map(|p| (p[0], p[1])).unzip();
        let min = |v: &[f32]| v.iter().copied().fold(f32::INFINITY, f32::min);
        let max = |v: &[f32]| v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!((min(&xs) - (200.0 + m[0])).abs() < 1e-3);
        assert!((max(&xs) - (200.0 + m[2])).abs() < 1e-3);
        assert!((min(&ys) - (100.0 + m[1])).abs() < 1e-3);
        assert!((max(&ys) - (100.0 + m[3])).abs() < 1e-3);

        // Down a vertical path the glyphs stack downwards, each as wide as
        // the font is tall.
        t.origin = [300.0, 0.0];
        t.path = Some(Path::polyline(&[[50.0, 0.0], [50.0, 1000.0]]));
        let quads = text_quads(&t);
        assert_eq!(quads.len(), SEA.chars().count());
        for q in &quads {
            let width = (q[0][0] - q[3][0]).abs();
            assert!((width - (m[3] - m[1])).abs() < 1e-3, "{q:?}");
        }
        assert!(
            quads.windows(2).all(|w| w[1][0][1] > w[0][0][1]),
            "top to bottom"
        );
    }

    #[test]
    fn subpaths_join_end_to_end() {
        let mut path = Path::polyline(&[[0.0, 10.0], [20.0, 10.0]]);
        path.add_polyline(&[[0.0, 100.0], [1000.0, 100.0]]);
        let placed = on_path(&shape(&item(SEA)), &sk_path(&path), [0.0, 0.0]);
        let xforms: Vec<RSXform> = placed.iter().flat_map(|r| r.xforms.clone()).collect();
        assert_eq!(xforms.len(), SEA.chars().count(), "nothing falls off");
        assert!((xforms[0].ty - 10.0).abs() < 1e-3, "starts on the first");
        assert!(
            (xforms.last().unwrap().ty - 100.0).abs() < 1e-3,
            "continues on the second"
        );
    }

    #[test]
    fn wrapped_lines_joined_set_the_same_lines_at_the_same_baselines() {
        let t = item("Mediterranean Sea and the Adriatic Sea\n\nAegean");
        let wrapped = wrap(&t, 150.0);
        let texts: Vec<&str> = wrapped.iter().map(|l| l.text).collect();
        assert!(wrapped.len() >= 4, "{texts:?}");
        assert_eq!(texts.last(), Some(&"Aegean"));
        assert!(texts.contains(&""), "the blank line is a line: {texts:?}");
        assert!(
            (wrapped.iter().filter(|l| !l.text.is_empty()))
                .all(|l| measure(&item(l.text)).unwrap()[2] <= 150.0 + 1e-3),
            "{texts:?}"
        );
        // Each line ends where the next starts, and the last at the end.
        assert_eq!(wrapped.last().unwrap().end, t.text.len());
        for pair in wrapped.windows(2) {
            assert!(t.text[pair[0].end..].starts_with(pair[1].text));
        }
        let joined = item(&texts.join("\n"));
        let set: Vec<f32> = lines(&joined).iter().map(|l| l.baseline).collect();
        let want: Vec<f32> = wrapped.iter().map(|l| l.baseline).collect();
        assert_eq!(set.len(), want.len());
        for (a, b) in set.iter().zip(&want) {
            assert!((a - b).abs() < 1e-3, "{set:?} {want:?}");
        }
        // No width, or an unusable one, never wraps.
        assert_eq!(wrap(&t, f32::INFINITY).len(), 3);
        assert_eq!(wrap(&t, f32::NAN).len(), 3);
        assert!(wrap(&item(""), 100.0).is_empty());
    }

    #[test]
    fn path_fit_counts_the_glyphs_and_lines_on_the_path() {
        let mut t = item(SEA);
        assert_eq!(path_fit(&t), None, "straight text has no path");
        t.path = Some(Path::polyline(&[[0.0, 50.0], [1000.0, 50.0]]));
        let n = SEA.chars().count();
        assert_eq!(
            path_fit(&t),
            Some(PathFit {
                glyphs: n,
                placed: n,
                lines_drawn: 1
            })
        );
        t.path = Some(Path::polyline(&[[0.0, 50.0], [40.0, 50.0]]));
        let short = path_fit(&t).unwrap();
        assert!(short.placed > 0 && short.placed < n, "{short:?}");
        t.text = format!("{SEA}\nSea");
        t.path = Some(Path::polyline(&[[0.0, 50.0], [1000.0, 50.0]]));
        assert_eq!(path_fit(&t).unwrap().lines_drawn, 2);
    }
}
