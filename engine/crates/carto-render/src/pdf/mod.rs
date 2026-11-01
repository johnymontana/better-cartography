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
//! What it cannot encode yet is refused before anything is written, naming
//! the slice that adds it ([`unsupported`]): gradients and patterns
//! (#875); a spot ink under a gradient, a pattern or a blend mode other
//! than normal, or named as a PDF colorant (All, None or a process ink), is
//! refused for good ([`spot_refusal`]); and a font whose licence forbids
//! embedding, or whose glyphs are colour images (emoji), is refused naming
//! the font
//! ([`check`], [`FontRefusal`]; outlining a restricted font arrives with
//! #862, and no slice plans colour glyphs yet).
//!
//! The bytes depend only on the input: no creation date, no file
//! identifier; the producer is "Better Cartography" and the title the
//! caller's ([`PdfOptions::title`]).

use std::collections::{BTreeMap, HashMap};

use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Group, Item, LineCap, LineJoin, Paint, Path, PathCmd,
    PathItem, Stroke,
};
use carto_core::style::Color;
use pdf_writer::types::{BlendMode as PdfBlend, LineCapStyle, LineJoinStyle};
use pdf_writer::writers::Resources;
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, TextStr};

mod color;
mod glyf;
mod images;
mod ocg;
mod text;

pub use color::{
    IccProfiles, SpotReason, SpotRefusal, has_tagged, overprint_warnings, spot_alternate_warnings,
    spot_refusal,
};
pub use ocg::{PdfFrame, PdfPageLayers, optional_content_names};
pub use text::{FontRefusal, FontRefusalReason};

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfOptions {
    /// The document's `/Title`; none when `None`.
    pub title: Option<String>,
    /// Deflate the content streams (`/FlateDecode`); `true` by default.
    pub compress: bool,
}

impl Default for PdfOptions {
    fn default() -> Self {
        PdfOptions {
            title: None,
            compress: true,
        }
    }
}

/// What the writer cannot encode yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedKind {
    Gradient,
    Pattern,
}

/// An item [`write_pdf_document`] refuses, and the slice that adds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported {
    pub kind: UnsupportedKind,
    /// `"#875"`.
    pub slice: &'static str,
}

impl Unsupported {
    fn of(kind: UnsupportedKind) -> Self {
        let slice = match kind {
            UnsupportedKind::Gradient | UnsupportedKind::Pattern => "#875",
        };
        Unsupported { kind, slice }
    }

    /// The refusal, naming the slice: "gradients and patterns in PDF
    /// arrive with #875".
    pub fn message(&self) -> String {
        let what = match self.kind {
            UnsupportedKind::Gradient | UnsupportedKind::Pattern => {
                "gradients and patterns in PDF arrive"
            }
        };
        format!("{what} with {}", self.slice)
    }
}

/// Why [`write_pdf_document`] wrote nothing.
#[derive(Debug, thiserror::Error)]
pub enum PdfError {
    #[error("{}", .0.message())]
    Unsupported(Unsupported),
    /// A spot ink that cannot be a Separation (#868).
    #[error("{}", .0.message())]
    Spot(SpotRefusal),
    /// A font the PDF cannot embed (#857).
    #[error("{}", .0.message())]
    Font(FontRefusal),
    #[error("a PDF page needs a finite, positive size, not {0:?}")]
    Page([f64; 2]),
    #[error("a PDF needs at least one page")]
    NoPages,
}

/// The first item of `dl`, depth first, that the writer cannot encode yet:
/// a fill, a drawn stroke or text with a gradient or a pattern.
pub fn unsupported(dl: &DisplayList) -> Option<Unsupported> {
    group_unsupported(&dl.root)
}

fn group_unsupported(g: &Group) -> Option<Unsupported> {
    g.items.iter().find_map(|item| match item {
        Item::Group(child) => group_unsupported(child),
        Item::Text(t) => paint_unsupported(&t.paint),
        Item::Image(_) => None,
        Item::Path(p) => (p.fill.iter())
            .chain(drawn(p).map(|s| &s.paint))
            .find_map(paint_unsupported),
    })
}

fn paint_unsupported(paint: &Paint) -> Option<Unsupported> {
    if paint.pattern.is_some() {
        Some(Unsupported::of(UnsupportedKind::Pattern))
    } else if paint.gradient.is_some() {
        Some(Unsupported::of(UnsupportedKind::Gradient))
    } else {
        None
    }
}

