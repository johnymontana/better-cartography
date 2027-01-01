//! The PDF writer (#848): pages of the display list as a vector PDF,
//! through `pdf-writer` (owner decision D-4, MIT/Apache-2.0), not Skia's
//! PDF backend. This is the one `display_list → PDF` path.
//!
//! The display list is in page points, y down, its origin the top-left
//! corner of the exported box (ADR 0015, [`crate::page`]); the page's
//! content stream opens with `1 0 0 -1 0 H cm` to flip it into PDF's y-up
//! space, so every coordinate and [`Group::transform`] is written as the
//! list has it. The output is PDF 1.7: object 1 the catalog, 2 the page
//! tree, then each page and its content stream (3 and 4 for the first, 5
//! and 6 for the second, …), the optional content groups ([`ocg`]), then
//! form XObjects, image XObjects and ExtGStates in the order they are met,
//! page by page, the fonts and the document information last
//! ([`write_pdf_document`]; [`write_pdf_page`] is its one-page document).
//! Each page has its own MediaBox and BleedBox, the exported box, and
//! TrimBox, the trim box in it (inset by the bleed when bleed is
//! exported), so pages of different sizes share a file. A page has a
//! transparency group in DeviceRGB and no background: paper is white.
//! Fonts and ExtGStates are shared by every page that uses them.
//!
//! What is drawn as the raster backend draws it (`raster::draw_group_with`):
//! a group with an opacity below 1, a blend mode other than normal or a
//! clip is isolated, so it is a form XObject with an isolated transparency
//! group (`/I true`; on a page with CMYK or spot paint a form whose groups
//! all blend normally is `/I false`, which draws the same and lets an
//! overprint inside it keep the inks under it, #868), placed under an
//! ExtGState with its opacity (`/ca`,
//! `/CA`) and blend mode (`/BM`); its transform and then its clip (`W n`)
//! open the form. A PDF clip alone does not isolate, which is why a clipped
//! group needs the form (`Group::clip`). Paths are `m`/`l`/`c` (a quadratic
//! is raised to the cubic it equals) and `h`, filled by their fill rule;
//! strokes always set `w`, `J`, `j` and Skia's miter limit `4 M`, and `d`
//! for a dash Skia draws. Untagged colours are DeviceRGB; CMYK is
//! ICCBased or DeviceCMYK and a spot ink a Separation, with overprint
//! through an ExtGState (#868, [`color`](self::color)); a colour's alpha is
//! an ExtGState `/ca` or `/CA`. A fill and stroke
//! with any alpha are painted in two passes, because `B` would composite
//! them as one object, and Skia composites them separately.
//!
//! Text (#857) is set from the shaped glyph runs the raster backend draws
//! (`text::pdf_runs`), never shaped again: each glyph under its own text
//! matrix, in a Type0 font with Identity-H encoding whose CIDs are the
//! glyphs of an embedded subset, and a ToUnicode CMap from each glyph's
//! cluster, so the text can be searched, selected and copied
//! ([`text`](self::text) has the details). A halo is the glyph outlines
//! stroked, not text, so the text is extracted once.
//!
//! Images (#863) are image XObjects at their own pixel size, their alpha a
//! soft mask ([`images`](self::images)). The map frames a page's caller
//! names get one optional content group per layer ([`ocg`]), so a PDF
//! reader's Layers panel can hide each frame's layers.
//!
//! Gradients and patterns (#875) are drawn where and as `raster::set_paint`
//! draws them. A gradient is a shading pattern, axial or radial, whose
//! stops are a stitching function, its stop alphas a luminosity soft mask
//! ([`shading`](self::shading)); a pattern is a coloured tiling pattern of
//! its image, sampled nearest as Skia does, its paint's alpha the
//! ExtGState's ([`pattern`](self::pattern)). A pattern's space is the
//! page's, or the form's in a form XObject, not the current transform, so
//! the writer tracks the transform from that space to the items' (`ctm`)
//! and puts it in each pattern's matrix. Text is painted in its colour, as
//! the raster backend paints it. A gradient or a pattern is drawn in RGB;
//! only a paint's own colour is printed in its CMYK or spot ink.
//!
//! Groups with opacity masks use vector transparency forms. A knockout
//! masks earlier marks in its isolation group. Images are sampled only for
//! an effect's clipped page-space region, at the caller's physical DPI.
//! Export retains vector siblings and refuses to flatten spot ink.
//!
//! A spot ink under a gradient, a pattern or a blend mode other than
//! normal, or named as a PDF colorant (All, None or a process ink), is
//! refused for good ([`spot_refusal`]); and a font whose licence forbids
//! embedding, or whose glyphs are colour images (emoji), is refused before
//! anything is written, naming the font
//! ([`check`], [`FontRefusal`]; no slice plans colour glyphs yet).
//!
//! # Font policy (#862)
//!
//! [`PdfOptions::fonts`] says what happens to text: [`FontPolicy::Embed`]
//! (the default) embeds its fonts as above; [`FontPolicy::OutlineAll`]
//! fills every glyph's outline as a path instead, so the PDF has no font
//! at all and a font whose licence forbids embedding is no obstacle (map
//! labels in frames included; colour glyphs, which have no outlines, are
//! still refused); [`FontPolicy::Refuse`] refuses, before anything is
//! written, text whose requested family is not installed, characters no
//! installed font has ([`crate::font_report`]) and fonts that cannot be
//! embedded ([`check_with`], [`PdfError::FontPolicy`]).
//!
//! The bytes depend only on the input: no creation date, no file
//! identifier; the producer is "Better Cartography" and the title the
//! caller's ([`PdfOptions::title`]).
//!
//! [`write_pdfx_document`] writes the same pages as a PDF/X-4 file (#899,
//! ADR 0016): an output intent with the press's embedded ICC profile, XMP
//! metadata, the PDF/X keys, a file identifier hashed from the content,
//! and RGB in an ICCBased sRGB space ([`pdfx`](self::pdfx)). Without it,
//! not a byte changes.

use std::collections::{BTreeMap, HashMap};

