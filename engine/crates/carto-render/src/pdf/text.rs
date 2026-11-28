//! Text in the PDF (#857): the glyph runs the raster backend draws
//! ([`crate::text::pdf_runs`]), set in embedded subset fonts with a
//! ToUnicode CMap, so the page can be searched and its text selected and
//! copied.
//!
//! - Every glyph is shown under its own text matrix: its placement matrix
//!   (straight, or along the item's path) times the font's skew and
//!   horizontal scale, times `diag(1, −1)` because the page's CTM is
//!   flipped; `Tf` is the font's size. Text on a path and map labels in a
//!   frame need no other case.
//! - The fill is the paint's colour, its alpha through an ExtGState, as a
//!   path's; a synthetic bold (Skia's fake bold, when a face of the weight
//!   asked for is not installed) is also stroked, as Skia outsets it.
//! - A halo is the glyph outlines ([`crate::text::glyph_paths`]) stroked
//!   `2 × width` wide with round joins, under the text, as the raster
//!   backend draws it: paths, not text, so the text is extracted once.
//! - Each face is one Type0 font (Identity-H) whose CIDs are the glyphs of
//!   a subset, numbered in the order they are first shown; `/CIDToGIDMap
//!   /Identity`, a `/W` array of the advances, a font descriptor and a
//!   ToUnicode CMap mapping each glyph to the text of the first cluster of
//!   that one glyph it shows. A cluster the map cannot say (several
//!   glyphs, reordered as a Devanagari i-matra is, or a glyph mapped to
//!   other text) is marked content with `/ActualText` its text. A static TrueType face is subset by `subsetter` into a
//!   CIDFontType2 (`/FontFile2`), a static CFF face into a CIDFontType0
//!   (`/FontFile3 /OpenType`); any other face (variable, CFF2, Apple's
//!   `hvgl`, which PingFang is) becomes a TrueType font built from Skia's
//!   outlines at the instance it was shaped in (`super::glyf`). The subset
//!   tag is from a hash of the glyph set, so the bytes stay deterministic.
//! - A face whose licence forbids embedding (OS/2 `fsType` restricted, or
//!   bitmap only) or whose glyphs are colour images is refused, naming its
//!   family ([`FontRefusal`]); a face that forbids subsetting is embedded
//!   whole.
//! - Under `FontPolicy::OutlineAll` (#862) the glyphs are not text: their
//!   outlines ([`crate::text::run_outlines`]) are filled in the text's
//!   colour, and no font is written.

use std::collections::{BTreeMap, HashSet};

use carto_core::display_list::{Group, Item, LineCap, LineJoin, PathItem, Stroke, TextItem};
use pdf_writer::types::{
    CidFontType, FontFlags, LineJoinStyle, SystemInfo, TextRenderingMode, UnicodeCmap,
};
use pdf_writer::{Content, Filter, Finish, Name, Rect, Ref, Str, TextStr};
use skia_safe::{Font, FontHinting, Matrix, Typeface};
use subsetter::GlyphRemapper;

use super::glyf;
use super::{Res, Writer};

/// Why a font cannot be embedded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontRefusalReason {
    /// Its OS/2 `fsType` is restricted licence embedding, or bitmap
    /// embedding only.
    Restricted,
    /// Its glyphs are colour images (`sbix`, `CBDT`, `COLR`, `SVG `), or it
    /// has no outlines at all.
    NoOutlines,
}

/// A font text on the page is set in that the PDF cannot embed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontRefusal {
    /// The face's family name.
    pub family: String,
    pub reason: FontRefusalReason,
}

impl FontRefusal {
    /// "the font “Ayuthaya” cannot be embedded in a PDF: its licence does
    /// not permit embedding; export with --fonts outline or outline the
    /// text (art.text_outline.add)". Outlining does not draw colour
    /// glyphs, and no slice plans them yet, so a colour face's message
    /// asks for other text or another font instead.
    pub fn message(&self) -> String {
        let why = match self.reason {
            FontRefusalReason::Restricted => {
                "its licence does not permit embedding; export with --fonts outline or outline \
                 the text (art.text_outline.add)"
            }
            FontRefusalReason::NoOutlines => {
                "its glyphs are colour images, not outlines, which PDF export does not \
                 draw yet; remove the characters set in it (such as emoji) or choose a \
                 font that has them as outlines"
            }
        };
        format!(
            "the font “{}” cannot be embedded in a PDF: {why}",
            self.family
        )
    }
}