/// Whether [`write_pdf_document`] can write `dl`: what [`spot_refusal`]
/// finds, then what [`unsupported`] finds, then the first font its text is
/// set in that cannot be embedded ([`FontRefusal`]). Shapes the text, as
/// writing does; the page size is not checked.
pub fn check(dl: &DisplayList) -> Result<(), PdfError> {
    if let Some(refusal) = spot_refusal(dl) {
        return Err(PdfError::Spot(refusal));
    }
    if let Some(u) = unsupported(dl) {
        return Err(PdfError::Unsupported(u));
    }
    match text::font_refusal(&dl.root) {
        Some(refusal) => Err(PdfError::Font(refusal)),
        None => Ok(()),
    }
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
/// Refuses what [`check`] finds on any page, a page size that is not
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
    if pages.is_empty() {
        return Err(PdfError::NoPages);
    }
    for (dl, page, _) in pages {
        check(dl)?;
        let [w, h] = page.size_pt;
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return Err(PdfError::Page(page.size_pt));
        }
    }
    let count = i32::try_from(pages.len()).map_err(|_| PdfError::NoPages)?;
    let mut writer = Writer {
        pdf: Pdf::new(),
        next: 3 + 2 * count,
        gstates: BTreeMap::new(),
        fonts: text::Fonts::default(),
        compress: opts.compress,
        images: BTreeMap::new(),
        ocgs: Vec::new(),
        wraps: HashMap::new(),
        colors: color::Spaces::new(profiles.clone()),
    };
    let (catalog, tree) = (Ref::new(1), Ref::new(2));
    let page_refs: Vec<(Ref, Ref)> = (0..count)
        .map(|i| (Ref::new(3 + 2 * i), Ref::new(4 + 2 * i)))
        .collect();
    let plan = ocg::Plan::new(pages);
    writer.ocgs = plan.names.iter().map(|_| writer.alloc()).collect();
    {
        let mut c = writer.pdf.catalog(catalog);
        c.pages(tree);
        plan.write_properties(&mut c, &writer.ocgs);
    }
    writer
        .pdf
        .pages(tree)
        .kids(page_refs.iter().map(|(p, _)| *p))
        .count(count);
    plan.write_groups(&mut writer.pdf, &writer.ocgs);

    for (((dl, page, _), (page_ref, contents)), wraps) in
        pages.iter().zip(&page_refs).zip(plan.wraps)
    {
        writer.wraps = wraps;
        writer.write_page(dl, page, tree, *page_ref, *contents);
    }
    writer.write_fonts();

    let info = writer.alloc();
    let mut doc = writer.pdf.document_info(info);
    doc.producer(TextStr("Better Cartography"));
    if let Some(title) = &opts.title {
        doc.title(TextStr(title));
    }
    doc.finish();
    Ok(writer.pdf.finish())
}

impl Writer {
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
        content.transform([1.0, 0.0, 0.0, -1.0, 0.0, hm]);
        let mut res = Res::default();
        // Tagged paint blends in CMYK (#868).
        self.colors.cmyk_groups = has_tagged(&dl.root);
        let cmyk = self.colors.cmyk_groups;
        self.write_group(&dl.root, &mut content, &mut res);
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
            group_space(p.group().transparency().isolated(true).color_space(), cmyk);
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

/// An ExtGState's entries: `/ca`, `/CA` (as `f32` bits), `/BM`, and the
/// fill's and stroke's overprint (`/op`, `/OP`, with `/OPM 1`; #868).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct GsKey {
    fill_alpha: Option<u32>,
    stroke_alpha: Option<u32>,
    blend: Option<u8>,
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
        if !self.color_spaces.is_empty() {
            let mut dict = res.color_spaces();
            for r in &self.color_spaces {
                let name = format!("CS{}", r.get());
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
    }
}

struct Writer {
    pdf: Pdf,
    next: i32,
    /// Every ExtGState written, shared by every stream that uses it.
    gstates: BTreeMap<GsKey, Ref>,
    /// Every font text is set in, in the order met; written last.
    fonts: text::Fonts,
    compress: bool,
    /// Every image XObject written, shared by every item showing it.
    images: BTreeMap<images::ImageKey, Ref>,
    /// The document's optional content groups, in order.
    ocgs: Vec<Ref>,
    /// The current page's groups wrapped in optional content
    /// ([`ocg::Plan::wraps`]).
    wraps: HashMap<*const Group, Vec<usize>>,
    /// CMYK and spot colour spaces (#868).
    colors: color::Spaces,
}

impl Writer {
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
        for item in items {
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
    }