use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Group, IDENTITY_TRANSFORM, Item, LineCap, LineJoin, Mask,
    Paint, Path, PathCmd, PathItem, Stroke,
};
use carto_core::style::Color;
use pdf_writer::types::{
    BlendMode as PdfBlend, ColorSpaceOperand, LineCapStyle, LineJoinStyle, MaskType,
};
use pdf_writer::writers::Resources;
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, TextStr};

mod color;
mod composite;
mod effects;
mod glyf;
mod images;
mod ocg;
mod pattern;
mod pdfx;
mod plates;
mod shading;
mod text;

pub(crate) use color::drawn_spot_inks;
pub use color::{
    IccProfiles, SpotReason, SpotRefusal, has_tagged, overprint_warnings, spot_alternate_warnings,
    spot_refusal,
};
pub use effects::{DEFAULT_EFFECT_DPI, PdfEffectRegion, effect_regions};
pub use ocg::{PdfFrame, PdfPageLayers, optional_content_names};
pub use pdfx::{
    OutputProfile, PDFX_VERSION, PdfxDate, PdfxProfile, PdfxRefusal, pdfx_content_refusal,
    pdfx_refusal, read_output_profile, srgb_icc,
};
pub use plates::{PdfPlateSource, write_pdf_plates};
pub(crate) use text::embeddability;
pub use text::{FontRefusal, FontRefusalReason};

pub use carto_core::print_preset::FontPolicy;

/// The page a display list is written on, all in the list's y-down page
/// space whose origin is the exported box's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfPage {
    /// `[width, height]` in points of the exported box
    /// (`page::output_size`): the MediaBox.
    pub size_pt: [f64; 2],
    /// `[x0, y0, x1, y1]`: `[b, b, W + b, H + b]` with bleed `b`
    /// exported, `[0, 0, W, H]` without.
    pub trim_box: [f64; 4],
    /// `[0, 0, size_pt]`.
    pub bleed_box: [f64; 4],
}

impl PdfPage {
    /// A page of `size_pt` with no bleed: every box is the whole page.
    pub fn trimmed(size_pt: [f64; 2]) -> Self {
        let all = [0.0, 0.0, size_pt[0], size_pt[1]];
        PdfPage {
            size_pt,
            trim_box: all,
            bleed_box: all,
        }
    }

    /// A page whose trim box is `trim_pt` with `bleed_pt` around it on
    /// every side, all of it exported.
    pub fn with_bleed(trim_pt: [f64; 2], bleed_pt: f64) -> Self {
        let size_pt = [trim_pt[0] + 2.0 * bleed_pt, trim_pt[1] + 2.0 * bleed_pt];
        PdfPage {
            size_pt,
            trim_box: [
                bleed_pt,
                bleed_pt,
                trim_pt[0] + bleed_pt,
                trim_pt[1] + bleed_pt,
            ],
            bleed_box: [0.0, 0.0, size_pt[0], size_pt[1]],
        }
    }
}

/// How [`write_pdf_document`] writes.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfOptions {
    /// The document's `/Title`; none when `None`.
    pub title: Option<String>,
    /// Deflate the content streams (`/FlateDecode`); `true` by default.
    pub compress: bool,
    /// Resolution of localized image effects, in physical page pixels per inch.
    pub effect_dpi: f64,
    /// What text's fonts become (#862); embedded by default.
    pub fonts: FontPolicy,
}

impl Default for PdfOptions {
    fn default() -> Self {
        PdfOptions {
            title: None,
            compress: true,
            effect_dpi: DEFAULT_EFFECT_DPI,
            fonts: FontPolicy::Embed,
        }
    }
}

/// Why [`write_pdf_document`] wrote nothing.
#[derive(Debug, thiserror::Error)]
pub enum PdfError {
    /// A spot ink that cannot be a Separation (#868).
    #[error("{}", .0.message())]
    Spot(SpotRefusal),
    /// A font the PDF cannot embed (#857).
    #[error("{}", .0.message())]
    Font(FontRefusal),
    /// Text [`FontPolicy::Refuse`] refuses (#862).
    #[error("{}", .0.message())]
    FontPolicy(Box<crate::font_report::FontIssue>),
    #[error("a PDF page needs a finite, positive size, not {0:?}")]
    Page([f64; 2]),
    #[error("a PDF needs at least one page")]
    NoPages,
    /// What PDF/X-4 cannot carry (#899).
    #[error("{}", .0.message())]
    Pdfx(PdfxRefusal),
    #[error(
        "The effect on “{group}” would rasterize the spot ink “{ink}”. Remove the effect or explicitly convert the spot to process color."
    )]
    EffectSpot { group: String, ink: String },
    #[error("PDF export was stopped before publication")]
    Cancelled,
    #[error("PDF effect fallback: {0}")]
    Effect(String),
    #[error("Terrain PDF: {0}")]
    Plate(String),
    #[error(
        "PDF needs too many nested knockout passes; enable Symbol Levels to combine adjacent erasers"
    )]
    KnockoutDepth,
}

/// Whether [`write_pdf_document`] can write `dl` with its fonts embedded:
/// [`check_with`] under [`FontPolicy::Embed`].
pub fn check(dl: &DisplayList) -> Result<(), PdfError> {
    check_with(dl, FontPolicy::Embed)
}

/// Whether [`write_pdf_document`] can write `dl` under `fonts`: not when a
/// group exceeds the knockout limit, then what
/// [`spot_refusal`] finds, then the first font its text is set in that
/// cannot be embedded ([`FontRefusal`]; under [`FontPolicy::OutlineAll`]
/// only one without outlines), then under [`FontPolicy::Refuse`] the first
/// text that is not set as asked ([`crate::font_report::FontIssue`]).
/// Shapes the text, as writing does; the page size is not checked.
pub fn check_with(dl: &DisplayList, fonts: FontPolicy) -> Result<(), PdfError> {
    if dl.root.contains_knockout() {
        composite::check_knockout_depth(&dl.root, 0)?;
    }
    if let Some(refusal) = spot_refusal(dl) {
        return Err(PdfError::Spot(refusal));
    }
    // Outlines need no font: only a face without outlines stays refused.
    let refused = |reason: FontRefusalReason| {
        fonts != FontPolicy::OutlineAll || reason == FontRefusalReason::NoOutlines
    };
    if let Some(refusal) = text::font_refusal(&dl.root, &refused) {
        return Err(PdfError::Font(refusal));
    }
    if fonts == FontPolicy::Refuse
        && let Some(issue) = text::font_issue(&dl.root)
    {
        return Err(PdfError::FontPolicy(Box::new(issue)));
    }
    Ok(())
}