/// `fsType` bit 1: restricted licence embedding.
const FS_RESTRICTED: u16 = 0x0002;
/// `fsType` bit 8: the font may not be subset.
const FS_NO_SUBSETTING: u16 = 0x0100;
/// `fsType` bit 9: only bitmaps may be embedded.
const FS_BITMAP_ONLY: u16 = 0x0200;

fn tag(t: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*t)
}

/// How a face is embedded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    /// Its own TrueType outlines, subset.
    TrueType,
    /// Its own CFF outlines, subset.
    Cff,
    /// A TrueType font built from Skia's outlines (`glyf`).
    Outlines,
}

/// How `typeface` is embedded, and whether it may be subset; or why not.
fn classify(typeface: &Typeface) -> Result<(Program, bool), FontRefusalReason> {
    let fs_type = (typeface.copy_table_data(tag(b"OS/2")))
        .and_then(|d| {
            d.as_bytes()
                .get(8..10)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
        })
        .unwrap_or(0);
    if fs_type & 0x000F == FS_RESTRICTED || fs_type & FS_BITMAP_ONLY != 0 {
        return Err(FontRefusalReason::Restricted);
    }
    let tags: HashSet<u32> = typeface
        .read_table_tags()
        .unwrap_or_default()
        .into_iter()
        .collect();
    let has = |t: &[u8; 4]| tags.contains(&tag(t));
    if [b"sbix", b"CBDT", b"COLR", b"SVG "].iter().any(|t| has(t)) {
        return Err(FontRefusalReason::NoOutlines);
    }
    let subset = fs_type & FS_NO_SUBSETTING == 0;
    let variable = has(b"fvar")
        && typeface
            .variation_design_position()
            .is_some_and(|c| !c.is_empty());
    let program = if variable {
        Program::Outlines
    } else if has(b"glyf") {
        Program::TrueType
    } else if has(b"CFF ") {
        Program::Cff
    } else if has(b"CFF2") || has(b"hvgl") {
        Program::Outlines
    } else {
        return Err(FontRefusalReason::NoOutlines);
    };
    Ok((program, subset))
}

/// Whether a PDF can embed `typeface`, or why not: the font report's
/// test (#862), the same one the writer refuses by.
pub(crate) fn embeddability(typeface: &Typeface) -> Result<(), FontRefusalReason> {
    classify(typeface).map(|_| ())
}

/// The first face, depth first, that text in `g` is set in and the PDF
/// cannot embed for a reason `refused` admits.
pub(super) fn font_refusal(
    g: &Group,
    refused: &dyn Fn(FontRefusalReason) -> bool,
) -> Option<FontRefusal> {
    let mut seen = HashSet::new();
    let mut stack = vec![g];
    while let Some(group) = stack.pop() {
        // Depth first in drawing order: children are pushed reversed.
        let mut children = Vec::new();
        for item in group
            .items
            .iter()
            .chain(group.mask.iter().flat_map(|mask| &mask.items))
        {
            match item {
                Item::Group(child) => children.push(child),
                Item::Text(t) => {
                    for run in crate::text::shape(t) {
                        let typeface = run.font.typeface();
                        if !seen.insert(typeface.unique_id()) {
                            continue;
                        }
                        if let Err(reason) = classify(&typeface)
                            && refused(reason)
                        {
                            return Some(FontRefusal {
                                family: typeface.family_name(),
                                reason,
                            });
                        }
                    }
                }
                Item::Path(_) | Item::Image(_) => {}
            }
        }
        stack.extend(children.into_iter().rev());
    }
    None
}