    fn write_group(&mut self, g: &Group, content: &mut Content, res: &mut Res) {
        // Nothing is inside an empty clip; `W n` needs a path.
        if g.clip.as_ref().is_some_and(Path::is_empty) {
            return;
        }
        if !is_form(g) {
            if g.is_transformed() {
                content.save_state();
                content.transform(g.transform);
                self.write_items(&g.items, content, res);
                content.restore_state();
            } else {
                self.write_items(&g.items, content, res);
            }
            return;
        }
        let form = self.alloc();
        let alpha = g.opacity.clamp(0.0, 1.0).to_bits();
        let gs = self.gstate(GsKey {
            fill_alpha: Some(alpha),
            stroke_alpha: Some(alpha),
            blend: Some(blend_index(g.blend)),
            overprint: None,
        });
        let mut inner = Content::new();
        let mut inner_res = Res::default();
        if g.is_transformed() {
            inner.transform(g.transform);
        }
        if let Some(clip) = &g.clip {
            path_ops(&mut inner, clip);
            match clip.fill_rule {
                FillRule::NonZero => inner.clip_nonzero(),
                FillRule::EvenOdd => inner.clip_even_odd(),
            };
            inner.end_path();
        }
        self.write_items(&g.items, &mut inner, &mut inner_res);
        let bytes = self.encode(&inner.finish());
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
        let isolated = !self.colors.cmyk_groups || color::first_blend(g).is_some();
        group_space(
            xobject
                .group()
                .transparency()
                .isolated(isolated)
                .color_space(),
            self.colors.cmyk_groups,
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
        content.save_state();
        if let Some(s) = stroke {
            stroke_state(content, s);
        }
        self.overprint(fill, stroke.map(|s| &s.paint), content, res);
        let translucent = |p: &Paint| p.color.a < 255;
        match (fill, stroke) {
            // `B` composites the fill and stroke as one object, which only
            // looks as Skia's two draws do when both are opaque.
            (Some(f), Some(s)) if !translucent(f) && !translucent(&s.paint) => {
                self.set_color(f, true, content, res);
                self.set_color(&s.paint, false, content, res);
                path_ops(content, &item.path);
                match item.path.fill_rule {
                    FillRule::NonZero => content.fill_nonzero_and_stroke(),
                    FillRule::EvenOdd => content.fill_even_odd_and_stroke(),
                };
            }
            _ => {
                if let Some(f) = fill {
                    self.colour(f, true, content, res);
                    path_ops(content, &item.path);
                    match item.path.fill_rule {
                        FillRule::NonZero => content.fill_nonzero(),
                        FillRule::EvenOdd => content.fill_even_odd(),
                    };
                }
                if let Some(s) = stroke {
                    self.colour(&s.paint, false, content, res);
                    path_ops(content, &item.path);
                    content.stroke();
                }
            }
        }
        content.restore_state();
    }

    /// Set the fill (`fill`) or stroke colour of `p` (in its CMYK or spot
    /// colour space when tagged, #868), its alpha through an ExtGState.
    fn colour(&mut self, p: &Paint, fill: bool, content: &mut Content, res: &mut Res) {
        self.set_color(p, fill, content, res);
        let c = p.color;
        if c.a < 255 {
            let alpha = Some((f32::from(c.a) / 255.0).to_bits());
            let key = if fill {
                GsKey {
                    fill_alpha: alpha,
                    stroke_alpha: None,
                    blend: None,
                    overprint: None,
                }
            } else {
                GsKey {
                    fill_alpha: None,
                    stroke_alpha: alpha,
                    blend: None,
                    overprint: None,
                }
            };
            let gs = self.gstate(key);
            let name = res.gstate(gs);
            content.set_parameters(Name(name.as_bytes()));
        }
    }
}

/// The item's stroke when it draws a line ([`Stroke::is_drawn`]).
fn drawn(item: &PathItem) -> Option<&Stroke> {
    item.stroke.as_ref().filter(|s| s.is_drawn())
}

/// Whether `g` is written as a form XObject (a transparency group): the
/// rule `raster::draw_group_with` draws a layer by.
fn is_form(g: &Group) -> bool {
    g.opacity < 1.0 || g.blend != BlendMode::Normal || g.clip.is_some()
}

/// A transparency group's blending space: DeviceCMYK on a page with tagged
/// paint (#868), DeviceRGB otherwise.
fn group_space(space: pdf_writer::writers::ColorSpace<'_>, cmyk: bool) {
    if cmyk {
        space.device_cmyk();
    } else {
        space.device_rgb();
    }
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
mod tests;