/// `dl` as a one-page PDF without optional content: the one-page
/// [`write_pdf_document`].
pub fn write_pdf_page(
    dl: &DisplayList,
    page: &PdfPage,
    opts: &PdfOptions,
) -> Result<Vec<u8>, PdfError> {
    write_pdf_document(&[(dl, *page, PdfPageLayers::default())], opts)
}

/// `pages` as one PDF, a page each, in order (see the module
/// documentation): each display list on its page, with an optional
/// content group per layer of the map frames its [`PdfPageLayers`] names.
/// Refuses what [`check_with`] finds on any page under
/// [`PdfOptions::fonts`], a page size that is not
/// finite and positive, and no pages; nothing is written then.
pub fn write_pdf_document(
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    opts: &PdfOptions,
) -> Result<Vec<u8>, PdfError> {
    write_pdf_document_with(pages, opts, &IccProfiles::default())
}

/// [`write_pdf_document`] with the ICC profiles tagged CMYK is read in
/// (#868, [`IccProfiles::of_lists`]): CMYK whose profile is among them is
/// ICCBased, other CMYK DeviceCMYK.
pub fn write_pdf_document_with(
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    opts: &PdfOptions,
    profiles: &IccProfiles,
) -> Result<Vec<u8>, PdfError> {
    write_pdf_controlled(pages, opts, profiles, None, &mut || true)
}

/// [`write_pdf_document_with`] as a PDF/X-4 file for the output condition
/// of `pdfx` (#899, [`pdfx`](self::pdfx)). Refuses, before anything is
/// written, what that refuses and what [`pdfx_refusal`] finds: an output
/// profile that is not a 'prtr' CMYK or RGB profile, page boxes that do not
/// nest, and spot inks or DeviceCMYK under an RGB output intent.
pub fn write_pdfx_document(
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    opts: &PdfOptions,
    profiles: &IccProfiles,
    pdfx: &PdfxProfile,
) -> Result<Vec<u8>, PdfError> {
    write_pdf_controlled(pages, opts, profiles, Some(pdfx), &mut || true)
}

/// Write vector page content with bounded cancellation checks while sampling effect tiles.
pub fn write_pdf_controlled(
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    opts: &PdfOptions,
    profiles: &IccProfiles,
    pdfx: Option<&PdfxProfile>,
    keep_going: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>, PdfError> {
    write_document(pages, opts, profiles, pdfx, keep_going, None)
}

fn write_document(
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    opts: &PdfOptions,
    profiles: &IccProfiles,
    pdfx: Option<&PdfxProfile>,
    keep_going: &mut dyn FnMut() -> bool,
    plates: Option<&mut plates::Job<'_>>,
) -> Result<Vec<u8>, PdfError> {
    if pages.is_empty() {
        return Err(PdfError::NoPages);
    }
    for (dl, page, _) in pages {
        check_with(dl, opts.fonts)?;
        let [w, h] = page.size_pt;
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return Err(PdfError::Page(page.size_pt));
        }
    }
    if let Some(refusal) = pdfx.and_then(|p| pdfx_refusal(pages, profiles, p)) {
        return Err(PdfError::Pdfx(refusal));
    }
    let count = i32::try_from(pages.len()).map_err(|_| PdfError::NoPages)?;
    let mut writer = Writer {
        keep_going,
        pdf: plates
            .as_ref()
            .map_or_else(Pdf::new, |job| Pdf::with_capacity(job.capacity)),
        next: 3 + 2 * count,
        gstates: BTreeMap::new(),
        inverse_transfer: None,
        art_masks: HashMap::new(),
        mask_colors: composite::MaskColor::Rgb,
        contains_knockouts: false,
        effect_placements: HashMap::new(),
        failure: None,
        fonts: text::Fonts::default(),
        compress: opts.compress,
        images: BTreeMap::new(),
        plate_slots: plates.as_ref().map(|p| p.slots()).unwrap_or_default(),
        ocgs: Vec::new(),
        wraps: HashMap::new(),
        outline_text: opts.fonts == FontPolicy::OutlineAll,
        ctm: IDENTITY_TRANSFORM,
        shadings: BTreeMap::new(),
        patterns: BTreeMap::new(),
        masks: BTreeMap::new(),
        colors: color::Spaces::new(profiles.clone()),
        pdfx: None,
    };
    let (catalog, tree) = (Ref::new(1), Ref::new(2));
    let page_refs: Vec<(Ref, Ref)> = (0..count)
        .map(|i| (Ref::new(3 + 2 * i), Ref::new(4 + 2 * i)))
        .collect();
    let plan = ocg::Plan::new(pages);
    writer.ocgs = plan.names.iter().map(|_| writer.alloc()).collect();
    if let Some(p) = pdfx {
        writer.begin_pdfx(p);
    }
    {
        let oc_name = writer.oc_config_name();
        let mut c = writer.pdf.catalog(catalog);
        c.pages(tree);
        plan.write_properties(&mut c, &writer.ocgs, oc_name);
        pdfx::write_catalog(&mut c, writer.pdfx.as_ref());
    }
    writer
        .pdf
        .pages(tree)
        .kids(page_refs.iter().map(|(p, _)| *p))
        .count(count);
    plan.write_groups(&mut writer.pdf, &writer.ocgs);
    writer.write_intent_profile();

    for (((dl, page, _), (page_ref, contents)), wraps) in
        pages.iter().zip(&page_refs).zip(plan.wraps)
    {
        writer.contains_knockouts = dl.root.contains_knockout();
        writer.effect_placements = effects::placements(dl, page.size_pt, opts.effect_dpi)?;
        writer.wraps = wraps;
        writer.write_page(dl, page, tree, *page_ref, *contents);
        if let Some(error) = writer.failure.take() {
            return Err(error);
        }
    }
    writer.write_fonts();
    if let Some(job) = plates {
        job.embed(&mut writer)?;
    }

    if writer.finish_pdfx(opts.title.as_deref()) {
        return Ok(writer.pdf.finish());
    }
    let info = writer.alloc();
    let mut doc = writer.pdf.document_info(info);
    doc.producer(TextStr("Better Cartography"));
    if let Some(title) = &opts.title {
        doc.title(TextStr(title));
    }
    doc.finish();
    Ok(writer.pdf.finish())
}