/// The first text, depth first, that is not set as asked: a substituted
/// family or a character no installed font has (`FontPolicy::Refuse`,
/// #862). Text in a map frame's `"map"` group (its labels) says so, with
/// the frame's name and the labelled layer's id, since its font is the
/// layer's label style ([`crate::font_report::MapText`]).
pub(super) fn font_issue(g: &Group) -> Option<crate::font_report::FontIssue> {
    use crate::font_report::{FontIssue, MapText};
    let mut stack: Vec<(&Group, Option<MapText>)> = vec![(g, None)];
    while let Some((group, map)) = stack.pop() {
        let mut children = Vec::new();
        for item in group
            .items
            .iter()
            .chain(group.mask.iter().flat_map(|mask| &mask.items))
        {
            match item {
                Item::Group(child) => {
                    let child_map = match &map {
                        // A labelled layer's labels: `"<layer id>-labels"`.
                        Some(map) => Some(
                            match (child.id.as_deref()).and_then(|id| id.strip_suffix("-labels")) {
                                Some(layer) => MapText {
                                    layer_id: Some(layer.to_string()),
                                    ..map.clone()
                                },
                                None => map.clone(),
                            },
                        ),
                        // A map frame's group holds its `"map"` group.
                        None if child.name.as_deref() == Some("map") => Some(MapText {
                            frame: group.name.clone(),
                            layer_id: None,
                        }),
                        None => None,
                    };
                    children.push((child, child_map));
                }
                Item::Text(t) => {
                    let fonts = crate::font_report::item_fonts(t);
                    if let Some(issue) = FontIssue::of(&fonts) {
                        return Some(FontIssue {
                            map_text: map,
                            ..issue
                        });
                    }
                }
                Item::Path(_) | Item::Image(_) => {}
            }
        }
        stack.extend(children.into_iter().rev());
    }
    None
}

/// One face the page's text is set in.
struct FontEntry {
    typeface: Typeface,
    /// The Type0 font, allocated when the face is first shown.
    font: Ref,
    program: Program,
    subset: bool,
    /// Original glyph ids to CIDs, in the order first shown.
    glyphs: GlyphRemapper,
    /// The text each CID shows: that of the first cluster of one glyph it
    /// is ([`cluster_spans`]).
    text: BTreeMap<u16, String>,
}

/// Every face text is set in, in the order first shown.
#[derive(Default)]
pub(super) struct Fonts {
    list: Vec<FontEntry>,
}

impl Fonts {
    /// The entry of `typeface`, added (with its Type0 font's reference
    /// from `alloc`) the first time.
    fn entry(&mut self, typeface: &Typeface, alloc: &mut dyn FnMut() -> Ref) -> &mut FontEntry {
        let id = typeface.unique_id();
        let i = match self.list.iter().position(|e| e.typeface.unique_id() == id) {
            Some(i) => i,
            None => {
                // `check` refused what cannot be embedded before anything
                // was written; anything else is drawn from its outlines.
                let (program, subset) = classify(typeface).unwrap_or((Program::Outlines, true));
                self.list.push(FontEntry {
                    typeface: typeface.clone(),
                    font: alloc(),
                    program,
                    subset,
                    glyphs: GlyphRemapper::new(),
                    text: BTreeMap::new(),
                });
                self.list.len() - 1
            }
        };
        &mut self.list[i]
    }
}

/// Skia's fake bold outset at `size` (`SkScalerContext`): 1/24 of the size
/// at 9 pt and below, 1/32 at 36 pt and above, linear between. The outline
/// is stroked this wide, so it grows by half of it on every side.
fn fake_bold_width(size: f32) -> f32 {
    let (k0, k1, v0, v1) = (9.0, 36.0, 1.0 / 24.0, 1.0 / 32.0);
    let ratio = if size <= k0 {
        v0
    } else if size >= k1 {
        v1
    } else {
        v0 + (v1 - v0) * (size - k0) / (k1 - k0)
    };
    size * ratio
}

/// The text matrix of a glyph placed by `m` (glyph space, y down, to
/// output) in `font`: `m × skew × scale_x × diag(1, −1)`.
fn text_matrix(m: &Matrix, font: &Font) -> [f32; 6] {
    let (a, c, e) = (m.scale_x(), m.skew_x(), m.translate_x());
    let (b, d, f) = (m.skew_y(), m.scale_y(), m.translate_y());
    let (sx, k) = (font.scale_x(), font.skew_x());
    [a * sx, b * sx, -a * k - c, -b * k - d, e, f]
}

/// A name PDF can carry: the PostScript name's printable ASCII, without
/// the delimiters a name cannot hold.
fn base_name(typeface: &Typeface) -> String {
    let name = typeface
        .post_script_name()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| typeface.family_name());
    let clean: String = name
        .chars()
        .filter(|c| c.is_ascii_graphic() && !"()<>[]{}/%#".contains(*c))
        .collect();
    if clean.is_empty() {
        "Font".into()
    } else {
        clean
    }
}

