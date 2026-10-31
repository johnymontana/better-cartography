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
//!   ToUnicode CMap mapping each glyph to the text of the first cluster it
//!   starts. A static TrueType face is subset by `subsetter` into a
//!   CIDFontType2 (`/FontFile2`), a static CFF face into a CIDFontType0
//!   (`/FontFile3 /OpenType`); any other face (variable, CFF2, Apple's
//!   `hvgl`, which PingFang is) becomes a TrueType font built from Skia's
//!   outlines at the instance it was shaped in (`super::glyf`). The subset
//!   tag is from a hash of the glyph set, so the bytes stay deterministic.
//! - A face whose licence forbids embedding (OS/2 `fsType` restricted, or
//!   bitmap only) or whose glyphs are colour images is refused, naming its
//!   family ([`FontRefusal`]); a face that forbids subsetting is embedded
//!   whole.

use std::collections::{BTreeMap, HashSet};

use carto_core::display_list::{Group, Item, LineCap, LineJoin, PathItem, Stroke, TextItem};
use pdf_writer::types::{
    CidFontType, FontFlags, LineJoinStyle, SystemInfo, TextRenderingMode, UnicodeCmap,
};
use pdf_writer::{Content, Filter, Finish, Name, Rect, Ref, Str};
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
    /// not permit embedding; outlining arrives with #862".
    pub fn message(&self) -> String {
        let why = match self.reason {
            FontRefusalReason::Restricted => "its licence does not permit embedding",
            FontRefusalReason::NoOutlines => "its glyphs are colour images, not outlines",
        };
        format!(
            "the font “{}” cannot be embedded in a PDF: {why}; outlining arrives with #862",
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

/// The first face, depth first, that text in `g` is set in and the PDF
/// cannot embed.
pub(super) fn font_refusal(g: &Group) -> Option<FontRefusal> {
    let mut seen = HashSet::new();
    let mut stack = vec![g];
    while let Some(group) = stack.pop() {
        // Depth first in drawing order: children are pushed reversed.
        let mut children = Vec::new();
        for item in &group.items {
            match item {
                Item::Group(child) => children.push(child),
                Item::Text(t) => {
                    for run in crate::text::shape(t) {
                        let typeface = run.font.typeface();
                        if !seen.insert(typeface.unique_id()) {
                            continue;
                        }
                        if let Err(reason) = classify(&typeface) {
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

/// One face the page's text is set in.
struct FontEntry {
    typeface: Typeface,
    /// The Type0 font, allocated when the face is first shown.
    font: Ref,
    program: Program,
    subset: bool,
    /// Original glyph ids to CIDs, in the order first shown.
    glyphs: GlyphRemapper,
    /// The text each CID shows: its first cluster's.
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

/// `typeface` at `size` with nothing synthetic, unhinted: what metrics and
/// outlines are read from.
fn plain(typeface: &Typeface, size: f32) -> Font {
    let mut font = Font::from_typeface(typeface.clone(), size);
    font.set_hinting(FontHinting::None);
    font.set_linear_metrics(true);
    font.set_subpixel(true);
    font
}

impl Writer {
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
        content.save_state();
        self.colour(t.paint.color, true, content, res);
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
            let cids: Vec<u16> = (run.glyphs.iter().zip(&run.clusters))
                .map(|(&g, cluster)| {
                    let cid = entry.glyphs.remap(g);
                    if let Some(text) = t.text.get(cluster.clone()).filter(|s| !s.is_empty()) {
                        entry.text.entry(cid).or_insert_with(|| text.to_string());
                    }
                    cid
                })
                .collect();
            if run.font.is_embolden() != fake_bold {
                fake_bold = run.font.is_embolden();
                if fake_bold {
                    self.colour(t.paint.color, false, content, res);
                    content.set_line_width(fake_bold_width(size));
                    content.set_line_join(LineJoinStyle::MiterJoin);
                    content.set_miter_limit(4.0);
                    content.set_text_rendering_mode(TextRenderingMode::FillStroke);
                } else {
                    content.set_text_rendering_mode(TextRenderingMode::Fill);
                }
            }
            for (cid, m) in cids.into_iter().zip(&run.matrices) {
                content.set_text_matrix(text_matrix(m, &run.font));
                content.show(Str(&cid.to_be_bytes()));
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