impl Writer<'_> {
    /// One page: its content stream, then the page object.
    fn write_page(
        &mut self,
        dl: &DisplayList,
        page: &PdfPage,
        tree: Ref,
        page_ref: Ref,
        contents: Ref,
    ) {
        let [w, h] = page.size_pt;
        let hm = h as f32;
        let mut content = Content::new();
        let flip = [1.0, 0.0, 0.0, -1.0, 0.0, hm];
        content.transform(flip);
        self.ctm = flip;
        self.art_masks.clear();
        let mut res = Res::default();
        // Tagged paint blends in CMYK (#868).
        self.colors.cmyk_groups = has_tagged(&dl.root);
        if !dl.root.knockout {
            self.write_group(&dl.root, &mut content, &mut res);
        }
        let blend = self.blend_space();
        let bytes = self.encode(&content.finish());

        let pdf_rect = |[x0, y0, x1, y1]: [f64; 4]| {
            Rect::new(x0 as f32, hm - y1 as f32, x1 as f32, hm - y0 as f32)
        };
        {
            let mut p = self.pdf.page(page_ref);
            p.parent(tree)
                .media_box(pdf_rect([0.0, 0.0, w, h]))
                .bleed_box(pdf_rect(page.bleed_box))
                .trim_box(pdf_rect(page.trim_box))
                .contents(contents);
            res.write(p.resources());
            blend.write(p.group().transparency().isolated(true).color_space());
        }
        let mut stream = self.pdf.stream(contents, &bytes);
        if self.compress {
            stream.filter(Filter::FlateDecode);
        }
        stream.finish();
    }
}

/// The half side of a form XObject's bounding box, in its parent's points:
/// a validated node cannot reach beyond it (ADR 0015).
const FORM_EXTENT: f32 = carto_core::art::MAX_ART_EXTENT_PT as f32;

/// An ExtGState's entries: `/ca`, `/CA` (as `f32` bits), `/BM`, a
/// luminosity `/SMask` (the object number of its group, #875), and the
/// fill's and stroke's overprint (`/op`, `/OP`, with `/OPM 1`; #868).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct GsKey {
    fill_alpha: Option<u32>,
    stroke_alpha: Option<u32>,
    blend: Option<u8>,
    soft_mask: Option<composite::SoftMaskKey>,
    overprint: Option<(bool, bool)>,
}

/// The resources one content stream uses, in the order it met them.
#[derive(Default)]
struct Res {
    xobjects: Vec<Ref>,
    gstates: Vec<Ref>,
    fonts: Vec<Ref>,
    /// Image XObjects (#863), `/Im<n>`.
    images: Vec<Ref>,
    /// Optional content groups (#863) by their place in the document's,
    /// `/oc<place + 1>`.
    properties: Vec<(usize, Ref)>,
    /// Shading and tiling patterns (#875), `/P<n>`.
    patterns: Vec<Ref>,
    /// Shadings painted by `sh` (#875), `/Sh<n>`.
    shadings: Vec<Ref>,
    /// ICCBased and Separation colour spaces (#868), `/CS<n>`.
    color_spaces: Vec<Ref>,
}

impl Res {
    fn font(&mut self, r: Ref) -> String {
        if !self.fonts.contains(&r) {
            self.fonts.push(r);
        }
        format!("F{}", r.get())
    }

    fn gstate(&mut self, r: Ref) -> String {
        if !self.gstates.contains(&r) {
            self.gstates.push(r);
        }
        format!("GS{}", r.get())
    }

    fn xobject(&mut self, r: Ref) -> String {
        if !self.xobjects.contains(&r) {
            self.xobjects.push(r);
        }
        format!("Fx{}", r.get())
    }

    fn image(&mut self, r: Ref) -> String {
        if !self.images.contains(&r) {
            self.images.push(r);
        }
        format!("Im{}", r.get())
    }

    fn color_space(&mut self, r: Ref) -> String {
        if !self.color_spaces.contains(&r) {
            self.color_spaces.push(r);
        }
        format!("CS{}", r.get())
    }

    fn pattern(&mut self, r: Ref) -> String {
        if !self.patterns.contains(&r) {
            self.patterns.push(r);
        }
        format!("P{}", r.get())
    }

    fn shading(&mut self, r: Ref) -> String {
        if !self.shadings.contains(&r) {
            self.shadings.push(r);
        }
        format!("Sh{}", r.get())
    }

    fn property(&mut self, ocg: usize, r: Ref) -> String {
        if !self.properties.contains(&(ocg, r)) {
            self.properties.push((ocg, r));
        }
        format!("oc{}", ocg + 1)
    }