/// Six capitals from a hash of the face's name, its variation instance and
/// its glyph set (FNV-1a), the same for the same subset in every export
/// and different for two instances of one variable face.
fn subset_tag(name: &str, typeface: &Typeface, glyphs: &GlyphRemapper) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |b: u8| {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    name.bytes().for_each(&mut eat);
    for c in typeface.variation_design_position().unwrap_or_default() {
        (*c.axis).to_be_bytes().into_iter().for_each(&mut eat);
        c.value
            .to_bits()
            .to_be_bytes()
            .into_iter()
            .for_each(&mut eat);
    }
    for g in glyphs.remapped_gids() {
        g.to_be_bytes().into_iter().for_each(&mut eat);
    }
    (0..6)
        .map(|i| char::from(b'A' + ((h >> (i * 10)) % 26) as u8))
        .collect()
}

/// The glyphs of one cluster of a run, and the text a reader extracts
/// from them when the ToUnicode map cannot say it.
#[derive(Debug, PartialEq, Eq)]
struct Span {
    /// Indices of the run's glyphs.
    glyphs: std::ops::Range<usize>,
    /// The cluster's text, as `/ActualText`, or `None` when each glyph's
    /// ToUnicode entry is its text.
    actual_text: Option<String>,
}

/// A run's glyphs as [`cluster_spans`] reads them.
struct Shown<'a> {
    /// Each glyph's cluster ([`crate::text::GlyphRun::clusters`]).
    clusters: &'a [std::ops::Range<usize>],
    /// The face's glyph ids.
    glyphs: &'a [u16],
    /// Their CIDs.
    cids: &'a [u16],
    /// The item's text.
    text: &'a str,
}

/// A run's glyphs grouped into their clusters (consecutive glyphs with
/// one cluster start), adding to `to_unicode` (CID to text, the first
/// mapping a CID gets wins) what each glyph shows.
///
/// The ToUnicode map is one text a glyph for the whole font, so it can
/// only say a cluster of one glyph whose entry is that cluster's text. A
/// cluster of several glyphs (a base and its marks, a Devanagari i-matra
/// shaped before its consonant) or one glyph whose entry another cluster
/// set (a glyph that shows "न" here and "नि" elsewhere) is marked
/// content with `/ActualText` its text, which readers that honour it
/// (poppler, Acrobat) extract instead of the glyphs' entries. For those
/// that do not (PDFKit), each glyph of such a cluster that has no entry
/// yet maps to the cluster's character whose `nominal` glyph it is, and
/// the first glyph left over to the characters left over, so no
/// character is lost, though a reordered one is read in glyph order.
fn cluster_spans(
    run: &Shown,
    nominal: &dyn Fn(char) -> u16,
    to_unicode: &mut BTreeMap<u16, String>,
) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut i = 0;
    while i < run.cids.len() {
        let start = run.clusters.get(i).map_or(usize::MAX, |c| c.start);
        let mut end = i + 1;
        while end < run.cids.len() && run.clusters.get(end).map(|c| c.start) == Some(start) {
            end += 1;
        }
        let shown = (run.clusters.get(i))
            .and_then(|c| run.text.get(c.clone()))
            .unwrap_or("");
        let actual_text = if end - i == 1 {
            if !shown.is_empty() {
                (to_unicode.entry(run.cids[i])).or_insert_with(|| shown.to_string());
            }
            let mapped = to_unicode.get(&run.cids[i]).map_or("", String::as_str);
            (!shown.is_empty() && mapped != shown).then(|| shown.to_string())
        } else if shown.is_empty() {
            None
        } else {
            let mut left: Vec<char> = shown.chars().collect();
            let mut unmatched = None;
            for k in i..end {
                let glyph = run.glyphs.get(k).copied().unwrap_or(0);
                match left.iter().position(|&c| nominal(c) == glyph && glyph != 0) {
                    Some(at) => {
                        let c = left.remove(at);
                        (to_unicode.entry(run.cids[k])).or_insert_with(|| c.to_string());
                    }
                    None => {
                        unmatched.get_or_insert(k);
                    }
                }
            }
            if let Some(k) = unmatched.filter(|_| !left.is_empty()) {
                (to_unicode.entry(run.cids[k])).or_insert_with(|| left.into_iter().collect());
            }
            Some(shown.to_string())
        };
        spans.push(Span {
            glyphs: i..end,
            actual_text,
        });
        i = end;
    }
    spans
}

/// `typeface` at `size` with nothing synthetic, unhinted: what metrics and
/// outlines are read from.
fn plain(typeface: &Typeface, size: f32) -> Font {
    let mut font = Font::from_typeface(typeface.clone(), size);
    font.set_hinting(FontHinting::None);
    font.set_linear_metrics(true);
    font.set_subpixel(true);
    font
}

impl Writer<'_> {
    pub(super) fn write_text(&mut self, t: &TextItem, content: &mut Content, res: &mut Res) {
        let runs = crate::text::pdf_runs(t);
        if runs.iter().all(|r| r.glyphs.is_empty()) {
            return;
        }
        if let Some(halo) = t
            .halo
            .as_ref()
            .filter(|h| h.width.is_finite() && h.width > 0.0)
        {
            let stroke = Stroke {
                cap: LineCap::Butt,
                join: LineJoin::Round,
                ..Stroke::new(halo.color, 2.0 * halo.width)
            };
            let outlines = crate::text::run_outlines(&runs, &mut |_| Ok(()))
                .expect("unlimited glyph path admission");
            for outline in outlines {
                self.write_path(
                    &PathItem {
                        path: crate::svg::display_path(&outline),
                        fill: None,
                        stroke: Some(stroke.clone()),
                        feature: None,
                    },
                    content,
                    res,
                );
            }
        }
        if self.outline_text {
            // The glyphs' outlines filled in the text's colour (#862).
            let outlines = crate::text::run_outlines(&runs, &mut |_| Ok(()))
                .expect("unlimited glyph path admission");
            content.save_state();
            self.overprint(Some(&t.paint), None, content, res);
            self.colour(&t.paint, true, content, res);
            for outline in outlines {
                super::path_ops(content, &crate::svg::display_path(&outline));
                content.fill_nonzero();
            }
            content.restore_state();
            return;
        }
        content.save_state();
        self.overprint(Some(&t.paint), Some(&t.paint), content, res);
        self.colour(&t.paint, true, content, res);
        content.begin_text();
        let mut fake_bold = false;
        for run in runs.iter().filter(|r| !r.glyphs.is_empty()) {
            let typeface = run.font.typeface();
            let next = &mut self.next;
            let entry = self.fonts.entry(&typeface, &mut || {
                let r = Ref::new(*next);
                *next += 1;
                r
            });
            let name = res.font(entry.font);
            let size = run.font.size();
            content.set_font(Name(name.as_bytes()), size);
            let cids: Vec<u16> = run.glyphs.iter().map(|&g| entry.glyphs.remap(g)).collect();
            let spans = cluster_spans(
                &Shown {
                    clusters: &run.clusters,
                    glyphs: &run.glyphs,
                    cids: &cids,
                    text: &t.text,
                },
                &|c| typeface.unichar_to_glyph(c as i32),
                &mut entry.text,
            );
            if run.font.is_embolden() != fake_bold {
                fake_bold = run.font.is_embolden();
                if fake_bold {
                    self.colour(&t.paint, false, content, res);
                    content.set_line_width(fake_bold_width(size));
                    content.set_line_join(LineJoinStyle::MiterJoin);
                    content.set_miter_limit(4.0);
                    content.set_text_rendering_mode(TextRenderingMode::FillStroke);
                } else {
                    content.set_text_rendering_mode(TextRenderingMode::Fill);
                }
            }
            for span in spans {
                if let Some(actual) = &span.actual_text {
                    content
                        .begin_marked_content_with_properties(Name(b"Span"))
                        .properties()
                        .actual_text(TextStr(actual));
                }
                for i in span.glyphs.clone() {
                    content.set_text_matrix(text_matrix(&run.matrices[i], &run.font));
                    content.show(Str(&cids[i].to_be_bytes()));
                }
                if span.actual_text.is_some() {
                    content.end_marked_content();
                }
            }
        }
        content.end_text();
        content.restore_state();
    }

    /// Every font text was set in, after the page and its forms.
    pub(super) fn write_fonts(&mut self) {
        let fonts = std::mem::take(&mut self.fonts);
        for entry in fonts.list {
            self.write_font(entry);
        }
    }

    fn write_font(&mut self, mut entry: FontEntry) {
        let typeface = entry.typeface.clone();
        let unit = plain(&typeface, 1000.0);
        if !entry.subset {
            for g in 0..typeface.count_glyphs().min(usize::from(u16::MAX)) as u16 {
                entry.glyphs.remap(g);
            }
        }
        let originals: Vec<u16> = entry.glyphs.remapped_gids().collect();
        let mut name = base_name(&typeface);
        // The font program, and the program actually written.
        let mut program = entry.program;
        let mut bytes = match program {
            Program::TrueType | Program::Cff => typeface
                .to_font_bytes()
                .and_then(|(data, index)| subsetter::subset(&data, index, &entry.glyphs).ok()),
            Program::Outlines => None,
        };
        if bytes.is_none() {
            program = Program::Outlines;
            bytes = Some(outline_font(&typeface, &originals, &name));
            // Built glyph `i` is CID `i`, as the remapper numbered them.
        }
        let bytes = bytes.unwrap_or_default();
        if entry.subset {
            name = format!("{}+{name}", subset_tag(&name, &typeface, &entry.glyphs));
        }

        let (cid_font, descriptor, file, cmap) =
            (self.alloc(), self.alloc(), self.alloc(), self.alloc());
        let system = SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"Identity"),
            supplement: 0,
        };
        self.pdf
            .type0_font(entry.font)
            .base_font(Name(name.as_bytes()))
            .encoding_predefined(Name(b"Identity-H"))
            .descendant_font(cid_font)
            .to_unicode(cmap);

        let mut widths = vec![0.0f32; originals.len()];
        unit.get_widths(&originals, &mut widths);
        {
            let mut cid = self.pdf.cid_font(cid_font);
            cid.subtype(match program {
                Program::Cff => CidFontType::Type0,
                Program::TrueType | Program::Outlines => CidFontType::Type2,
            })
            .base_font(Name(name.as_bytes()))
            .system_info(system)
            .font_descriptor(descriptor)
            .default_width(0.0);
            if program != Program::Cff {
                cid.cid_to_gid_map_predefined(Name(b"Identity"));
            }
            cid.widths()
                .consecutive(0, widths.iter().map(|w| (w * 1000.0).round() / 1000.0));
        }

        let (_, m) = unit.metrics();
        let bounds = typeface.bounds();
        let bbox = if bounds.is_empty() {
            Rect::new(m.x_min, -m.bottom, m.x_max, -m.top)
        } else {
            Rect::new(
                bounds.left * 1000.0,
                -bounds.bottom * 1000.0,
                bounds.right * 1000.0,
                -bounds.top * 1000.0,
            )
        };
        let italic_angle = (typeface.copy_table_data(tag(b"post")))
            .and_then(|d| {
                (d.as_bytes().get(4..8)).map(|b| i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
            })
            .map_or(0.0, |fixed| fixed as f32 / 65536.0);
        let mut flags = FontFlags::SYMBOLIC;
        if typeface.is_fixed_pitch() {
            flags |= FontFlags::FIXED_PITCH;
        }
        if typeface.is_italic() || italic_angle != 0.0 {
            flags |= FontFlags::ITALIC;
        }
        let weight = *typeface.font_style().weight();
        let cap_height = if m.cap_height > 0.0 {
            m.cap_height
        } else {
            -m.ascent
        };
        {
            let mut d = self.pdf.font_descriptor(descriptor);
            d.name(Name(name.as_bytes()))
                .flags(flags)
                .bbox(bbox)
                .italic_angle(italic_angle)
                .ascent(-m.ascent)
                .descent(-m.descent)
                .cap_height(cap_height)
                .stem_v(10.0 + 0.244 * (weight as f32 - 50.0).max(0.0));
            match program {
                Program::Cff => d.font_file3(file),
                Program::TrueType | Program::Outlines => d.font_file2(file),
            };
        }
        let encoded = self.encode(&bytes);
        let mut stream = self.pdf.stream(file, &encoded);
        if self.compress {
            stream.filter(Filter::FlateDecode);
        }
        match program {
            Program::Cff => {
                stream.pair(Name(b"Subtype"), Name(b"OpenType"));
            }
            Program::TrueType | Program::Outlines => {
                stream.pair(Name(b"Length1"), bytes.len() as i32);
            }
        }
        stream.finish();

        let mut unicode = UnicodeCmap::new(Name(b"Custom"), system);
        for (cid, text) in &entry.text {
            unicode.pair_with_multiple(*cid, text.chars());
        }
        let data = unicode.finish();
        let encoded = self.encode(data.as_slice());
        let mut stream = self.pdf.cmap(cmap, &encoded);
        if self.compress {
            stream.filter(Filter::FlateDecode);
        }
        stream.finish();
    }
}