    fn write(&self, mut res: Resources<'_>) {
        if !self.xobjects.is_empty() || !self.images.is_empty() {
            let mut dict = res.x_objects();
            for r in &self.xobjects {
                let name = format!("Fx{}", r.get());
                dict.pair(Name(name.as_bytes()), *r);
            }
            for r in &self.images {
                let name = format!("Im{}", r.get());
                dict.pair(Name(name.as_bytes()), *r);
            }
        }
        if !self.properties.is_empty() {
            let mut dict = res.insert(Name(b"Properties")).dict();
            for (ocg, r) in &self.properties {
                let name = format!("oc{}", ocg + 1);
                dict.pair(Name(name.as_bytes()), *r);
            }
        }
        if !self.gstates.is_empty() {
            let mut dict = res.ext_g_states();
            for r in &self.gstates {
                let name = format!("GS{}", r.get());
                dict.pair(Name(name.as_bytes()), *r);
            }
        }
        if !self.fonts.is_empty() {
            let mut dict = res.fonts();
            for r in &self.fonts {
                let name = format!("F{}", r.get());
                dict.pair(Name(name.as_bytes()), *r);
            }
        }
        if !self.color_spaces.is_empty() {
            let mut dict = res.color_spaces();
            for r in &self.color_spaces {
                let name = format!("CS{}", r.get());
                dict.pair(Name(name.as_bytes()), *r);
            }
        }
        if !self.patterns.is_empty() {
            let mut dict = res.patterns();
            for r in &self.patterns {
                let name = format!("P{}", r.get());
                dict.pair(Name(name.as_bytes()), *r);
            }
        }
        if !self.shadings.is_empty() {
            let mut dict = res.shadings();
            for r in &self.shadings {
                let name = format!("Sh{}", r.get());
                dict.pair(Name(name.as_bytes()), *r);
            }
        }
    }
}

struct Writer<'a> {
    keep_going: &'a mut dyn FnMut() -> bool,
    pdf: Pdf,
    next: i32,
    /// Every ExtGState written, shared by every stream that uses it.
    gstates: BTreeMap<GsKey, Ref>,
    inverse_transfer: Option<Ref>,
    /// An embedded mask is independent of the channel its artwork is drawn in.
    art_masks: HashMap<(*const Mask, [u32; 6]), composite::SoftMaskKey>,
    mask_colors: composite::MaskColor,
    contains_knockouts: bool,
    effect_placements: HashMap<*const Group, effects::Placement>,
    failure: Option<PdfError>,
    /// Every font text is set in, in the order met; written last.
    fonts: text::Fonts,
    compress: bool,
    /// Every image XObject written, shared by every item showing it.
    images: BTreeMap<images::ImageKey, Ref>,
    /// Plate samples are streamed only after their exact clipped image op
    /// has made it into the page. No sampling in a filter or luminosity mask.
    plate_slots: BTreeMap<u64, Option<Ref>>,
    /// The document's optional content groups, in order.
    ocgs: Vec<Ref>,
    /// The current page's groups wrapped in optional content
    /// ([`ocg::Plan::wraps`]).
    wraps: HashMap<*const Group, Vec<usize>>,
    /// Text is filled outlines, not fonts ([`FontPolicy::OutlineAll`]).
    outline_text: bool,
    /// The transform from the space a pattern is in (the page's default
    /// space, or the form's in a form XObject) to the space the items being
    /// written are in (#875): a pattern's matrix starts with it.
    ctm: [f32; 6],
    /// Every shading written (#875), shared by every pattern and soft mask
    /// that uses it.
    shadings: BTreeMap<shading::ShadingKey, Ref>,
    /// Every shading and tiling pattern written (#875), shared by every
    /// item that paints with it in the same space.
    patterns: BTreeMap<PatternKey, Ref>,
    /// Every soft mask group written for a gradient's stop alphas (#875).
    masks: BTreeMap<shading::MaskKey, Ref>,
    /// CMYK and spot colour spaces (#868).
    colors: color::Spaces,
    /// The PDF/X-4 output intent and sRGB space (#899); `None` for a plain
    /// PDF.
    pdfx: Option<pdfx::State>,
}

/// What a pattern is shared by (#875): what it paints and its matrix (as
/// `f32` bits).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PatternKey {
    /// A shading pattern of the shading.
    Shading(i32, [u32; 6]),
    /// A tiling pattern of the image XObject.
    Tiling(i32, [u32; 6]),
}

/// `m` as `f32` bits, `-0` as `0`, for keys.
fn matrix_bits(m: [f32; 6]) -> [u32; 6] {
    m.map(|v| (v + 0.0).to_bits())
}

/// The transform that applies `first`, then `second` (the CTM after
/// `first cm` under `second`).
fn then(first: [f32; 6], second: [f32; 6]) -> [f32; 6] {
    let [a, b, c, d, e, f] = first;
    let [a2, b2, c2, d2, e2, f2] = second;
    [
        a * a2 + b * c2,
        a * b2 + b * d2,
        c * a2 + d * c2,
        c * b2 + d * d2,
        e * a2 + f * c2 + e2,
        e * b2 + f * d2 + f2,
    ]
}

impl Writer<'_> {
    fn alloc(&mut self) -> Ref {
        let r = Ref::new(self.next);
        self.next += 1;
        r
    }

    fn encode(&self, bytes: &[u8]) -> Vec<u8> {
        if self.compress {
            miniz_oxide::deflate::compress_to_vec_zlib(bytes, 6)
        } else {
            bytes.to_vec()
        }
    }

    /// The ExtGState of `key`, written the first time it is used.
    fn gstate(&mut self, key: GsKey) -> Ref {
        if let Some(r) = self.gstates.get(&key) {
            return *r;
        }
        let r = self.alloc();
        let inverse = key
            .soft_mask
            .filter(|m| m.invert)
            .map(|_| self.inverse_transfer());
        let mut gs = self.pdf.ext_graphics(r);
        if let Some(a) = key.fill_alpha {
            gs.non_stroking_alpha(f32::from_bits(a));
        }
        if let Some(a) = key.stroke_alpha {
            gs.stroking_alpha(f32::from_bits(a));
        }
        if let Some(b) = key.blend {
            gs.blend_mode(pdf_blend(BlendMode::ALL[usize::from(b)]));
        }
        if let Some(mask) = key.soft_mask {
            let mut sm = gs.soft_mask();
            sm.subtype(if mask.alpha {
                MaskType::Alpha
            } else {
                MaskType::Luminosity
            })
            .group(Ref::new(mask.form));
            if let Some(inverse) = inverse {
                sm.transfer_function(inverse);
            }
        }
        if let Some((fill, stroke)) = key.overprint {
            gs.overprint(stroke)
                .overprint_fill(fill)
                .overprint_mode(pdf_writer::types::OverprintMode::IgnoreZeroChannel);
        }
        gs.finish();
        self.gstates.insert(key, r);
        r
    }

    fn write_items(&mut self, items: &[Item], content: &mut Content, res: &mut Res) {
        if self.contains_knockouts
            && items
                .iter()
                .any(|item| matches!(item, Item::Group(g) if g.erases_backdrop()))
        {
            self.ordered_knockouts(items, content, res);
            return;
        }
        for item in items {
            self.write_item(item, content, res);
        }
    }

    fn write_item(&mut self, item: &Item, content: &mut Content, res: &mut Res) {
        if !self.plate_slots.is_empty() {
            if self.failure.is_some() {
                return;
            }
            if !(self.keep_going)() {
                self.failure = Some(PdfError::Cancelled);
                return;
            }
        }
        match item {
            Item::Group(g) => {
                let opened = self.begin_optional(g, content, res);
                self.write_group(g, content, res);
                for _ in 0..opened {
                    content.end_marked_content();
                }
            }
            Item::Path(p) => self.write_path(p, content, res),
            Item::Text(t) => self.write_text(t, content, res),
            Item::Image(i) => self.write_image(i, content, res),
        }
    }

    fn write_group(&mut self, g: &Group, content: &mut Content, res: &mut Res) {
        // Nothing is inside an empty clip; `W n` needs a path.
        if g.clip.as_ref().is_some_and(Path::is_empty) {
            return;
        }
        let outer_ctm = self.ctm;
        if !is_form(g) {
            if g.is_transformed() {
                content.save_state();
                content.transform(g.transform);
                self.ctm = then(g.transform, outer_ctm);
                self.write_items(&g.items, content, res);
                self.ctm = outer_ctm;
                content.restore_state();
            } else {
                self.write_items(&g.items, content, res);
            }
            return;
        }
        let form = self.alloc();
        let mask = g.mask.as_ref().map(|m| self.art_mask(m, g.transform));
        let alpha = g.opacity.clamp(0.0, 1.0).to_bits();
        let gs = self.gstate(GsKey {
            fill_alpha: Some(alpha),
            stroke_alpha: Some(alpha),
            blend: Some(blend_index(g.blend)),
            soft_mask: mask,
            overprint: None,
        });
        let mut inner = Content::new();
        let mut inner_res = Res::default();
        // A pattern in the form is in the form's space, which is the
        // group's parent's (the form has no `/Matrix`).
        self.ctm = IDENTITY_TRANSFORM;
        if g.is_transformed() {
            inner.transform(g.transform);
            self.ctm = g.transform;
        }
        if let Some(clip) = &g.clip {
            path_ops(&mut inner, clip);
            match clip.fill_rule {
                FillRule::NonZero => inner.clip_nonzero(),
                FillRule::EvenOdd => inner.clip_even_odd(),
            };
            inner.end_path();
        }
        if g.effects.is_empty() {
            self.write_items(&g.items, &mut inner, &mut inner_res);
        } else if self.failure.is_none() {
            self.failure = self
                .write_filtered_items(g, &mut inner, &mut inner_res)
                .err();
        }
        self.ctm = outer_ctm;
        let bytes = self.encode(&inner.finish());
        let blend = self.blend_space();
        let mut xobject = self.pdf.form_xobject(form, &bytes);
        xobject.bbox(Rect::new(
            -FORM_EXTENT,
            -FORM_EXTENT,
            FORM_EXTENT,
            FORM_EXTENT,
        ));
        if self.compress {
            xobject.filter(Filter::FlateDecode);
        }
        // On a page with tagged paint a form whose groups all blend
        // normally is non-isolated, so an overprint inside it keeps the
        // inks under the form (#868): for normal blending the result is
        // the same. A form with another blend mode stays isolated, and
        // `overprint_warnings` says its overprint is knocked out.
        let isolated = self.mask_colors != composite::MaskColor::Rgb
            || !self.colors.cmyk_groups
            || color::first_blend(g).is_some();
        blend.write(
            xobject
                .group()
                .transparency()
                .isolated(isolated)
                .color_space(),
        );
        inner_res.write(xobject.resources());
        xobject.finish();
        let gs = res.gstate(gs);
        let fx = res.xobject(form);
        content.save_state();
        content.set_parameters(Name(gs.as_bytes()));
        content.x_object(Name(fx.as_bytes()));
        content.restore_state();
    }

    fn write_path(&mut self, item: &PathItem, content: &mut Content, res: &mut Res) {
        let fill = item.fill.as_ref();
        let stroke = drawn(item);
        if item.path.is_empty() || (fill.is_none() && stroke.is_none()) {
            return;
        }
        // The box a gradient in `Bounds` spans, as `raster::draw_path`
        // takes it: once an item, only when a paint has a gradient.
        let bounds = if (fill.into_iter())
            .chain(stroke.map(|s| &s.paint))
            .any(|p| p.gradient.is_some())
        {
            item.path.bounds()
        } else {
            None
        };
        let fill_ink = fill.map(|f| self.ink(f, bounds, 0.0));
        let stroke_ink = stroke.map(|s| self.ink(&s.paint, bounds, s.width));
        content.save_state();
        if let Some(s) = stroke {
            stroke_state(content, s);
        }
        // Only a paint's own colour overprints: a gradient or a pattern is
        // drawn in RGB (#868).
        let own = |ink: Option<Ink>| matches!(ink, Some(Ink::Own));
        self.overprint(
            fill.filter(|_| own(fill_ink)),
            stroke.map(|s| &s.paint).filter(|_| own(stroke_ink)),
            content,
            res,
        );
        let opaque = |ink: Ink, paint: &Paint| match ink {
            Ink::Colour(c) => c.a == 255,
            Ink::Own => paint.color.a == 255,
            Ink::Pattern { .. } | Ink::Nothing => false,
        };
        match (fill.zip(fill_ink), stroke.zip(stroke_ink)) {
            // `B` composites the fill and stroke as one object, which only
            // looks as Skia's two draws do when both are opaque colours.
            (Some((f, fi)), Some((s, si))) if opaque(fi, f) && opaque(si, &s.paint) => {
                self.set_ink_color(fi, f, true, content, res);
                self.set_ink_color(si, &s.paint, false, content, res);
                path_ops(content, &item.path);
                match item.path.fill_rule {
                    FillRule::NonZero => content.fill_nonzero_and_stroke(),
                    FillRule::EvenOdd => content.fill_even_odd_and_stroke(),
                };
            }
            (fill_ink, stroke_ink) => {
                if let Some((f, ink)) = fill_ink {
                    self.paint_with(ink, f, true, content, res, &mut |content| {
                        path_ops(content, &item.path);
                        match item.path.fill_rule {
                            FillRule::NonZero => content.fill_nonzero(),
                            FillRule::EvenOdd => content.fill_even_odd(),
                        };
                    });
                }
                if let Some((s, ink)) = stroke_ink {
                    self.paint_with(ink, &s.paint, false, content, res, &mut |content| {
                        path_ops(content, &item.path);
                        content.stroke();
                    });
                }
            }
        }
        content.restore_state();
    }

    /// What `paint` draws an item whose path has `bounds` with, as
    /// `raster::set_paint` chooses it: its pattern, else its gradient where
    /// it applies, else its own colour ([`Ink::Own`]). `stroke_width` is the
    /// stroke's, or 0 for a fill: how far the paint reaches beyond the
    /// bounds.
    fn ink(&mut self, paint: &Paint, bounds: Option<[f32; 4]>, stroke_width: f32) -> Ink {
        if let Some(pattern) = &paint.pattern
            && let Some(ink) = self.tiling_ink(pattern, paint.color)
        {
            return ink;
        }
        match paint.gradient_for(bounds) {
            Some(g) => self
                .gradient_ink(g, bounds, stroke_width)
                .unwrap_or(Ink::Own),
            None => Ink::Own,
        }
    }

    /// Paint with `ink` of `paint` (the fill when `fill`) what `draw`
    /// writes. A pattern is set in its own `q … Q`, so that its ExtGState
    /// (a soft mask, an alpha) is not left for the next pass.
    fn paint_with(
        &mut self,
        ink: Ink,
        paint: &Paint,
        fill: bool,
        content: &mut Content,
        res: &mut Res,
        draw: &mut dyn FnMut(&mut Content),
    ) {
        match ink {
            Ink::Nothing => {}
            Ink::Colour(_) | Ink::Own => {
                self.set_ink_color(ink, paint, fill, content, res);
                self.alpha(ink_alpha(ink, paint), fill, content, res);
                draw(content);
            }
            Ink::Pattern {
                pattern,
                alpha,
                mask,
            } => {
                content.save_state();
                // A stroke always sets `/ca`: the fill pass before it on the
                // same item may have left a translucent colour's there.
                if !fill || alpha.is_some() || mask.is_some() {
                    let alpha = alpha.map(|a| (f32::from(a) / 255.0).to_bits());
                    // A stroke takes `/CA`; poppler strokes a pattern as a
                    // fill clipped to the stroke, under `/ca`. A pattern's
                    // cell does not inherit either, so this pass setting
                    // both draws the stroke once at its alpha everywhere.
                    let gs = self.gstate(GsKey {
                        fill_alpha: if fill {
                            alpha
                        } else {
                            Some(alpha.unwrap_or(1.0f32.to_bits()))
                        },
                        stroke_alpha: alpha.filter(|_| !fill),
                        blend: None,
                        soft_mask: mask.map(composite::SoftMaskKey::luminosity),
                        overprint: None,
                    });
                    let name = res.gstate(gs);
                    content.set_parameters(Name(name.as_bytes()));
                }
                let name = res.pattern(pattern);
                if fill {
                    content.set_fill_color_space(ColorSpaceOperand::Pattern);
                    content.set_fill_pattern(std::iter::empty(), Name(name.as_bytes()));
                } else {
                    content.set_stroke_color_space(ColorSpaceOperand::Pattern);
                    content.set_stroke_pattern(std::iter::empty(), Name(name.as_bytes()));
                }
                draw(content);
                content.restore_state();
            }
        }
    }

    /// Set the fill (`fill`) or stroke colour of `p` (in its CMYK or spot
    /// colour space when tagged, #868), its alpha through an ExtGState.
    fn colour(&mut self, p: &Paint, fill: bool, content: &mut Content, res: &mut Res) {
        self.set_color(p, fill, content, res);
        self.alpha(p.color.a, fill, content, res);
    }

    /// Set the colour `ink` paints `p` with: `p`'s own (tagged) colour, or
    /// a gradient's solid colour in sRGB.
    fn set_ink_color(
        &mut self,
        ink: Ink,
        p: &Paint,
        fill: bool,
        content: &mut Content,
        res: &mut Res,
    ) {
        match ink {
            Ink::Colour(c) => self.set_srgb(c, fill, content, res),
            Ink::Own => self.set_color(p, fill, content, res),
            Ink::Pattern { .. } | Ink::Nothing => {}
        }
    }

    /// Set the fill (`fill`) or stroke colour `c` in sRGB: DeviceRGB
    /// (`rg`, `RG`), or the ICCBased sRGB space in a PDF/X file (#899).
    fn set_srgb(&mut self, c: Color, fill: bool, content: &mut Content, res: &mut Res) {
        let c = self.mask_color(c);
        match self.srgb_space() {
            Some(space) => {
                let rgb = [c.r, c.g, c.b].map(|v| f32::from(v) / 255.0);
                color::set_in(content, res, space, fill, &rgb);
            }
            None => set_rgb(content, c, fill),
        }
    }

    /// Set the fill (`fill`) or stroke alpha `a` through an ExtGState,
    /// when it is below 255.
    fn alpha(&mut self, a: u8, fill: bool, content: &mut Content, res: &mut Res) {
        if a < 255 {
            let alpha = Some((f32::from(a) / 255.0).to_bits());
            let key = if fill {
                GsKey {
                    fill_alpha: alpha,
                    ..GsKey::default()
                }
            } else {
                GsKey {
                    stroke_alpha: alpha,
                    ..GsKey::default()
                }
            };
            let gs = self.gstate(key);
            let name = res.gstate(gs);
            content.set_parameters(Name(name.as_bytes()));
        }
    }
}