/// A TrueType font of `originals`' outlines in `typeface` as Skia draws
/// them (`glyf`), glyph `i` the `i`-th of them.
fn outline_font(typeface: &Typeface, originals: &[u16], name: &str) -> Vec<u8> {
    let em = f32::from(glyf::UNITS_PER_EM);
    let font = plain(typeface, em);
    let mut advances = vec![0.0f32; originals.len()];
    font.get_widths(originals, &mut advances);
    let glyphs: Vec<glyf::Glyph> = (originals.iter().zip(&advances))
        .map(|(&g, &advance)| glyf::Glyph {
            contours: font
                .get_path(g)
                .map(|p| glyf::contours(&p))
                .unwrap_or_default(),
            advance: advance.round().clamp(0.0, f32::from(u16::MAX)) as u16,
        })
        .collect();
    let (_, m) = font.metrics();
    let family = typeface.family_name();
    glyf::truetype(
        &glyphs,
        &glyf::Header {
            postscript_name: name,
            family: &family,
            ascender: (-m.ascent).round() as i16,
            descender: (-m.descent).round() as i16,
            italic_angle: 0.0,
            fixed_pitch: typeface.is_fixed_pitch(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(
        clusters: &[std::ops::Range<usize>],
        glyphs: &[u16],
        cids: &[u16],
        text: &str,
        map: &mut BTreeMap<u16, String>,
    ) -> Vec<Span> {
        // Each character's nominal glyph: its code point's low byte.
        let nominal = |c: char| (c as u32 & 0xFF) as u16;
        let run = Shown {
            clusters,
            glyphs,
            cids,
            text,
        };
        cluster_spans(&run, &nominal, map)
    }

    #[test]
    fn a_cluster_of_several_glyphs_or_a_glyph_mapped_elsewhere_has_actual_text() {
        let mut map = BTreeMap::new();
        // "नि" shaped as the i-matra (U+093F, glyph 0x3F, CID 1) before न
        // (U+0928, glyph 0x28, CID 2), one cluster; then "न" alone.
        let text = "निन";
        let got = spans(
            &[0..6, 0..0, 6..9],
            &[0x3F, 0x28, 0x28],
            &[1, 2, 2],
            text,
            &mut map,
        );
        assert_eq!(
            got,
            [
                Span {
                    glyphs: 0..2,
                    actual_text: Some("नि".into())
                },
                Span {
                    glyphs: 2..3,
                    actual_text: None
                }
            ]
        );
        // Each glyph of the cluster maps to its own character.
        assert_eq!(
            map,
            BTreeMap::from([(1, "\u{93F}".to_string()), (2, "न".to_string())])
        );
        // A ligature is one glyph whose entry is its cluster's text; the
        // same glyph showing other text later is marked.
        let got = spans(
            &[0..2, 2..3, 3..5],
            &[0x90, 0x78, 0x90],
            &[3, 4, 3],
            "fixfj",
            &mut map,
        );
        assert_eq!(
            got.iter()
                .map(|s| s.actual_text.as_deref())
                .collect::<Vec<_>>(),
            [None, None, Some("fj")]
        );
        assert_eq!((map[&3].as_str(), map[&4].as_str()), ("fi", "x"));
        // A cluster's glyph that is no character's nominal glyph (a
        // substituted mark) takes the characters left over.
        let got = spans(&[0..3, 0..0], &[0x65, 0x99], &[5, 6], "e\u{301}", &mut map);
        assert_eq!(got[0].actual_text.as_deref(), Some("e\u{301}"));
        assert_eq!((map[&5].as_str(), map[&6].as_str()), ("e", "\u{301}"));
    }
}