/// What a fill or a stroke is painted with (#875).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ink {
    /// The paint's own colour, in its CMYK or spot colour space when it is
    /// tagged (#868), its alpha an ExtGState's.
    Own,
    /// A solid colour of a gradient, in sRGB, its alpha an ExtGState's.
    Colour(Color),
    /// A shading or tiling pattern, with a pattern paint's alpha or a
    /// gradient's stop alphas as a soft mask (its group).
    Pattern {
        pattern: Ref,
        alpha: Option<u8>,
        mask: Option<Ref>,
    },
    /// Nothing, as Skia draws a pattern it cannot sample.
    Nothing,
}

/// The alpha a solid `ink` paints `paint` at.
fn ink_alpha(ink: Ink, paint: &Paint) -> u8 {
    match ink {
        Ink::Colour(c) => c.a,
        _ => paint.color.a,
    }
}

/// Whether `g` is written as a form XObject (a transparency group): the
/// rule `raster::draw_group_with` draws a layer by.
fn is_form(g: &Group) -> bool {
    g.isolates()
}

/// The item's stroke when it draws a line ([`Stroke::is_drawn`]).
fn drawn(item: &PathItem) -> Option<&Stroke> {
    item.stroke.as_ref().filter(|s| s.is_drawn())
}

fn set_rgb(content: &mut Content, c: Color, fill: bool) {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| f32::from(v) / 255.0);
    if fill {
        content.set_fill_rgb(r, g, b);
    } else {
        content.set_stroke_rgb(r, g, b);
    }
}

fn stroke_state(content: &mut Content, s: &Stroke) {
    content.set_line_width(s.width);
    content.set_line_cap(match s.cap {
        LineCap::Butt => LineCapStyle::ButtCap,
        LineCap::Round => LineCapStyle::RoundCap,
        LineCap::Square => LineCapStyle::ProjectingSquareCap,
    });
    content.set_line_join(match s.join {
        LineJoin::Miter => LineJoinStyle::MiterJoin,
        LineJoin::Round => LineJoinStyle::RoundJoin,
        LineJoin::Bevel => LineJoinStyle::BevelJoin,
    });
    // `raster` never sets one, so Skia's default 4 applies; PDF's is 10.
    content.set_miter_limit(4.0);
    if let Some(dash) = &s.dash
        && dash_is_drawn(dash)
    {
        content.set_dash_pattern(dash.iter().copied(), 0.0);
    }
}

/// A dash Skia draws (`PathEffect::dash`) and SVG keeps: an even number of
/// finite, non-negative lengths that add up to more than zero. Any other
/// dash draws a solid line. The predicate of `svg::dash_is_drawn`.
fn dash_is_drawn(dash: &[f32]) -> bool {
    !dash.is_empty()
        && dash.len().is_multiple_of(2)
        && dash.iter().all(|v| v.is_finite() && *v >= 0.0)
        && dash.iter().sum::<f32>() > 0.0
}

/// `path` as path construction operators. A segment with no current point
/// (before any move, or after a close) starts a new subpath at the last
/// move's point, as Skia does.
fn path_ops(content: &mut Content, path: &Path) {
    let mut start = [0.0f32; 2];
    let mut current: Option<[f32; 2]> = None;
    for cmd in &path.commands {
        match *cmd {
            PathCmd::MoveTo(p) => {
                content.move_to(p[0], p[1]);
                start = p;
                current = Some(p);
            }
            PathCmd::Close => {
                if current.take().is_some() {
                    content.close_path();
                }
            }
            PathCmd::LineTo(p) | PathCmd::QuadTo(_, p) | PathCmd::CubicTo(_, _, p) => {
                let p0 = current.unwrap_or_else(|| {
                    content.move_to(start[0], start[1]);
                    start
                });
                match *cmd {
                    PathCmd::LineTo(_) => {
                        content.line_to(p[0], p[1]);
                    }
                    PathCmd::QuadTo(c, _) => {
                        // The cubic a quadratic equals: c1 = p0 + 2/3 (c − p0),
                        // c2 = p + 2/3 (c − p).
                        let lerp = |a: [f32; 2]| {
                            [
                                a[0] + 2.0 / 3.0 * (c[0] - a[0]),
                                a[1] + 2.0 / 3.0 * (c[1] - a[1]),
                            ]
                        };
                        let (c1, c2) = (lerp(p0), lerp(p));
                        content.cubic_to(c1[0], c1[1], c2[0], c2[1], p[0], p[1]);
                    }
                    PathCmd::CubicTo(c1, c2, _) => {
                        content.cubic_to(c1[0], c1[1], c2[0], c2[1], p[0], p[1]);
                    }
                    PathCmd::MoveTo(_) | PathCmd::Close => unreachable!("matched above"),
                }
                current = Some(p);
            }
        }
    }
}

fn blend_index(mode: BlendMode) -> u8 {
    BlendMode::ALL
        .iter()
        .position(|m| *m == mode)
        .expect("BlendMode::ALL has every mode") as u8
}

fn pdf_blend(mode: BlendMode) -> PdfBlend {
    match mode {
        BlendMode::Normal => PdfBlend::Normal,
        BlendMode::Multiply => PdfBlend::Multiply,
        BlendMode::Screen => PdfBlend::Screen,
        BlendMode::Overlay => PdfBlend::Overlay,
        BlendMode::Darken => PdfBlend::Darken,
        BlendMode::Lighten => PdfBlend::Lighten,
        BlendMode::SoftLight => PdfBlend::SoftLight,
        BlendMode::HardLight => PdfBlend::HardLight,
    }
}

#[cfg(test)]
mod document_tests;
#[cfg(test)]
pub(crate) mod tests;
