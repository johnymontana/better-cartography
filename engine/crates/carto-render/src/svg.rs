//! SVG writer: display list → structured SVG.
//!
//! Skia's SVG canvas is not used because its output is flat (ADR 0002). This
//! writer keeps the display list's structure: one `<g>` per group (one per
//! layer) with its id and name, a `data-id` on every feature's path, real
//! `<text>` (or, as an option, its glyphs as outlines), and images embedded
//! as PNG or linked. The output is
//! deterministic: the same display list and options give the same bytes.
//!
//! Coordinates are scene units (points, y down) and are written as they are;
//! the `viewBox` spans the page and the unit option only changes the page size
//! the `width` and `height` attributes report.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use base64::Engine as _;
use carto_core::display_list::{
    BlendMode, DisplayList, Effect, FillRule, Gradient, GradientKind, GradientUnits, Group,
    ImageItem, Item, LineCap, LineJoin, Mask, MaskKind, Paint, Path, PathCmd, PathItem, Stroke,
    TextAlign, TextItem,
};
use carto_core::style::Color;
use skia_safe::{EncodedImageFormat, Path as SkPath, PathVerb, Point};

use crate::RenderError;

mod plates;
pub use plates::{SvgPlateSource, write_svg_plates};

/// The text sample sheet, for the renderer comparison in the tests.
#[cfg(test)]
#[path = "../examples/text_sample/sheet.rs"]
mod sheet;
use crate::raster::sk_image;
use crate::text;

/// The unit of the `width` and `height` attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SvgUnit {
    /// One scene unit per CSS pixel: a browser shows the SVG at the size of
    /// the PNG export.
    #[default]
    Px,
    /// One scene unit per point (1/72 inch), the print size.
    Pt,
    /// The point size in millimetres.
    Mm,
}

/// What happens to the display list's images.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SvgImages {
    /// Inline as `data:image/png;base64,…` URIs: one self-contained file.
    #[default]
    Embed,
    /// Reference PNG files `{prefix}{n}.png` (n from 1, in drawing order)
    /// relative to the SVG; the caller writes
    /// [`SvgDocument::linked_images`] next to it (`Session::export_svg` in
    /// carto-session does, naming them after the SVG file).
    Link { prefix: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgOptions {
    /// Decimal places of coordinates, trailing zeros dropped, from 0 to
    /// [`SvgOptions::MAX_PRECISION`]; [`write_svg`] refuses more. Stroke
    /// widths, dashes and font sizes keep at least three.
    pub precision: usize,
    pub unit: SvgUnit,
    /// The Illustrator profile: group ids made from layer names, and an `id`
    /// on every feature path, `<layer id>.<feature id>`, so features keep
    /// their ids in the Layers panel.
    ///
    /// Illustrator names layers and groups after the `id`, so a name is
    /// encoded as Illustrator's own SVG export writes it: a space is `_`,
    /// and every other character but an ASCII letter, digit or `-` (and a
    /// digit or `-` at the start) is `_xHH_`, its UTF-16 code in hex.
    /// `Layer 1` is `Layer_1`, `my_layer` `my_x5F_layer`, `Flüsse`
    /// `Fl_xFC_sse` and `1 Roads` `_x31__Roads`. The name as written is in
    /// `data-name` wherever the id differs from it.
    ///
    /// A layer is a group with a [`Group::id`]. A named group without one
    /// inside a layer, such as a symbol level, takes the id of the group it
    /// is in plus its name (`streets-symbol_level_1`) and writes its name as
    /// `data-name` only; its features are still named after the layer.
    ///
    /// Ids are stable: a layer's id depends only on the layers before it
    /// (two layers named "Roads" are `Roads` and `Roads-2`), never on how
    /// many symbol levels, features, clips or text paths come earlier, and a
    /// feature's id only on its layer, its feature id and how often that
    /// feature came earlier in the layer (a casing `streets.7`, then the
    /// fill above it `streets.7-2`).
    ///
    /// Both profiles already avoid what Illustrator does not read: no
    /// stylesheet or classes, `#rrggbb` plus `*-opacity` instead of 8-digit
    /// hex, and no `paint-order`. Both write a blend mode as
    /// `style="mix-blend-mode:…"`, the one property without a presentation
    /// attribute; whether Illustrator honours it is checked by hand in #28.
    pub illustrator: bool,
    pub images: SvgImages,
    /// Write text as its glyphs' outlines instead of `<text>`: the file then
    /// looks the same where the fonts are not installed (a print shop, a
    /// browser on another system), at the cost of text that can no longer be
    /// edited as text. Each label is a `<g data-text="…">` carrying its
    /// string, so the text stays searchable in the file; see `Writer::text`.
    pub outline_text: bool,
}

impl SvgOptions {
    /// The most decimal places [`write_svg`] writes: a millionth of a point
    /// is far below what any output device resolves, and every decimal more
    /// only makes the file bigger.
    pub const MAX_PRECISION: usize = 6;
}

impl Default for SvgOptions {
    fn default() -> Self {
        SvgOptions {
            precision: 2,
            unit: SvgUnit::default(),
            illustrator: false,
            images: SvgImages::default(),
            outline_text: false,
        }
    }
}

/// A written SVG and the image files it links to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SvgDocument {
    pub svg: String,
    /// The PNGs an [`SvgImages::Link`] export references; empty when images
    /// are embedded.
    pub linked_images: Vec<LinkedImage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedImage {
    /// File name relative to the SVG, as given by the link prefix (the
    /// `xlink:href` is its percent-encoded form).
    pub path: String,
    pub png: Vec<u8>,
}

/// Write `dl` as an SVG page of `width`×`height` scene units, over
/// `background` when given.
///
/// Groups become `<g>` elements. A group with an id, a layer, has it written
/// as `id="layer-<id>"` and its name as `data-layer` (in the Illustrator
/// profile the id comes from the name); a group without one, such as a
/// symbol level or the labels, writes its name as `data-name`. A root group
/// that only contains the others is left out, so each layer is a top-level
/// `<g>`. Paths carry the feature id as `data-id`.
///
/// A page without area is refused with [`RenderError::Surface`], as the
/// raster backend refuses it, and a precision above
/// [`SvgOptions::MAX_PRECISION`] with [`RenderError::SvgPrecision`]. These
/// checks are here so that every caller (the session, the app through it,
/// the CLI) applies the same rule.
pub fn write_svg(
    dl: &DisplayList,
    width: u32,
    height: u32,
    background: Option<Color>,
    opts: &SvgOptions,
) -> Result<SvgDocument, RenderError> {
    if width == 0 || height == 0 {
        return Err(RenderError::Surface(width, height));
    }
    write_svg_inner(
        dl,
        [f64::from(width), f64::from(height)],
        background,
        opts,
        None,
        None,
    )
}

/// [`write_svg`] for a page whose size in points need not be whole, such as
/// a layout page (`crate::page`, #840): an A4 sheet is 595.2756 ×
/// 841.8898 pt. The `viewBox` spans `page` in points and the `width` and
/// `height` attributes give the same size in [`SvgOptions::unit`], so the
/// file has the page's physical size. A page side that is not finite and
/// positive is refused with [`RenderError::Build`].
pub fn write_svg_page(
    dl: &DisplayList,
    page: [f64; 2],
    background: Option<Color>,
    opts: &SvgOptions,
) -> Result<SvgDocument, RenderError> {
    write_svg_inner(dl, page, background, opts, None, None)
}

/// The same in-memory native writer with explicit XML, glyph and image
/// admission. The caller retains its matching XML grant through publication.
pub fn write_svg_admitted(
    dl: &DisplayList,
    width: u32,
    height: u32,
    background: Option<Color>,
    opts: &SvgOptions,
    admission: std::sync::Arc<crate::export_admission::ExportSceneAdmission>,
    control: carto_terrain::TerrainReadControl,
) -> Result<SvgDocument, RenderError> {
    if width == 0 || height == 0 {
        return Err(RenderError::Surface(width, height));
    }
    write_svg_inner(
        dl,
        [f64::from(width), f64::from(height)],
        background,
        opts,
        None,
        Some((admission, control)),
    )
}

/// Stream the body through an on-disk spool; only bounded image fragments and
/// vector definitions are retained. All ordinary vector/group writing uses the
/// same Writer as write_svg. The callback yields IR, never source geometry.
pub struct SvgStream<'a> {
    pub body: &'a mut dyn std::io::Write,
    pub image: &'a mut dyn FnMut(LinkedImage) -> Result<(), RenderError>,
    pub terrain: &'a mut TerrainFragments<'a>,
    pub check: &'a mut dyn FnMut() -> Result<(), RenderError>,
    /// Retained XML/ID allowance, backed by a lease held by the caller.
    pub admission: std::sync::Arc<crate::export_admission::ExportSceneAdmission>,
    /// Per-image encoding workspace uses the same aggregate job ledger.
    pub control: carto_terrain::TerrainReadControl,
}
pub type TerrainFragments<'a> = dyn FnMut(&Group, &mut dyn FnMut(&Item) -> Result<(), RenderError>) -> Result<(), RenderError>
    + 'a;

/// Returns only the XML header/defs. The caller appends the spooled body and
/// closing tag, using bounded copies and its cancellation token.
pub fn write_svg_stream_header<'a>(
    dl: &DisplayList,
    page: [f64; 2],
    background: Option<Color>,
    opts: &'a SvgOptions,
    stream: SvgStream<'a>,
) -> Result<String, RenderError> {
    Ok(write_svg_inner(dl, page, background, opts, Some(stream), None)?.svg)
}

fn write_svg_inner<'a>(
    dl: &DisplayList,
    page: [f64; 2],
    background: Option<Color>,
    opts: &'a SvgOptions,
    stream: Option<SvgStream<'a>>,
    admitted: Option<(
        std::sync::Arc<crate::export_admission::ExportSceneAdmission>,
        carto_terrain::TerrainReadControl,
    )>,
) -> Result<SvgDocument, RenderError> {
    if page.iter().any(|v| !v.is_finite() || *v <= 0.) {
        return Err(RenderError::Build("invalid SVG physical page".into()));
    }
    if opts.precision > SvgOptions::MAX_PRECISION {
        return Err(RenderError::SvgPrecision(opts.precision));
    }
    let admission = stream
        .as_ref()
        .map(|s| s.admission.clone())
        .or_else(|| admitted.as_ref().map(|(a, _)| a.clone()));
    let control = stream
        .as_ref()
        .map(|s| s.control.clone())
        .or_else(|| admitted.as_ref().map(|(_, c)| c.clone()));
    if let Some(a) = &admission {
        admit_id_tree(&dl.root, a)?;
    }
    let mut w = Writer {
        opts,
        admission,
        control,
        prepared_outlines: None,
        image_scratch: Vec::new(),
        body: String::new(),
        defs: String::new(),
        ids: HashSet::new(),
        group_ids: HashMap::new(),
        label_ids: HashMap::new(),
        clips: 0,
        masks: 0,
        mask_filters: HashMap::new(),
        in_mask: 0,
        has_knockouts: dl.root.contains_knockout(),
        open_knockout_masks: 0,
        text_paths: 0,
        gradients: HashMap::new(),
        patterns: Vec::new(),
        linked_images: Vec::new(),
        image_count: 0,
        stream,
    };
    let [page_w, page_h] = page;
    if let Some(bg) = background.filter(|c| c.a > 0) {
        let id = w.unique_id("background");
        w.body.push_str("<rect");
        attr(&mut w.body, "id", &id);
        let (bg_w, bg_h) = (w.num(page_w), w.num(page_h));
        attr(&mut w.body, "width", &bg_w);
        attr(&mut w.body, "height", &bg_h);
        paint_attrs(&mut w.body, "fill", bg);
        w.body.push_str("/>\n");
    }
    let root = &dl.root;
    let plain = root.id.is_none() && !root.isolates() && !root.is_transformed();
    // Every group's id is settled before any feature, clip or text path
    // takes one, so it does not depend on how many of those come first; and
    // every layer's before the groups inside layers take theirs.
    let groups: Vec<&Group> = if plain {
        (root.items.iter())
            .filter_map(|item| match item {
                Item::Group(g) => Some(g),
                _ => None,
            })
            .collect()
    } else {
        vec![root]
    };
    for g in &groups {
        w.reserve_layer_ids(g);
    }
    if opts.illustrator {
        for g in &groups {
            w.reserve_inner_group_ids(g, None);
        }
    }
    // Labels before the features and leader lines that share their names.
    if !opts.outline_text {
        for g in &groups {
            w.reserve_label_ids(g, None);
        }
    }
    // With a knockout the CPU composites all map paint on a transparent
    // layer before laying it over the matte. Later blend groups must also
    // see that transparent backdrop inside an erased area.
    let isolate_matte = background.is_some_and(|bg| bg.a > 0) && root.erases_backdrop();
    if isolate_matte {
        w.body.push_str("<g style=\"isolation:isolate\">\n");
    }
    if !root.knockout {
        if plain {
            w.contents(&root.items, None, None)?;
        } else {
            w.group(root, None)?;
        }
    }

    if isolate_matte {
        w.body.push_str("</g>\n");
        w.flush_body()?;
    }

    let (size_w, size_h, unit) = match opts.unit {
        SvgUnit::Px if w.stream.is_some() => (page_w * 96. / 72., page_h * 96. / 72., "px"),
        SvgUnit::Px => (page_w, page_h, "px"),
        SvgUnit::Pt => (page_w, page_h, "pt"),
        SvgUnit::Mm => (page_w * 25.4 / 72.0, page_h * 25.4 / 72.0, "mm"),
    };
    // The page size keeps three decimals even at a coarse precision so that
    // its aspect matches the viewBox.
    let size_precision = opts.precision.max(3);
    // Streaming exports retain exact physical page/viewBox values independently
    // of the user's path-coordinate precision. CSS px are 1/96 inch, while IR
    // scene coordinates and pt are 1/72 inch.
    let page_num = |value: f64| {
        if w.stream.is_some() {
            value.to_string()
        } else {
            fmt_num(value, size_precision)
        }
    };
    let view_num = |value: f64| {
        if w.stream.is_some() {
            value.to_string()
        } else {
            w.num(value)
        }
    };
    let mut svg = String::with_capacity(w.body.len() + w.defs.len() + 512);
    svg.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" \
         xmlns:xlink=\"http://www.w3.org/1999/xlink\" version=\"1.1\" \
         width=\"{}{unit}\" height=\"{}{unit}\" viewBox=\"0 0 {} {}\">",
        page_num(size_w),
        page_num(size_h),
        view_num(page_w),
        view_num(page_h),
    );
    if !w.defs.is_empty() {
        svg.push_str("<defs>\n");
        svg.push_str(&w.defs);
        svg.push_str("</defs>\n");
    }
    if w.stream.is_some() {
        w.flush_body()?;
    } else {
        svg.push_str(&w.body);
        svg.push_str("</svg>\n");
    }
    Ok(SvgDocument {
        svg,
        linked_images: w.linked_images,
    })
}

fn admit_id_tree(
    g: &Group,
    a: &crate::export_admission::ExportSceneAdmission,
) -> Result<(), RenderError> {
    a.charge(
        4096 + (g.id.as_ref().map_or(0, |s| s.len()) + g.name.as_ref().map_or(0, |s| s.len()))
            as u64
            * 32,
        "SVG group IDs",
    )?;
    for item in &g.items {
        match item {
            Item::Group(g) => admit_id_tree(g, a)?,
            Item::Text(t) => a.charge(t.text.len() as u64 * 32 + 4096, "SVG label IDs")?,
            _ => {}
        }
    }
    Ok(())
}

// usvg stops at depth 1024. Allow room for ordinary artwork (up to 64
// nested groups), frame/layer/symbol wrappers and filter/clip content.
const MAX_KNOCKOUT_MASK_DEPTH: usize = 768;

enum KnockoutStep<'g> {
    Enter(&'g Group),
    Paint(&'g Item),
    Erase(&'g Item),
    Leave,
}

struct Writer<'a> {
    opts: &'a SvgOptions,
    body: String,
    /// `<defs>` content (clip paths, text paths, gradients), written before
    /// the body.
    defs: String,
    /// Every `id` taken so far; they must be unique in the document.
    ids: HashSet<String>,
    /// The id of each group that has one, by address, from
    /// [`Writer::reserve_group_ids`].
    group_ids: HashMap<*const Group, String>,
    /// The id of each label (text naming its feature), by address, from
    /// [`Writer::reserve_label_ids`].
    label_ids: HashMap<*const TextItem, String>,
    clips: usize,
    /// `<mask>`s written so far (#882), for their ids.
    masks: usize,
    /// The id of each mask filter in the defs, by what it does.
    mask_filters: HashMap<&'static str, String>,
    /// How many masks are being written: their items go to the defs, so the
    /// body is not flushed to the stream meanwhile.
    in_mask: usize,
    has_knockouts: bool,
    open_knockout_masks: usize,
    text_paths: usize,
    /// The id of each gradient in the defs, by its definition without the
    /// id: one `<linearGradient>` serves every path painted alike.
    gradients: HashMap<String, String>,
    patterns: Vec<(carto_core::display_list::Pattern, String)>,
    linked_images: Vec<LinkedImage>,
    image_count: usize,
    stream: Option<SvgStream<'a>>,
    admission: Option<std::sync::Arc<crate::export_admission::ExportSceneAdmission>>,
    control: Option<carto_terrain::TerrainReadControl>,
    prepared_outlines: Option<Vec<SkPath>>,
    image_scratch: Vec<carto_terrain::TerrainMemoryReservation>,
}

impl Writer<'_> {
    fn admit_item(
        &mut self,
        item: &Item,
    ) -> Result<Option<carto_terrain::TerrainMemoryReservation>, RenderError> {
        let Some(a) = &self.admission else {
            return Ok(None);
        };
        a.check()?;
        let path_bytes = |p: &Path| p.commands.len() as u64 * 512 + 4096;
        let paint_bytes = |p: &Paint| {
            p.gradient
                .as_ref()
                .map_or(0, |g| g.stops.len() as u64 * 2048)
        };
        let bytes = match item {
            // A mask's `<mask>` and filter; its items are charged as written.
            Item::Group(g) => {
                g.clip.as_ref().map_or(4096, path_bytes) + g.mask.as_ref().map_or(0, |_| 4096)
            }
            Item::Path(p) => {
                path_bytes(&p.path)
                    + p.fill.as_ref().map_or(0, paint_bytes)
                    + p.stroke.as_ref().map_or(0, |s| {
                        s.dash.as_ref().map_or(0, |d| d.len() as u64 * 128) + paint_bytes(&s.paint)
                    })
            }
            Item::Text(t) => {
                let base = t.text.len() as u64 * 512 + t.path.as_ref().map_or(0, path_bytes) + 8192;
                a.charge(base, "SVG text and ID serialization")?;
                if self.opts.outline_text {
                    self.prepared_outlines = Some(text::glyph_paths_admitted(t, &mut |bytes| {
                        a.charge(bytes, "SVG glyph outline serialization")
                    })?);
                }
                0
            }
            Item::Image(i) => {
                a.charge(2048, "SVG image/ID metadata")?;
                let bytes = u64::from(i.width)
                    .checked_mul(u64::from(i.height))
                    .and_then(|n| n.checked_mul(32))
                    .and_then(|n| n.checked_add(65536))
                    .ok_or_else(|| RenderError::Build("SVG image workspace overflow".into()))?;
                return self
                    .control
                    .as_ref()
                    .map(|c| {
                        c.reserve_bytes(bytes)
                            .map_err(|e| RenderError::Build(e.to_string()))
                    })
                    .transpose();
            }
        };
        a.charge(bytes, "SVG item/definition serialization")?;
        // Pattern PNGs are serialized into retained defs. Repeated patterns
        // may over-admit; admission must precede their first native encode.
        if let Item::Path(p) = item {
            for paint in p.fill.iter().chain(p.stroke.iter().map(|s| &s.paint)) {
                if let Some(pattern) = &paint.pattern {
                    a.charge(
                        u64::from(pattern.image.width) * u64::from(pattern.image.height) * 32
                            + 65536,
                        "SVG pattern encoding/definition",
                    )?;
                }
            }
        }
        Ok(None)
    }

    fn flush_body(&mut self) -> Result<(), RenderError> {
        // A mask's items are bound for the defs (#882).
        if self.in_mask > 0 {
            return Ok(());
        }
        if let Some(stream) = &mut self.stream {
            (stream.check)()?;
            // Admission precedes generation. This is a second invariant guard
            // on the writer, not the allocation limit itself.
            if self.body.len() > 64 << 20 || self.defs.len() > 64 << 20 {
                return Err(RenderError::Build(
                    "SVG item/definitions exceed64 MiB".into(),
                ));
            }
            stream
                .body
                .write_all(self.body.as_bytes())
                .map_err(|e| RenderError::Build(e.to_string()))?;
            self.body = String::new();
            self.image_scratch.clear();
        }
        Ok(())
    }

    fn num(&self, v: f64) -> String {
        fmt_num(v, self.opts.precision)
    }

    /// `matrix(a b c d e f)`: the linear part to six decimals whatever the
    /// precision (a rotation's cosines rounded to two would move a point
    /// 1000 pt away by several points), the translation as a coordinate.
    fn matrix(&self, t: &[f32; 6]) -> String {
        let linear = |v: f32| fmt_num(f64::from(v), SvgOptions::MAX_PRECISION);
        format!(
            "matrix({} {} {} {} {} {})",
            linear(t[0]),
            linear(t[1]),
            linear(t[2]),
            linear(t[3]),
            self.num(f64::from(t[4])),
            self.num(f64::from(t[5]))
        )
    }

    /// Stroke widths, dashes and font sizes keep three decimals even at a
    /// coarse precision: rounding them changes the drawing (a 0.25 pt
    /// hairline would vanish), while they add next to nothing to the size.
    fn style_precision(&self) -> usize {
        self.opts.precision.max(3)
    }

    /// `base`, or `base-2`, `base-3`… if it is taken.
    fn unique_id(&mut self, base: &str) -> String {
        let mut id = base.to_string();
        let mut n = 1;
        while self.ids.contains(&id) {
            n += 1;
            id = format!("{base}-{n}");
        }
        self.ids.insert(id.clone());
        id
    }

    /// `scope` is the id of the innermost enclosing layer, a group with a
    /// [`Group::id`]; the Illustrator profile derives feature ids from it.
    fn item(&mut self, item: &Item, scope: Option<&str>) -> Result<(), RenderError> {
        if let Some(encoding) = self.admit_item(item)? {
            self.image_scratch.push(encoding);
        }
        match item {
            Item::Group(g) => self.group(g, scope)?,
            Item::Path(p) => self.path(p, scope)?,
            Item::Text(t) => self.text(t, scope),
            Item::Image(i) => self.image(i)?,
        }
        self.flush_body()
    }

    /// An XML id from a name, in the profile's encoding.
    fn id_from(&self, name: &str) -> String {
        if self.opts.illustrator {
            illustrator_id(name)
        } else {
            sanitize_id(name)
        }
    }

    /// Take the ids of the layers among `g` and the groups inside it, the
    /// groups with a [`Group::id`], in the order they are written:
    /// `layer-<id>`, or in the Illustrator profile the name.
    fn reserve_layer_ids(&mut self, g: &Group) {
        if let Some(layer) = &g.id {
            let base = match g.name.as_deref().filter(|_| self.opts.illustrator) {
                Some(name) => self.id_from(name),
                None => self.id_from(&format!("layer-{layer}")),
            };
            let id = self.unique_id(&base);
            self.group_ids.insert(std::ptr::from_ref(g), id);
        }
        for item in mask_then_items(g) {
            if let Item::Group(child) = item {
                self.reserve_layer_ids(child);
            }
        }
    }

    /// Illustrator profile: take an id for each named group without a
    /// [`Group::id`] among `g` and the groups inside it, in the order they
    /// are written, once every layer has its id. It is the id of the group
    /// it is in, `enclosing`, and its name (`streets-symbol_level_1` for a
    /// symbol level of `streets`), or the name alone at the top (`labels`).
    fn reserve_inner_group_ids(&mut self, g: &Group, enclosing: Option<&str>) {
        let key = std::ptr::from_ref(g);
        if g.id.is_none()
            && let Some(name) = &g.name
        {
            let name = self.id_from(name);
            let base = match enclosing {
                Some(enclosing) => format!("{enclosing}-{name}"),
                None => name,
            };
            let id = self.unique_id(&base);
            self.group_ids.insert(key, id);
        }
        let own = self.group_ids.get(&key).cloned();
        let enclosing = own.as_deref().or(enclosing);
        for item in mask_then_items(g) {
            if let Item::Group(child) = item {
                self.reserve_inner_group_ids(child, enclosing);
            }
        }
    }

    /// Take an id for each label among `g` and the groups inside it, once
    /// every group has its id: `<layer>.<fid>`, the layer being the
    /// innermost enclosing group with a [`Group::id`] (`scope`), as for a
    /// feature's path. Labels take theirs before the leader lines beside
    /// them, which name the same feature.
    fn reserve_label_ids(&mut self, g: &Group, scope: Option<&str>) {
        let own =
            g.id.as_ref()
                .and(self.group_ids.get(&std::ptr::from_ref(g)).cloned());
        let scope = own.as_deref().or(scope);
        for item in mask_then_items(g) {
            match item {
                Item::Group(child) => self.reserve_label_ids(child, scope),
                Item::Text(t) => {
                    if let Some(f) = t.feature {
                        let base = format!("{}.{}", scope.unwrap_or("feature"), f.feature_id);
                        let id = self.unique_id(&base);
                        self.label_ids.insert(std::ptr::from_ref(t), id);
                    }
                }
                _ => {}
            }
        }
    }

    fn group(&mut self, g: &Group, scope: Option<&str>) -> Result<(), RenderError> {
        let id = self.open_group(g, scope, true)?;
        let scope = g.id.as_ref().and(id.as_deref()).or(scope);
        self.contents(&g.items, Some(g), scope)?;
        self.body.push_str("</g>\n");
        Ok(())
    }

    fn open_group(
        &mut self,
        g: &Group,
        scope: Option<&str>,
        write_id: bool,
    ) -> Result<Option<String>, RenderError> {
        let id = self.group_ids.get(&std::ptr::from_ref(g)).cloned();
        let clip = g.clip.as_ref().map(|clip| self.clip_path(clip));
        // The mask's items are named as the group's own are (below).
        let mask = match &g.mask {
            Some(mask) => Some(self.mask(mask, g.id.as_ref().and(id.as_deref()).or(scope))?),
            None => None,
        };

        self.body.push_str("<g");
        if write_id && let Some(id) = &id {
            attr(&mut self.body, "id", id);
        }
        if let Some(name) = &g.name {
            // Only layers are `data-layer`. Any other name is `data-name`,
            // as is a layer's name in the Illustrator profile where its id
            // is not the name as written, as Illustrator's export does.
            let layer = g.id.is_some();
            if id.as_deref() != Some(name.as_str()) && (!layer || self.opts.illustrator) {
                attr(&mut self.body, "data-name", name);
            }
            if layer {
                attr(&mut self.body, "data-layer", name);
            }
        }
        if g.opacity < 1.0 {
            attr(
                &mut self.body,
                "opacity",
                &fmt_num(f64::from(g.opacity.max(0.0)), 3),
            );
        }
        // `Group::transform` applies to the group's clip too, as SVG applies
        // a `<g>`'s `transform` to its `clip-path` in user space.
        if g.is_transformed() {
            let matrix = self.matrix(&g.transform);
            attr(&mut self.body, "transform", &matrix);
        }
        if let Some(clip) = clip {
            attr(&mut self.body, "clip-path", &format!("url(#{clip})"));
        }
        // Drop shadows and blurs (#885, `crate::effects`), applied before
        // the clip, the mask and the opacity, as Skia applies them.
        if let Some(filter) = self.effect_filter(g) {
            attr(&mut self.body, "filter", &format!("url(#{filter})"));
        }
        if let Some(mask) = mask {
            attr(&mut self.body, "mask", &format!("url(#{mask})"));
        }
        // Kept in the Illustrator profile too: if Illustrator ignores it the
        // attribute costs nothing, and dropping it would turn a multiply
        // hillshade into a normal one wherever Illustrator does read it.
        if let Some(mode) = css_blend(g.blend) {
            attr(&mut self.body, "style", &format!("mix-blend-mode:{mode}"));
        }
        self.body.push_str(">\n");
        self.flush_body()?;
        Ok(id)
    }

    fn terrain_fragments(&mut self, g: &Group, scope: Option<&str>) -> Result<(), RenderError> {
        // Temporarily detach callback ownership while it emits into this
        // writer. The stream itself remains installed for image/body flushing.
        // A mask's items hold no terrain (a map frame cannot mask, #882).
        if self.in_mask == 0
            && let Some(stream) = self.stream.take()
        {
            let mut fragment_body = String::new();
            (stream.terrain)(g, &mut |fragment| {
                (stream.check)()?;
                self.item(fragment, scope)?;
                // Linked output is handed off immediately rather than retained.
                for linked in self.linked_images.drain(..) {
                    (stream.image)(linked)?;
                }
                std::mem::swap(&mut fragment_body, &mut self.body);
                stream
                    .body
                    .write_all(fragment_body.as_bytes())
                    .map_err(|e| RenderError::Build(e.to_string()))?;
                fragment_body = String::new();
                self.image_scratch.clear();
                Ok(())
            })?;
            self.stream = Some(stream);
        }
        Ok(())
    }

    /// Each mask encloses the complete preceding composite within this boundary.
    /// A transform-only layer passes the knockout through. Its group tags are
    /// split at the marker, preserving feature scope and emitting its ID once.
    fn contents(
        &mut self,
        items: &[Item],
        terrain: Option<&Group>,
        outer: Option<&str>,
    ) -> Result<(), RenderError> {
        if !self.has_knockouts
            || !items
                .iter()
                .any(|item| matches!(item, Item::Group(g) if g.erases_backdrop()))
        {
            if let Some(g) = terrain {
                self.terrain_fragments(g, outer)?;
            }
            return items.iter().try_for_each(|item| self.item(item, outer));
        }
        let mut steps = Vec::new();
        self.knockout_steps(items, &mut steps)?;
        let mut masks = Vec::new();
        for (index, step) in steps.iter().enumerate() {
            if matches!(step, KnockoutStep::Erase(_))
                && (index == 0 || !matches!(steps[index - 1], KnockoutStep::Erase(_)))
            {
                if self.open_knockout_masks + masks.len() >= MAX_KNOCKOUT_MASK_DEPTH {
                    return Err(RenderError::Build(format!(
                        "SVG has more than {MAX_KNOCKOUT_MASK_DEPTH} nested knockout masks. Enable Symbol Levels for the affected layer to group its knockout passes, or export a raster image to retain the present draw order."
                    )));
                }
                masks.push(self.next_mask_id());
            }
        }
        // Open from last to first. Streaming can now emit the earlier artwork
        // directly to its spool before a single knockout definition is written.
        self.open_knockout_masks += masks.len();
        for id in masks.iter().rev() {
            self.body.push_str("<g");
            attr(&mut self.body, "mask", &format!("url(#{id})"));
            self.body.push_str(">\n");
        }
        self.flush_body()?;
        if let Some(g) = terrain {
            self.terrain_fragments(g, outer)?;
        }
        let mut open: Vec<(&Group, Option<String>)> = Vec::new();
        let mut masks = masks.iter();
        let mut steps = steps.iter().peekable();
        while let Some(step) = steps.next() {
            let scope = open.last().and_then(|(_, id)| id.as_deref()).or(outer);
            match step {
                KnockoutStep::Paint(item) => self.item(item, scope)?,
                KnockoutStep::Enter(group) => {
                    let id = self.open_group(group, scope, true)?;
                    let inner = group.id.as_ref().and(id.as_deref()).or(scope);
                    self.terrain_fragments(group, inner)?;
                    open.push((group, inner.map(str::to_owned)));
                }
                KnockoutStep::Leave => {
                    self.body.push_str("</g>\n");
                    open.pop();
                }
                KnockoutStep::Erase(first) => {
                    let id = masks.next().expect("one mask per consecutive eraser run");
                    self.mask_contents(id, MaskKind::Alpha, true, true, |w| {
                        // The mask uses boundary coordinates. Reapply only the
                        // transforms skipped while crossing pass-through groups.
                        for (g, _) in &open {
                            if g.is_transformed() {
                                let matrix = w.matrix(&g.transform);
                                w.body.push_str("<g");
                                attr(&mut w.body, "transform", &matrix);
                                w.body.push('>');
                            }
                        }
                        w.item(first, scope)?;
                        while let Some(KnockoutStep::Erase(item)) = steps.peek() {
                            w.item(item, scope)?;
                            steps.next();
                        }
                        for (g, _) in open.iter().rev() {
                            if g.is_transformed() {
                                w.body.push_str("</g>");
                            }
                        }
                        Ok(())
                    })?;
                    for _ in &open {
                        self.body.push_str("</g>\n");
                    }
                    self.body.push_str("</g>\n");
                    self.open_knockout_masks -= 1;
                    for (group, inner) in &open {
                        if let Some(a) = &self.admission {
                            a.charge(
                                4096 + group.name.as_ref().map_or(0, |s| s.len() as u64 * 8),
                                "SVG split knockout group",
                            )?;
                        }
                        self.open_group(group, inner.as_deref().or(outer), false)?;
                    }
                    self.flush_body()?;
                }
            }
        }
        Ok(())
    }

    fn knockout_steps<'g>(
        &self,
        items: &'g [Item],
        steps: &mut Vec<KnockoutStep<'g>>,
    ) -> Result<(), RenderError> {
        for item in items {
            if let Some(a) = &self.admission {
                a.charge(128, "SVG knockout traversal")?;
            }
            match item {
                Item::Group(g) if g.knockout => steps.push(KnockoutStep::Erase(item)),
                Item::Group(g) if g.erases_backdrop() => {
                    steps.push(KnockoutStep::Enter(g));
                    self.knockout_steps(&g.items, steps)?;
                    steps.push(KnockoutStep::Leave);
                }
                _ => steps.push(KnockoutStep::Paint(item)),
            }
        }
        Ok(())
    }

    /// Add the `<filter>` of `g`'s effects (#885) to the defs and return
    /// its id; `None` for a group without effects or without anything to
    /// filter. Its region is in the group's user space, the items' bounds
    /// grown by the effects' reach (`crate::effects::svg_filter_region`);
    /// each effect filters the one before, starting from `SourceGraphic`.
    fn effect_filter(&mut self, g: &Group) -> Option<String> {
        if g.effects.is_empty() {
            return None;
        }
        let [x0, y0, x1, y1] = crate::effects::svg_filter_region(g)?;
        let id = self.unique_id("effect");
        let precision = self.style_precision();
        let n = |v: f32| fmt_num(f64::from(v), precision);
        let mut f = String::from("<filter");
        attr(&mut f, "id", &id);
        attr(&mut f, "filterUnits", "userSpaceOnUse");
        attr(&mut f, "x", &n(x0.floor()));
        attr(&mut f, "y", &n(y0.floor()));
        attr(&mut f, "width", &n((x1 - x0.floor()).ceil()));
        attr(&mut f, "height", &n((y1 - y0.floor()).ceil()));
        attr(&mut f, "color-interpolation-filters", "sRGB");
        f.push_str(">\n");
        let mut input = "SourceGraphic".to_string();
        for (i, effect) in g.effects.iter().enumerate() {
            let result = format!("effect-{}", i + 1);
            let step = |name: &str| format!("{result}-{name}");
            match *effect {
                Effect::EdgeLight {
                    inner,
                    offset,
                    spread,
                    sigma,
                    color,
                    blend,
                } => {
                    let mut edge = input.clone();
                    if spread > 0.0 {
                        f.push_str("<feMorphology");
                        attr(&mut f, "in", &edge);
                        attr(&mut f, "operator", if inner { "erode" } else { "dilate" });
                        attr(&mut f, "radius", &n(spread));
                        edge = step("spread");
                        attr(&mut f, "result", &edge);
                        f.push_str("/>\n");
                    }
                    if sigma > 0.0 {
                        f.push_str("<feGaussianBlur");
                        attr(&mut f, "in", &edge);
                        attr(&mut f, "stdDeviation", &n(sigma));
                        edge = step("soft");
                        attr(&mut f, "result", &edge);
                        f.push_str("/>\n");
                    }
                    if offset != [0.0; 2] {
                        f.push_str("<feOffset");
                        attr(&mut f, "in", &edge);
                        attr(&mut f, "dx", &n(offset[0]));
                        attr(&mut f, "dy", &n(offset[1]));
                        edge = step("shift");
                        attr(&mut f, "result", &edge);
                        f.push_str("/>\n");
                    }
                    f.push_str("<feComposite");
                    attr(&mut f, "in", if inner { &input } else { &edge });
                    attr(&mut f, "in2", if inner { &edge } else { &input });
                    attr(&mut f, "operator", "arithmetic");
                    attr(&mut f, "k2", "1");
                    attr(&mut f, "k3", "-1");
                    edge = step("edge");
                    attr(&mut f, "result", &edge);
                    f.push_str("/>\n");
                    f.push_str("<feFlood");
                    paint_attrs(&mut f, "flood-color", Color { a: 255, ..color });
                    attr(
                        &mut f,
                        "flood-opacity",
                        &fmt_num(f64::from(color.a) / 255.0, 3),
                    );
                    attr(&mut f, "result", &step("color"));
                    f.push_str("/>\n<feComposite");
                    attr(&mut f, "in", &step("color"));
                    attr(&mut f, "in2", &edge);
                    attr(&mut f, "operator", "in");
                    let tint = step("tint");
                    attr(&mut f, "result", &tint);
                    f.push_str("/>\n<feBlend");
                    attr(&mut f, "mode", css_blend(blend).unwrap_or("normal"));
                    attr(&mut f, "in", if inner { &tint } else { &input });
                    attr(&mut f, "in2", if inner { &input } else { &tint });
                    let painted = step("painted");
                    attr(&mut f, "result", if inner { &painted } else { &result });
                    f.push_str("/>\n");
                    if inner {
                        f.push_str("<feComposite");
                        attr(&mut f, "in", &painted);
                        attr(&mut f, "in2", &input);
                        attr(&mut f, "operator", "atop");
                        attr(&mut f, "result", &result);
                        f.push_str("/>\n");
                    }
                }
                Effect::Blur { sigma } => {
                    f.push_str("<feGaussianBlur");
                    attr(&mut f, "in", &input);
                    attr(&mut f, "stdDeviation", &n(sigma.max(0.0)));
                    attr(&mut f, "result", &result);
                    f.push_str("/>\n");
                }
                Effect::DropShadow {
                    offset: [dx, dy],
                    sigma,
                    color,
                } => {
                    f.push_str("<feGaussianBlur");
                    attr(&mut f, "in", &input);
                    attr(&mut f, "stdDeviation", &n(sigma.max(0.0)));
                    attr(&mut f, "result", &step("blur"));
                    f.push_str("/>\n<feOffset");
                    attr(&mut f, "in", &step("blur"));
                    attr(&mut f, "dx", &n(dx));
                    attr(&mut f, "dy", &n(dy));
                    attr(&mut f, "result", &step("offset"));
                    f.push_str("/>\n<feFlood");
                    paint_attrs(&mut f, "flood-color", Color { a: 255, ..color });
                    attr(
                        &mut f,
                        "flood-opacity",
                        &fmt_num(f64::from(color.a) / 255.0, 3),
                    );
                    attr(&mut f, "result", &step("color"));
                    f.push_str("/>\n<feComposite");
                    attr(&mut f, "in", &step("color"));
                    attr(&mut f, "in2", &step("offset"));
                    attr(&mut f, "operator", "in");
                    attr(&mut f, "result", &step("shadow"));
                    f.push_str("/>\n<feMerge");
                    attr(&mut f, "result", &result);
                    f.push_str("><feMergeNode");
                    attr(&mut f, "in", &step("shadow"));
                    f.push_str("/><feMergeNode");
                    attr(&mut f, "in", &input);
                    f.push_str("/></feMerge>\n");
                }
            }
            input = result;
        }
        f.push_str("</filter>\n");
        self.defs.push_str(&f);
        Some(id)
    }

    /// Add a `<mask>` to the defs (#882) and return its id. Its items go in
    /// it, written as the body's are (`scope` is the group's), so ids stay
    /// unique and nested masks, clips and gradients go to the defs before
    /// it. Every mask is a luminance mask, which Illustrator reads: an
    /// alpha mask's items are painted white by a filter (luminance × alpha
    /// is then their alpha), and an inverted mask is a white rectangle with
    /// the items over it painted `1 − colour` (luminance) or black (alpha),
    /// so `1 − value` where they draw and 1 elsewhere. A mask that does not
    /// clip is drawn over white, so the rectangle is there exactly when it
    /// clips and is inverted or neither: an unclipped inverted luminance
    /// mask is `(1 − colour) × alpha` on nothing, `1 − (value over white)`.
    /// The region is
    /// explicit (`maskUnits="userSpaceOnUse"`): SVG's default, the bounding
    /// box grown by 10 %, would crop what the group draws outside it.
    fn mask(&mut self, mask: &Mask, scope: Option<&str>) -> Result<String, RenderError> {
        let id = self.next_mask_id();
        self.mask_contents(&id, mask.kind, mask.invert, mask.clip, |w| {
            w.contents(&mask.items, None, scope)
        })?;
        Ok(id)
    }

    fn next_mask_id(&mut self) -> String {
        self.masks += 1;
        self.unique_id(&format!("mask-{}", self.masks))
    }

    fn mask_contents(
        &mut self,
        id: &str,
        kind: MaskKind,
        invert: bool,
        clip: bool,
        emit: impl FnOnce(&mut Self) -> Result<(), RenderError>,
    ) -> Result<(), RenderError> {
        let filter = match (kind, invert) {
            (MaskKind::Luminance, false) => None,
            (MaskKind::Luminance, true) => {
                Some(self.mask_filter("mask-invert", "-1 0 0 0 1 0 -1 0 0 1 0 0 -1 0 1 0 0 0 1 0"))
            }
            (MaskKind::Alpha, false) => {
                Some(self.mask_filter("mask-alpha", "0 0 0 0 1 0 0 0 0 1 0 0 0 0 1 0 0 0 1 0"))
            }
            (MaskKind::Alpha, true) => Some(self.mask_filter(
                "mask-alpha-invert",
                "0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0",
            )),
        };
        let outer = std::mem::take(&mut self.body);
        self.in_mask += 1;
        // A definition is a separate subtree in <defs>.
        let outer_depth = std::mem::take(&mut self.open_knockout_masks);
        let written = emit(self);
        self.open_knockout_masks = outer_depth;
        self.in_mask -= 1;
        let content = std::mem::replace(&mut self.body, outer);
        written?;
        let (lo, side) = (self.num(-MASK_EXTENT), self.num(2.0 * MASK_EXTENT));
        let region = |out: &mut String| {
            attr(out, "x", &lo);
            attr(out, "y", &lo);
            attr(out, "width", &side);
            attr(out, "height", &side);
        };
        self.defs.push_str("<mask");
        attr(&mut self.defs, "id", id);
        attr(&mut self.defs, "maskUnits", "userSpaceOnUse");
        region(&mut self.defs);
        self.defs.push_str(">\n");
        if invert == clip {
            self.defs.push_str("<rect");
            region(&mut self.defs);
            attr(&mut self.defs, "fill", "#ffffff");
            self.defs.push_str("/>\n");
        }
        match &filter {
            Some(filter) => {
                self.defs.push_str("<g");
                attr(&mut self.defs, "filter", &format!("url(#{filter})"));
                self.defs.push_str(">\n");
                self.defs.push_str(&content);
                self.defs.push_str("</g>\n");
            }
            None => self.defs.push_str(&content),
        }
        self.defs.push_str("</mask>\n");
        Ok(())
    }

    /// The id of the `<filter>` named `base` that maps a mask's colours by
    /// the `feColorMatrix` `values`, added to the defs the first time. In
    /// sRGB (`color-interpolation-filters`), as the colours are written: the
    /// default linearRGB would not invert them. Its region is the mask's.
    fn mask_filter(&mut self, base: &'static str, values: &str) -> String {
        if let Some(id) = self.mask_filters.get(base) {
            return id.clone();
        }
        let id = self.unique_id(base);
        let (lo, side) = (self.num(-MASK_EXTENT), self.num(2.0 * MASK_EXTENT));
        self.defs.push_str("<filter");
        attr(&mut self.defs, "id", &id);
        attr(&mut self.defs, "filterUnits", "userSpaceOnUse");
        attr(&mut self.defs, "x", &lo);
        attr(&mut self.defs, "y", &lo);
        attr(&mut self.defs, "width", &side);
        attr(&mut self.defs, "height", &side);
        attr(&mut self.defs, "color-interpolation-filters", "sRGB");
        self.defs.push_str("><feColorMatrix");
        attr(&mut self.defs, "type", "matrix");
        attr(&mut self.defs, "values", values);
        self.defs.push_str("/></filter>\n");
        self.mask_filters.insert(base, id.clone());
        id
    }

    /// Add a `<clipPath>` to the defs and return its id.
    fn clip_path(&mut self, clip: &Path) -> String {
        self.clips += 1;
        let id = self.unique_id(&format!("clip-{}", self.clips));
        let d = path_data(clip, self.opts.precision);
        self.defs.push_str("<clipPath");
        attr(&mut self.defs, "id", &id);
        self.defs.push_str("><path");
        attr(&mut self.defs, "d", &d);
        if clip.fill_rule == FillRule::EvenOdd {
            attr(&mut self.defs, "clip-rule", "evenodd");
        }
        self.defs.push_str("/></clipPath>\n");
        id
    }

    /// `paint`'s value for a `fill` or `stroke` attribute on a path with
    /// `bounds`: `url(#gradient-n)` when its gradient applies there (see
    /// [`Paint::gradient_for`]), the gradient added to the defs unless an
    /// identical one is there already; else `None`, for the solid colour.
    fn gradient_ref(&mut self, paint: &Paint, bounds: Option<[f32; 4]>) -> Option<String> {
        let g = paint.gradient_for(bounds)?;
        let definition = self.gradient_definition(g);
        if let Some(id) = self.gradients.get(&definition) {
            return Some(format!("url(#{id})"));
        }
        let id = self.unique_id(&format!("gradient-{}", self.gradients.len() + 1));
        let tag = match g.kind {
            GradientKind::Linear { .. } => "linearGradient",
            GradientKind::Radial { .. } => "radialGradient",
        };
        self.defs.push('<');
        self.defs.push_str(tag);
        attr(&mut self.defs, "id", &id);
        self.defs.push_str(&definition);
        let _ = writeln!(self.defs, "</{tag}>");
        self.gradients.insert(definition, id.clone());
        Some(format!("url(#{id})"))
    }

    /// A gradient element's attributes after its id, and its stops: an
    /// opaque `stop-color` and a `stop-opacity` below 1, as for paints.
    /// Bounding-box fractions keep four decimals at any precision: a
    /// hundredth of a large feature is many points.
    fn gradient_definition(&self, g: &Gradient) -> String {
        let (units, precision) = match g.units {
            GradientUnits::Bounds => ("objectBoundingBox", self.opts.precision.max(4)),
            GradientUnits::Points => ("userSpaceOnUse", self.opts.precision),
            GradientUnits::TransformedPoints(_) => ("userSpaceOnUse", self.opts.precision.max(4)),
        };
        let num = |v: f32| fmt_num(f64::from(v), precision);
        let mut out = String::new();
        attr(&mut out, "gradientUnits", units);
        if let GradientUnits::TransformedPoints(t) = g.units {
            attr(&mut out, "gradientTransform", &self.matrix(&t.matrix()));
        }
        match g.kind {
            GradientKind::Linear { start, end } => {
                attr(&mut out, "x1", &num(start[0]));
                attr(&mut out, "y1", &num(start[1]));
                attr(&mut out, "x2", &num(end[0]));
                attr(&mut out, "y2", &num(end[1]));
            }
            GradientKind::Radial { center, radius } => {
                attr(&mut out, "cx", &num(center[0]));
                attr(&mut out, "cy", &num(center[1]));
                attr(&mut out, "r", &num(radius));
            }
        }
        out.push('>');
        for stop in &g.stops {
            out.push_str("<stop");
            attr(&mut out, "offset", &fmt_num(f64::from(stop.offset), 4));
            let c = stop.color;
            attr(&mut out, "stop-color", &Color { a: 255, ..c }.to_hex());
            if c.a < 255 {
                attr(
                    &mut out,
                    "stop-opacity",
                    &fmt_num(f64::from(c.a) / 255.0, 3),
                );
            }
            out.push_str("/>");
        }
        out
    }

    fn paint_ref(
        &mut self,
        paint: &Paint,
        bounds: Option<[f32; 4]>,
    ) -> Result<Option<String>, RenderError> {
        let Some(pattern) = &paint.pattern else {
            return Ok(self.gradient_ref(paint, bounds));
        };
        if let Some((_, id)) = self.patterns.iter().find(|(p, _)| p == pattern) {
            return Ok(Some(format!("url(#{id})")));
        }
        let width = pattern.image.width as f32 * pattern.scale;
        let height = pattern.image.height as f32 * pattern.scale;
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Ok(None);
        }
        let item = ImageItem {
            width: pattern.image.width,
            height: pattern.image.height,
            rgba: pattern.image.rgba.clone().into(),
            dest: [0.0, 0.0, width, height],
        };
        let href = match self.image_href(&item) {
            Ok(Some(href)) => href,
            Ok(None) => return Ok(None),
            Err(error) if self.admission.is_some() => return Err(error),
            Err(_) => return Ok(None), // Preserve the original unbounded writer's fallback.
        };
        let id = self.unique_id(&format!("pattern-{}", self.patterns.len() + 1));
        let (w, h) = (
            fmt_num(f64::from(width), self.style_precision()),
            fmt_num(f64::from(height), self.style_precision()),
        );
        let placement = match pattern.origin {
            carto_core::display_list::PatternOrigin::Page => None,
            carto_core::display_list::PatternOrigin::Placed(t) => Some(self.matrix(&t.matrix())),
        };
        let out = &mut self.defs;
        out.push_str("<pattern");
        if let Some(transform) = placement {
            attr(out, "patternTransform", &transform);
        }
        attr(out, "id", &id);
        attr(out, "patternUnits", "userSpaceOnUse");
        attr(out, "x", "0");
        attr(out, "y", "0");
        attr(out, "width", &w);
        attr(out, "height", &h);
        out.push_str("><image");
        attr(out, "width", &w);
        attr(out, "height", &h);
        attr(out, "preserveAspectRatio", "none");
        attr(out, "image-rendering", "optimizeSpeed");
        attr(out, "xlink:href", &href);
        out.push_str("/></pattern>\n");
        self.patterns.push((pattern.clone(), id.clone()));
        Ok(Some(format!("url(#{id})")))
    }

    fn path(&mut self, p: &PathItem, scope: Option<&str>) -> Result<(), RenderError> {
        // A stroke without width draws nothing in the raster backend either
        // (not a hairline, which SVG cannot express).
        let stroke = p.stroke.as_ref().filter(|s| s.is_drawn());
        // Nothing to draw, as in the raster backend.
        if p.path.is_empty() || (p.fill.is_none() && stroke.is_none()) {
            return Ok(());
        }
        // `.` never occurs in a group id (`sanitize_id` replaces it and
        // `illustrator_id` encodes it), so a feature id cannot take a
        // group's id or the other way round, nor one of another layer's
        // features.
        let id = match (&p.feature, self.opts.illustrator) {
            (Some(f), true) => {
                let base = format!("{}.{}", scope.unwrap_or("feature"), f.feature_id);
                Some(self.unique_id(&base))
            }
            _ => None,
        };
        let d = path_data(&p.path, self.opts.precision);
        let style_precision = self.style_precision();
        let has_gradient = p
            .fill
            .iter()
            .chain(stroke.map(|s| &s.paint))
            .any(|paint| paint.gradient.is_some());
        let bounds = if has_gradient { p.path.bounds() } else { None };
        let fill_ref = p
            .fill
            .as_ref()
            .map(|f| self.paint_ref(f, bounds))
            .transpose()?
            .flatten();
        let stroke_ref = stroke
            .map(|s| self.paint_ref(&s.paint, bounds))
            .transpose()?
            .flatten();
        let out = &mut self.body;
        out.push_str("<path");
        if let Some(id) = &id {
            attr(out, "id", id);
        }
        attr(out, "d", &d);
        if p.path.fill_rule == FillRule::EvenOdd {
            attr(out, "fill-rule", "evenodd");
        }
        match (&p.fill, fill_ref) {
            (Some(fill), Some(url)) => {
                attr(out, "fill", &url);
                if fill.pattern.is_some() && fill.color.a < 255 {
                    attr(
                        out,
                        "fill-opacity",
                        &fmt_num(f64::from(fill.color.a) / 255.0, 3),
                    );
                }
            }
            (None, Some(_)) => unreachable!(),
            (Some(fill), None) => paint_attrs(out, "fill", fill.color),
            (None, None) => attr(out, "fill", "none"),
        }
        if let Some(stroke) = stroke {
            match stroke_ref {
                Some(url) => {
                    attr(out, "stroke", &url);
                    if stroke.paint.pattern.is_some() && stroke.paint.color.a < 255 {
                        attr(
                            out,
                            "stroke-opacity",
                            &fmt_num(f64::from(stroke.paint.color.a) / 255.0, 3),
                        );
                    }
                }
                None => paint_attrs(out, "stroke", stroke.paint.color),
            }
            stroke_attrs(out, stroke, style_precision);
        }
        if let Some(f) = &p.feature {
            attr(out, "data-id", &f.feature_id.to_string());
        }
        out.push_str("/>\n");
        Ok(())
    }

    /// Text stays text, so it remains editable in Illustrator. It is laid
    /// out as the raster backend lays it out ([`text::lines`]):
    ///
    /// - The font is `font-family`, `font-weight` and `font-style`. The
    ///   family is the face the raster backend draws with
    ///   ([`text::family`]), so a family that is not installed names the
    ///   fallback the PNG shows. Variation axes and OpenType features go in
    ///   `style`, since they have no presentation attributes.
    /// - Tracking is `letter-spacing` and the alignment `text-anchor`.
    /// - Each line of multi-line text is a `<tspan x dy>`, anchored on its
    ///   own, with the raster backend's line spacing.
    /// - On a path, the path goes in the defs and each line is a
    ///   `<textPath startOffset>`, with the baseline offset as `dy`. Each line
    ///   is a `<text>` of its own, so that no renderer has to carry `dy` from
    ///   one `<textPath>` to the next.
    /// - The halo is a stroked twin of the text written before it: no fill,
    ///   a stroke `2 × width` wide with round joins, as the raster backend
    ///   strokes the glyphs under the fill. `paint-order` would be shorter,
    ///   but Illustrator ignores it. The halo and the text are grouped so the
    ///   label moves as one.
    ///
    /// `xml:space` keeps runs of spaces, which the raster backend draws and
    /// SVG would otherwise collapse. Text the raster backend draws nothing
    /// for is left out: empty or blank text, a size that is not positive and
    /// finite, a path every glyph falls off.
    ///
    /// With [`SvgOptions::outline_text`] the text is written as
    /// [`Writer::outlined_text`] instead.
    fn text(&mut self, t: &TextItem, scope: Option<&str>) {
        let lines: Vec<text::Line> = text::lines(t)
            .into_iter()
            .filter(|line| !line.text.is_empty())
            .collect();
        if lines.is_empty() || (t.path.is_some() && text::text_blob(t).is_none()) {
            return;
        }
        if self.opts.outline_text {
            self.outlined_text(t, &lines);
            return;
        }
        // A label is named after its feature as a path is (`<layer>.<fid>`,
        // the layer being the label's group in the `labels` group;
        // `reserve_label_ids`), in both profiles, and carries the feature
        // id, so that it can be found by feature in Illustrator and in the
        // file.
        let id = match self.label_ids.get(&std::ptr::from_ref(t)) {
            Some(id) => Some(id.clone()),
            None => t.feature.map(|f| {
                let base = format!("{}.{}", scope.unwrap_or("feature"), f.feature_id);
                self.unique_id(&base)
            }),
        };
        let mut data_id = String::new();
        if let Some(f) = &t.feature {
            attr(&mut data_id, "data-id", &f.feature_id.to_string());
        }
        // Each `<text>` to write: its position attributes and content.
        let texts: Vec<(String, String)> = match &t.path {
            None => vec![self.straight_text(t, &lines)],
            Some(path) => self.text_on_path(t, path, &lines),
        };
        let font = self.font_attrs(t);
        let paints = self.text_paints(t);
        let grouped = paints.len() * texts.len() > 1;
        let out = &mut self.body;
        if grouped {
            out.push_str("<g");
            if let Some(id) = &id {
                attr(out, "id", id);
            }
            out.push_str(&data_id);
            out.push_str(">\n");
        }
        for paint in &paints {
            for (position, content) in &texts {
                out.push_str("<text");
                if !grouped && let Some(id) = &id {
                    attr(out, "id", id);
                }
                attr(out, "xml:space", "preserve");
                out.push_str(position);
                out.push_str(&font);
                out.push_str(paint);
                out.push_str(&data_id);
                out.push('>');
                out.push_str(content);
                out.push_str("</text>\n");
            }
        }
        if grouped {
            out.push_str("</g>\n");
        }
    }

    /// The paints text is written with, in drawing order: the halo when
    /// there is one, as the raster backend strokes it under the fill (no
    /// fill, a stroke `2 × width` wide with round joins), then the fill.
    fn text_paints(&self, t: &TextItem) -> Vec<String> {
        let mut paints = Vec::new();
        if let Some(halo) = t
            .halo
            .as_ref()
            .filter(|h| h.width.is_finite() && h.width > 0.0)
        {
            let mut paint = String::new();
            attr(&mut paint, "fill", "none");
            paint_attrs(&mut paint, "stroke", halo.color);
            let width = fmt_num(2.0 * f64::from(halo.width), self.style_precision());
            attr(&mut paint, "stroke-width", &width);
            attr(&mut paint, "stroke-linejoin", "round");
            paints.push(paint);
        }
        let mut fill = String::new();
        paint_attrs(&mut fill, "fill", t.paint.color);
        paints.push(fill);
        paints
    }

    /// Outlined text ([`SvgOptions::outline_text`]): the glyphs the raster
    /// backend draws, from the same shaped runs and placed the same way,
    /// straight or along the path ([`text::glyph_paths`]), as paths that
    /// need no font to render.
    ///
    /// - One `<path>` per glyph run (per font), all its glyphs in one `d`,
    ///   at the precision of stroke widths (at least three decimals) so that
    ///   small glyphs keep their shape at a coarse precision.
    /// - The halo is a stroked twin of each run's path, all of them before
    ///   the fills, as the raster backend strokes the whole text before it
    ///   fills it.
    /// - All of one item is a `<g data-text="…">` carrying the text as it
    ///   is shown (its lines, without trailing spaces), so that the label
    ///   moves as one and its text can still be searched for. In the
    ///   Illustrator profile the group also has an id made from the text
    ///   (unique, `-2`, `-3`… for repeats), so the Layers panel names it.
    fn outlined_text(&mut self, t: &TextItem, lines: &[text::Line]) {
        let precision = self.style_precision();
        let paths = self
            .prepared_outlines
            .take()
            .unwrap_or_else(|| text::glyph_paths(t));
        let outlines: Vec<String> = paths
            .iter()
            .map(|path| path_data(&display_path(path), precision))
            .collect();
        if outlines.is_empty() {
            return;
        }
        let shown: Vec<&str> = lines.iter().map(|line| line.text).collect();
        let shown = shown.join("\n");
        let id = if self.opts.illustrator {
            let base = self.id_from(&shown);
            Some(self.unique_id(&base))
        } else {
            None
        };
        let paints = self.text_paints(t);
        let out = &mut self.body;
        out.push_str("<g");
        if let Some(id) = &id {
            attr(out, "id", id);
        }
        // Line breaks and tabs as character references: an XML parser
        // turns them into spaces in an attribute value otherwise.
        let data = escape(&shown).replace('\n', "&#10;").replace('\t', "&#9;");
        if let Some(f) = &t.feature {
            attr(out, "data-id", &f.feature_id.to_string());
        }
        let _ = writeln!(out, " data-text=\"{data}\">");
        for paint in &paints {
            for d in &outlines {
                out.push_str("<path");
                attr(out, "d", d);
                out.push_str(paint);
                out.push_str("/>\n");
            }
        }
        out.push_str("</g>\n");
    }

    /// Position and content of straight text: `x`/`y` on the `<text>`, and a
    /// `<tspan x dy>` per line when there is more than one.
    fn straight_text(&self, t: &TextItem, lines: &[text::Line]) -> (String, String) {
        let x = self.num(f64::from(t.origin[0]));
        // A baseline as written, at the document's precision.
        let y = |baseline: f32| self.num(f64::from(t.origin[1]) + f64::from(baseline));
        let mut position = String::new();
        attr(&mut position, "x", &x);
        if let [line] = lines {
            attr(&mut position, "y", &y(line.baseline));
            return (position, escape(line.text));
        }
        let first = y(0.0);
        attr(&mut position, "y", &first);
        let mut content = String::new();
        let mut previous: f64 = first.parse().unwrap_or(0.0);
        for line in lines {
            // `dy` between the written baselines, so that rounding does not
            // add up over the lines.
            let baseline: f64 = y(line.baseline).parse().unwrap_or(previous);
            content.push_str("<tspan");
            attr(&mut content, "x", &x);
            if baseline != previous {
                attr(&mut content, "dy", &self.num(baseline - previous));
            }
            content.push('>');
            content.push_str(&escape(line.text));
            content.push_str("</tspan>");
            previous = baseline;
        }
        (position, content)
    }

    /// One `<textPath>` per line on `path`, which goes in the defs:
    /// `origin[0]` is the `startOffset` and `origin[1]`, plus the line's
    /// baseline, the `dy` off the path.
    fn text_on_path(
        &mut self,
        t: &TextItem,
        path: &Path,
        lines: &[text::Line],
    ) -> Vec<(String, String)> {
        self.text_paths += 1;
        let id = self.unique_id(&format!("text-path-{}", self.text_paths));
        let d = path_data(path, self.opts.precision);
        self.defs.push_str("<path");
        attr(&mut self.defs, "id", &id);
        attr(&mut self.defs, "d", &d);
        self.defs.push_str("/>\n");

        let offset = self.num(f64::from(t.origin[0]));
        lines
            .iter()
            .map(|line| {
                let mut content = String::from("<textPath");
                attr(&mut content, "xlink:href", &format!("#{id}"));
                attr(&mut content, "startOffset", &offset);
                content.push('>');
                let dy = self.num(f64::from(t.origin[1]) + f64::from(line.baseline));
                if dy == "0" {
                    content.push_str(&escape(line.text));
                } else {
                    content.push_str("<tspan");
                    attr(&mut content, "dy", &dy);
                    content.push('>');
                    content.push_str(&escape(line.text));
                    content.push_str("</tspan>");
                }
                content.push_str("</textPath>");
                (String::new(), content)
            })
            .collect()
    }

    /// `font-family`, `font-size`, weight, style, tracking, alignment, and
    /// the axes and features in `style`; each only where it differs from
    /// SVG's default.
    fn font_attrs(&self, t: &TextItem) -> String {
        let mut out = String::new();
        if let Some(family) = text::family(t) {
            attr(&mut out, "font-family", &css_string(&family));
        }
        let size = fmt_num(f64::from(t.size), self.style_precision());
        attr(&mut out, "font-size", &size);
        let weight = t.font.weight.clamp(1, 1000);
        if weight != 400 {
            attr(&mut out, "font-weight", &weight.to_string());
        }
        if t.font.italic {
            attr(&mut out, "font-style", "italic");
        }
        if t.tracking.is_finite() && t.tracking != 0.0 {
            let tracking = fmt_num(f64::from(t.tracking), self.style_precision());
            attr(&mut out, "letter-spacing", &tracking);
        }
        match t.align {
            TextAlign::Start => {}
            TextAlign::Center => attr(&mut out, "text-anchor", "middle"),
            TextAlign::End => attr(&mut out, "text-anchor", "end"),
        }
        // The axes and features the shaper applies: finite values, and tags
        // of four ASCII characters.
        let variations: Vec<String> = (t.font.variations.iter())
            .filter(|(_, value)| value.is_finite())
            .filter_map(|(tag, value)| {
                Some(format!(
                    "{} {}",
                    css_tag(tag)?,
                    fmt_num(f64::from(*value), 3)
                ))
            })
            .collect();
        let features: Vec<String> = (t.font.features.iter())
            .filter_map(|(tag, value)| {
                let value = i32::try_from(*value).unwrap_or(i32::MAX);
                Some(format!("{} {value}", css_tag(tag)?))
            })
            .collect();
        let mut style = Vec::new();
        if !variations.is_empty() {
            style.push(format!("font-variation-settings:{}", variations.join(", ")));
        }
        if !features.is_empty() {
            style.push(format!("font-feature-settings:{}", features.join(", ")));
        }
        if !style.is_empty() {
            attr(&mut out, "style", &style.join(";"));
        }
        out
    }

    fn image_href(&mut self, i: &ImageItem) -> Result<Option<String>, RenderError> {
        // Skipped, as in the raster backend, when the pixels do not form an image.
        let Some(image) = sk_image(i) else {
            return Ok(None);
        };
        let png = image
            .encode(None, EncodedImageFormat::PNG, 100)
            .ok_or(RenderError::Encode)?
            .as_bytes()
            .to_vec();
        let href = match &self.opts.images {
            SvgImages::Embed => format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&png)
            ),
            SvgImages::Link { prefix } => {
                self.image_count += 1;
                let path = format!("{prefix}{}.png", self.image_count);
                let href = percent_encode(&path);
                let linked = LinkedImage { path, png };
                if let Some(stream) = &mut self.stream {
                    (stream.image)(linked)?;
                } else {
                    self.linked_images.push(linked);
                }
                href
            }
        };
        Ok(Some(href))
    }

    fn image(&mut self, i: &ImageItem) -> Result<(), RenderError> {
        let Some(href) = self.image_href(i)? else {
            return Ok(());
        };
        let [x, y, w, h] = i.dest.map(|v| self.num(f64::from(v)));
        let out = &mut self.body;
        out.push_str("<image");
        attr(out, "x", &x);
        attr(out, "y", &y);
        attr(out, "width", &w);
        attr(out, "height", &h);
        // The raster backend stretches the image to the destination rectangle.
        attr(out, "preserveAspectRatio", "none");
        attr(out, "xlink:href", &href);
        out.push_str("/>\n");
        Ok(())
    }
}

/// The half side of a `<mask>`'s region and its filters', in the masked
/// group's space: as far as a validated node reaches (ADR 0015).
const MASK_EXTENT: f64 = carto_core::art::MAX_ART_EXTENT_PT;

/// A group's mask items (#882), then its own: the order [`Writer::group`]
/// writes them in, which the id pre-passes follow.
fn mask_then_items(g: &Group) -> impl Iterator<Item = &Item> {
    g.mask.iter().flat_map(|m| m.items.iter()).chain(&g.items)
}

/// A CSS string, `'…'`: a family name quoted this way is read as written,
/// whatever characters it has.
fn css_string(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// An OpenType tag as a CSS string, if it is one a font can have: four
/// printable ASCII characters (quotes and backslashes aside, which no
/// registered tag uses).
fn css_tag(tag: &str) -> Option<String> {
    let printable = |b: u8| (b' '..=b'~').contains(&b) && b != b'\'' && b != b'\\';
    (tag.len() == 4 && tag.bytes().all(printable)).then(|| format!("'{tag}'"))
}

/// ` name="value"`, with the value escaped.
fn attr(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    out.push_str(&escape(value));
    out.push('"');
}

/// `#rrggbb` plus a separate opacity: SVG 1.1 and Illustrator do not read
/// eight-digit hex colours.
fn paint_attrs(out: &mut String, property: &str, color: Color) {
    attr(out, property, &Color { a: 255, ..color }.to_hex());
    if color.a < 255 {
        attr(
            out,
            &format!("{property}-opacity"),
            &fmt_num(f64::from(color.a) / 255.0, 3),
        );
    }
}

/// A stroke's width, caps, joins and dashes; its paint is written apart.
fn stroke_attrs(out: &mut String, stroke: &Stroke, precision: usize) {
    attr(
        out,
        "stroke-width",
        &fmt_num(f64::from(stroke.width), precision),
    );
    // Only where the IR differs from SVG's defaults (butt caps, miter joins).
    match stroke.cap {
        LineCap::Butt => {}
        LineCap::Round => attr(out, "stroke-linecap", "round"),
        LineCap::Square => attr(out, "stroke-linecap", "square"),
    }
    match stroke.join {
        LineJoin::Miter => {}
        LineJoin::Round => attr(out, "stroke-linejoin", "round"),
        LineJoin::Bevel => attr(out, "stroke-linejoin", "bevel"),
    }
    if let Some(dash) = &stroke.dash
        && dash_is_drawn(dash)
    {
        let values: Vec<String> = dash
            .iter()
            .map(|v| fmt_num(f64::from(*v), precision))
            .collect();
        attr(out, "stroke-dasharray", &values.join(" "));
    }
}

/// Whether Skia draws this dash pattern (an even number of non-negative
/// intervals with a positive sum); otherwise the raster backend draws a solid
/// line, and so does the SVG.
fn dash_is_drawn(dash: &[f32]) -> bool {
    !dash.is_empty()
        && dash.len().is_multiple_of(2)
        && dash.iter().all(|v| v.is_finite() && *v >= 0.0)
        && dash.iter().sum::<f32>() > 0.0
}

fn css_blend(mode: BlendMode) -> Option<&'static str> {
    Some(match mode {
        BlendMode::Normal => return None,
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Darken => "darken",
        BlendMode::Lighten => "lighten",
        BlendMode::SoftLight => "soft-light",
        BlendMode::HardLight => "hard-light",
    })
}

/// A Skia path (glyph outlines) as a display-list path. SVG has no conics,
/// so a conic becomes quadratic curves, four per conic, well within a
/// thousandth of a unit at text sizes.
pub(crate) fn display_path(sk: &SkPath) -> Path {
    /// A conic becomes `2^CONIC_POW2` quads.
    const CONIC_POW2: usize = 2;
    let pt = |p: &Point| [p.x, p.y];
    let mut path = Path::new();
    for rec in sk.iter() {
        // A segment's points start with the point it starts from.
        let points = rec.points();
        let Some(end) = points.last() else {
            continue;
        };
        match rec.verb() {
            PathVerb::Move => {
                path.move_to(pt(end));
            }
            PathVerb::Line => {
                path.line_to(pt(end));
            }
            PathVerb::Quad if points.len() == 3 => {
                path.quad_to(pt(&points[1]), pt(end));
            }
            PathVerb::Cubic if points.len() == 4 => {
                path.cubic_to(pt(&points[1]), pt(&points[2]), pt(end));
            }
            PathVerb::Conic if points.len() == 3 => {
                let mut quads = [Point::default(); 1 + 2 * (1 << CONIC_POW2)];
                let n = SkPath::convert_conic_to_quads(
                    points[0],
                    points[1],
                    points[2],
                    rec.conic_weight(),
                    &mut quads,
                    CONIC_POW2,
                )
                .unwrap_or(0);
                if n == 0 {
                    path.line_to(pt(end));
                }
                for q in quads[1..].chunks_exact(2).take(n) {
                    path.quad_to(pt(&q[0]), pt(&q[1]));
                }
            }
            PathVerb::Close => {
                path.close();
            }
            // A segment with fewer points than its verb takes, which Skia
            // does not produce.
            _ => {
                path.line_to(pt(end));
            }
        }
    }
    path
}

/// SVG path data, e.g. `M1 2L3 4Z`.
fn path_data(path: &Path, precision: usize) -> String {
    let mut d = String::new();
    let point = |d: &mut String, p: [f32; 2]| {
        d.push_str(&fmt_num(f64::from(p[0]), precision));
        d.push(' ');
        d.push_str(&fmt_num(f64::from(p[1]), precision));
    };
    for cmd in &path.commands {
        match *cmd {
            PathCmd::MoveTo(p) => {
                d.push('M');
                point(&mut d, p);
            }
            PathCmd::LineTo(p) => {
                d.push('L');
                point(&mut d, p);
            }
            PathCmd::QuadTo(c, p) => {
                d.push('Q');
                point(&mut d, c);
                d.push(' ');
                point(&mut d, p);
            }
            PathCmd::CubicTo(c1, c2, p) => {
                d.push('C');
                point(&mut d, c1);
                d.push(' ');
                point(&mut d, c2);
                d.push(' ');
                point(&mut d, p);
            }
            PathCmd::Close => d.push('Z'),
        }
    }
    d
}

/// `v` with at most `precision` decimals, without trailing zeros or a
/// negative zero: `1.50` → `1.5`, `-0.001` at two decimals → `0`. Non-finite
/// values (which the scene builder filters out) are written as `0` so the
/// document stays valid.
pub fn fmt_num(v: f64, precision: usize) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let mut s = format!("{v:.precision$}");
    if s.contains('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.').len();
        s.truncate(trimmed);
    }
    if s == "-0" {
        s.remove(0);
    }
    s
}

/// Escape text for XML content and double-quoted attributes, dropping the
/// control characters XML 1.0 does not allow.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// An XML id from arbitrary text, in the default profile: ASCII letters,
/// digits, `_` and `-`, other characters replaced by `_`, starting with a
/// letter or `_`.
fn sanitize_id(s: &str) -> String {
    let mut id: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !id.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        id.insert(0, '_');
    }
    id
}

/// An XML id from a layer name in the encoding Illustrator's SVG export
/// writes, so that Illustrator reads the name back: ASCII letters and
/// digits and `-` as they are, a space as `_`, and every other character
/// (`_` and `.` included) as `_xHH_`, each UTF-16 code unit in upper-case
/// hex, at least two digits. A leading digit or `-` is encoded too, so the
/// id starts as an XML name must. `Layer 1` → `Layer_1`, `my_layer` →
/// `my_x5F_layer`, `Flüsse` → `Fl_xFC_sse`, `1 Roads` → `_x31__Roads`.
fn illustrator_id(s: &str) -> String {
    let mut id = String::with_capacity(s.len());
    for c in s.chars() {
        let start = id.is_empty();
        if c == ' ' {
            id.push('_');
        } else if c.is_ascii_alphabetic() || (!start && (c.is_ascii_digit() || c == '-')) {
            id.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(id, "_x{unit:02X}_");
            }
        }
    }
    if id.is_empty() {
        id.push('_');
    }
    id
}

/// Percent-encode a relative file path for an `xlink:href`.
fn percent_encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use carto_core::LayerId;
    use carto_core::display_list::{FeatureRef, FontSpec, Halo};

    use crate::text::text_quads;
    use skia_safe::{AlphaType, ColorType, Data, ImageInfo};

    use super::*;

    const HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
        version=\"1.1\" width=\"64px\" height=\"32px\" viewBox=\"0 0 64 32\">\n";

    /// Red, green, blue and half-transparent white.
    const PIXELS: [u8; 16] = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
    ];

    fn layer_id() -> LayerId {
        "0b9d6f5e-2d47-4a51-9f3e-6a1c2b3d4e5f".parse().unwrap()
    }

    /// A two-line label that sets every `TextItem` field but `path` (see
    /// `text_on_a_path_is_a_text_path_per_line` for that). Every field is
    /// listed: a new one has to be mapped in `Writer::text` and tested here,
    /// or the SVG drifts from the PNG.
    fn label() -> TextItem {
        TextItem {
            text: "Lake <Geneva>\n& co".into(),
            origin: [32.0, 12.5],
            size: 10.0,
            paint: Color::BLACK.into(),
            font: FontSpec {
                family: Some("Georgia".into()),
                weight: 700,
                italic: true,
                variations: vec![("wght".into(), 650.0)],
                features: vec![("smcp".into(), 1), ("liga".into(), 0)],
            },
            tracking: 0.5,
            halo: Some(Halo {
                color: Color::WHITE,
                width: 1.5,
            }),
            align: TextAlign::Center,
            path: None,
            label_origin: None,
            feature: Some(FeatureRef {
                layer: layer_id(),
                feature_id: 3,
            }),
        }
    }

    /// One layer group holding a dashed even-odd polygon with a hole, a
    /// label and a 2×2 image, the shape of a scene `build_scene` produces.
    fn scene() -> DisplayList {
        let mut path = Path {
            fill_rule: FillRule::EvenOdd,
            ..Default::default()
        };
        path.add_ring(&[[4.0, 4.0], [60.0, 4.0], [60.0, 28.0], [4.0, 28.0]]);
        path.add_ring(&[[10.126, 10.0], [20.0, 10.0], [20.0, -0.001]]);
        let mut stroke = Stroke::new(Color::rgba(0, 0, 255, 128), 1.5);
        stroke.dash = Some(vec![4.0, 2.0]);
        let mut layer = Group {
            id: Some(layer_id().to_string()),
            name: Some("Rivers & \"lakes\"".into()),
            opacity: 0.5,
            blend: BlendMode::Multiply,
            ..Default::default()
        };
        layer.push(Item::Path(PathItem {
            path,
            fill: Some(Color::rgb(0xcf, 0xd8, 0xdc).into()),
            stroke: Some(stroke),
            feature: Some(FeatureRef {
                layer: layer_id(),
                feature_id: 7,
            }),
        }));
        layer.push(Item::Text(label()));
        layer.push(Item::Image(ImageItem {
            width: 2,
            height: 2,
            rgba: Arc::new(PIXELS.to_vec()).into(),
            dest: [0.0, 0.0, 8.0, 8.0],
        }));
        let mut root = Group::named("map");
        root.push(Item::Group(layer));
        DisplayList {
            root,
            ..Default::default()
        }
    }

    /// Replace each base64 payload with `…`: PNG bytes depend on the
    /// encoder's version, the pixels are checked by decoding instead.
    fn without_payloads(svg: &str) -> String {
        let marker = "base64,";
        let mut out = String::new();
        let mut rest = svg;
        while let Some(start) = rest.find(marker) {
            out.push_str(&rest[..start + marker.len()]);
            out.push('…');
            rest = &rest[start + marker.len()..];
            rest = &rest[rest.find('"').unwrap()..];
        }
        out.push_str(rest);
        out
    }

    fn decode_rgba(png: &[u8]) -> Vec<u8> {
        let image = skia_safe::images::deferred_from_encoded_data(Data::new_copy(png), None)
            .expect("a PNG");
        let info = ImageInfo::new(
            image.dimensions(),
            ColorType::RGBA8888,
            AlphaType::Unpremul,
            None,
        );
        let mut buf = vec![0u8; info.compute_min_byte_size()];
        assert!(image.read_pixels(
            &info,
            &mut buf,
            info.min_row_bytes(),
            (0, 0),
            skia_safe::image::CachingHint::Allow,
        ));
        buf
    }

    #[test]
    fn writes_groups_paths_text_and_images() {
        let doc = write_svg(&scene(), 64, 32, Some(Color::WHITE), &SvgOptions::default()).unwrap();
        let label = label();
        // The face the raster backend draws with: Georgia, where installed.
        let family = text::family(&label).unwrap();
        let lines = text::lines(&label);
        let dy = fmt_num(
            fmt_num(12.5 + f64::from(lines[1].baseline), 2)
                .parse::<f64>()
                .unwrap()
                - 12.5,
            2,
        );
        let font = format!(
            "xml:space=\"preserve\" x=\"32\" y=\"12.5\" font-family=\"'{family}'\" font-size=\"10\" \
             font-weight=\"700\" font-style=\"italic\" letter-spacing=\"0.5\" \
             text-anchor=\"middle\" \
             style=\"font-variation-settings:'wght' 650;font-feature-settings:'smcp' 1, 'liga' 0\""
        );
        let lines = format!(
            "<tspan x=\"32\">Lake &lt;Geneva&gt;</tspan>\
             <tspan x=\"32\" dy=\"{dy}\">&amp; co</tspan>"
        );
        let expected = format!(
            "{HEADER}\
            <rect id=\"background\" width=\"64\" height=\"32\" fill=\"#ffffff\"/>\n\
            <g id=\"layer-0b9d6f5e-2d47-4a51-9f3e-6a1c2b3d4e5f\" \
            data-layer=\"Rivers &amp; &quot;lakes&quot;\" opacity=\"0.5\" \
            style=\"mix-blend-mode:multiply\">\n\
            <path d=\"M4 4L60 4L60 28L4 28ZM10.13 10L20 10L20 0Z\" fill-rule=\"evenodd\" \
            fill=\"#cfd8dc\" stroke=\"#0000ff\" stroke-opacity=\"0.502\" stroke-width=\"1.5\" \
            stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-dasharray=\"4 2\" \
            data-id=\"7\"/>\n\
            <g id=\"layer-0b9d6f5e-2d47-4a51-9f3e-6a1c2b3d4e5f.3\" data-id=\"3\">\n\
            <text {font} fill=\"none\" stroke=\"#ffffff\" stroke-width=\"3\" \
            stroke-linejoin=\"round\" data-id=\"3\">{lines}</text>\n\
            <text {font} fill=\"#000000\" data-id=\"3\">{lines}</text>\n\
            </g>\n\
            <image x=\"0\" y=\"0\" width=\"8\" height=\"8\" preserveAspectRatio=\"none\" \
            xlink:href=\"data:image/png;base64,…\"/>\n\
            </g>\n\
            </svg>\n"
        );
        assert_eq!(without_payloads(&doc.svg), expected);
        assert!(doc.linked_images.is_empty());

        let payload = doc.svg.split("base64,").nth(1).unwrap();
        let payload = &payload[..payload.find('"').unwrap()];
        let png = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .unwrap();
        assert_eq!(decode_rgba(&png), PIXELS, "the image round-trips");
    }

    #[test]
    fn illustrator_profile_names_ids_after_layers_and_keeps_blend_modes() {
        let opts = SvgOptions {
            illustrator: true,
            ..Default::default()
        };
        let doc = write_svg(&scene(), 64, 32, None, &opts).unwrap();
        let svg = without_payloads(&doc.svg);
        assert!(
            svg.contains(
                "<g id=\"Rivers__x26___x22_lakes_x22_\" \
                 data-name=\"Rivers &amp; &quot;lakes&quot;\" \
                 data-layer=\"Rivers &amp; &quot;lakes&quot;\" opacity=\"0.5\" \
                 style=\"mix-blend-mode:multiply\">\n"
            ),
            "{svg}"
        );
        assert!(
            svg.contains("<path id=\"Rivers__x26___x22_lakes_x22_.7\" d=\"M4 4L"),
            "{svg}"
        );
        // The label is named after its feature, as the path is.
        assert!(
            svg.contains("<g id=\"Rivers__x26___x22_lakes_x22_.3\" data-id=\"3\">\n"),
            "{svg}"
        );
        assert!(!svg.contains("<rect"), "no background was asked for");
        // Everything else is as in the default profile.
        let default = without_payloads(
            &write_svg(&scene(), 64, 32, None, &SvgOptions::default())
                .unwrap()
                .svg,
        );
        let strip = |s: &str| {
            s.lines()
                .filter(|l| !l.starts_with("<g ") && !l.starts_with("<path "))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(strip(&svg), strip(&default));
    }

    /// A filled triangle drawn for feature `feature_id`.
    fn feature(feature_id: i64) -> Item {
        Item::Path(PathItem {
            path: Path::polygon(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: Some(FeatureRef {
                layer: layer_id(),
                feature_id,
            }),
        })
    }

    /// An empty layer group: a [`Group::id`], as `build_scene` gives it, and
    /// a name.
    fn layer(id: usize, name: &str) -> Group {
        Group {
            id: Some(format!("layer-{id}")),
            name: Some(name.into()),
            ..Default::default()
        }
    }

    /// The `id`s of a page with `root` and a background, written in the
    /// Illustrator profile, in document order.
    fn illustrator_ids(root: Group) -> Vec<String> {
        let opts = SvgOptions {
            illustrator: true,
            ..Default::default()
        };
        let svg = write_svg(
            &DisplayList {
                root,
                ..Default::default()
            },
            10,
            10,
            Some(Color::WHITE),
            &opts,
        )
        .unwrap()
        .svg;
        svg.split(" id=\"")
            .skip(1)
            .map(|s| s[..s.find('"').unwrap()].to_string())
            .collect()
    }

    /// Illustrator-profile layers named `background`, `1 Roads` (clipped,
    /// with the features `first_roads`), `1 Roads` again, `clip-1` and
    /// `Ünïcode`, each holding a feature path; the `id`s in document order.
    fn layer_ids(first_roads: &[i64]) -> Vec<String> {
        let mut root = Group::default();
        for (i, name) in ["background", "1 Roads", "1 Roads", "clip-1", "Ünïcode"]
            .into_iter()
            .enumerate()
        {
            let mut g = layer(i, name);
            match i {
                1 => {
                    g.clip = Some(Path::polygon(&[[0.0, 0.0], [8.0, 0.0], [8.0, 8.0]]));
                    first_roads.iter().for_each(|&id| g.push(feature(id)));
                }
                2 => g.push(feature(2)),
                _ => g.push(feature(1)),
            }
            root.push(Item::Group(g));
        }
        illustrator_ids(root)
    }

    #[test]
    fn ids_are_sanitised_and_unique() {
        assert_eq!(
            layer_ids(&[2]),
            [
                // The defs come first: the clip yields to the layer that is
                // named like it.
                "clip-1-2",
                "background",
                "background-2",
                "background-2.1",
                "_x31__Roads",
                "_x31__Roads.2",
                "_x31__Roads-2",
                "_x31__Roads-2.2",
                "clip-1",
                "clip-1.1",
                "_xDC_n_xEF_code",
                "_xDC_n_xEF_code.1",
            ]
        );
    }

    /// The encoding Illustrator's SVG export writes for layer names, which
    /// Illustrator reads back as the name; the default profile only
    /// replaces. Neither ever writes a `.`, which separates a feature id
    /// from its layer's.
    #[test]
    fn illustrator_ids_encode_names_as_illustrator_does() {
        for (name, id) in [
            ("Layer 1", "Layer_1"),
            ("Flüsse", "Fl_xFC_sse"),
            ("1 Roads", "_x31__Roads"),
            ("my_layer v1.2", "my_x5F_layer_v1_x2E_2"),
            ("-roads-", "_x2D_roads-"),
            (" 2", "_2"),
            ("河川", "_x6CB3__x5DDD_"),
            ("🗺 Map", "_xD83D__xDDFA__Map"),
            ("tab\there", "tab_x09_here"),
            ("", "_"),
        ] {
            assert_eq!(illustrator_id(name), id, "{name:?}");
            assert!(!sanitize_id(name).contains('.'), "{name:?}");
        }
        assert_eq!(sanitize_id("Flüsse"), "Fl_sse");
        assert_eq!(sanitize_id("1 Roads"), "_1_Roads");
        assert_eq!(sanitize_id("v1.2"), "v1_2");
    }

    /// A layer's id does not depend on how many features an earlier layer
    /// has: with `-` joining feature ids, the first layer's feature 2 took
    /// `_1_Roads-2` and pushed the second layer to `_1_Roads-3`.
    #[test]
    fn ids_are_stable_when_an_earlier_layer_changes() {
        let second_layer = |ids: Vec<String>| {
            let at = (ids.iter().position(|id| id == "_x31__Roads-2"))
                .unwrap_or_else(|| panic!("{ids:?}"));
            ids[at..at + 2].to_vec()
        };
        let expected = ["_x31__Roads-2", "_x31__Roads-2.2"];
        assert_eq!(second_layer(layer_ids(&[2])), expected);
        assert_eq!(second_layer(layer_ids(&[1, 2, 3, 4])), expected);
        assert_eq!(second_layer(layer_ids(&[])), expected);
        // A repeated feature id stays unique.
        let ids = layer_ids(&[2, 2]);
        assert!(ids.contains(&"_x31__Roads.2-2".to_string()), "{ids:?}");
    }

    /// A layer as `build_scene` draws it, holding features 1 and 2, each a
    /// casing and a fill: in one group per symbol level when `levels`, and
    /// otherwise casing then fill, feature by feature.
    fn roads(id: usize, name: &str, levels: bool) -> Group {
        let mut layer = layer(id, name);
        if levels {
            for level in 1..=2 {
                let mut group = Group::named(format!("symbol level {level}"));
                group.push(feature(1));
                group.push(feature(2));
                layer.push(Item::Group(group));
            }
        } else {
            for feature_id in [1, 1, 2, 2] {
                layer.push(feature(feature_id));
            }
        }
        layer
    }

    /// Features in symbol-level groups are named after their layer, as
    /// without symbol levels, so turning them on or off in one layer leaves
    /// the other layers' ids as they are (with the symbol level as the
    /// scope, the second layer's were `symbol_level_1-2.1` with symbol
    /// levels in the first, and `symbol_level_1.1` without).
    #[test]
    fn features_in_symbol_levels_are_named_after_their_layer() {
        let ids = |levels: bool| {
            let mut root = Group::default();
            root.push(Item::Group(roads(0, "Streets", levels)));
            root.push(Item::Group(roads(1, "Paths", true)));
            illustrator_ids(root)
        };
        let paths = [
            "Paths",
            "Paths-symbol_level_1",
            "Paths.1",
            "Paths.2",
            "Paths-symbol_level_2",
            "Paths.1-2",
            "Paths.2-2",
        ];
        let streets_with_levels = [
            "background",
            "Streets",
            "Streets-symbol_level_1",
            "Streets.1",
            "Streets.2",
            "Streets-symbol_level_2",
            "Streets.1-2",
            "Streets.2-2",
        ];
        assert_eq!(ids(true), [&streets_with_levels[..], &paths].concat());
        let streets_without_levels = [
            "background",
            "Streets",
            "Streets.1",
            "Streets.1-2",
            "Streets.2",
            "Streets.2-2",
        ];
        assert_eq!(ids(false), [&streets_without_levels[..], &paths].concat());

        // A symbol level is not a layer: its name is `data-name` in both
        // profiles, and it has an id only in the Illustrator profile.
        let mut root = Group::default();
        root.push(Item::Group(roads(0, "Streets", true)));
        let dl = DisplayList {
            root,
            ..Default::default()
        };
        let group_tags = |illustrator| {
            let opts = SvgOptions {
                illustrator,
                ..Default::default()
            };
            let svg = write_svg(&dl, 10, 10, None, &opts).unwrap().svg;
            (svg.lines())
                .filter(|l| l.starts_with("<g"))
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            group_tags(true),
            [
                "<g id=\"Streets\" data-layer=\"Streets\">",
                "<g id=\"Streets-symbol_level_1\" data-name=\"symbol level 1\">",
                "<g id=\"Streets-symbol_level_2\" data-name=\"symbol level 2\">",
            ]
        );
        assert_eq!(
            group_tags(false),
            [
                "<g id=\"layer-layer-0\" data-layer=\"Streets\">",
                "<g data-name=\"symbol level 1\">",
                "<g data-name=\"symbol level 2\">",
            ]
        );
    }

    /// A group without an id at the top, such as the labels, is named after
    /// itself, and the layers inside it, which take their ids before it,
    /// after theirs.
    #[test]
    fn a_top_level_group_without_an_id_keeps_its_name() {
        let mut streets_labels = layer(1, "Streets");
        streets_labels.push(feature(3));
        let mut labels = Group::named("labels");
        labels.push(Item::Group(streets_labels));
        let mut root = Group::default();
        root.push(Item::Group(layer(0, "Streets")));
        root.push(Item::Group(labels));
        assert_eq!(
            illustrator_ids(root),
            [
                "background",
                "Streets",
                "labels",
                "Streets-2",
                "Streets-2.3"
            ]
        );
    }

    /// The page and precision rule every caller shares: no page without
    /// area, as in the raster backend, and at most six decimals.
    #[test]
    fn empty_pages_and_too_many_decimals_are_refused() {
        let dl = DisplayList::default();
        for (width, height) in [(0, 10), (10, 0), (0, 0)] {
            let err = write_svg(&dl, width, height, None, &SvgOptions::default()).unwrap_err();
            assert!(
                matches!(err, RenderError::Surface(w, h) if (w, h) == (width, height)),
                "{err}"
            );
            assert!(matches!(
                crate::raster::render_rgba(&dl, width, height, None),
                Err(RenderError::Surface(..))
            ));
        }
        let precise = |precision| SvgOptions {
            precision,
            ..Default::default()
        };
        assert!(write_svg(&dl, 10, 10, None, &precise(SvgOptions::MAX_PRECISION)).is_ok());
        for precision in [7, 255, usize::MAX] {
            let err = write_svg(&dl, 10, 10, None, &precise(precision)).unwrap_err();
            assert!(
                matches!(err, RenderError::SvgPrecision(p) if p == precision),
                "{err}"
            );
        }
        assert_eq!(
            RenderError::SvgPrecision(7).to_string(),
            "SVG precision must be 0 to 6, got 7"
        );
    }

    #[test]
    fn units_and_precision() {
        let dl = DisplayList::default();
        let header = |unit, precision| {
            let opts = SvgOptions {
                unit,
                precision,
                ..Default::default()
            };
            let svg = write_svg(&dl, 720, 360, None, &opts).unwrap().svg;
            svg.lines().nth(1).unwrap().to_string()
        };
        assert!(
            header(SvgUnit::Px, 2)
                .ends_with("width=\"720px\" height=\"360px\" viewBox=\"0 0 720 360\">")
        );
        assert!(
            header(SvgUnit::Pt, 2)
                .ends_with("width=\"720pt\" height=\"360pt\" viewBox=\"0 0 720 360\">")
        );
        assert!(
            header(SvgUnit::Mm, 0)
                .ends_with("width=\"254mm\" height=\"127mm\" viewBox=\"0 0 720 360\">")
        );

        let mut root = Group::default();
        root.push(Item::Path(PathItem {
            path: Path::polyline(&[[1.23456, -0.0004], [2.75, 3.0]]),
            fill: None,
            stroke: Some(Stroke::new(Color::BLACK, 0.25)),
            feature: None,
        }));
        let dl = DisplayList {
            root,
            ..Default::default()
        };
        let path = |precision| {
            let opts = SvgOptions {
                precision,
                ..Default::default()
            };
            let svg = write_svg(&dl, 4, 4, None, &opts).unwrap().svg;
            svg.lines().nth(2).unwrap().to_string()
        };
        assert_eq!(
            path(3),
            "<path d=\"M1.235 0L2.75 3\" fill=\"none\" stroke=\"#000000\" stroke-width=\"0.25\" \
             stroke-linecap=\"round\" stroke-linejoin=\"round\"/>"
        );
        assert_eq!(
            path(0),
            "<path d=\"M1 0L3 3\" fill=\"none\" stroke=\"#000000\" stroke-width=\"0.25\" \
             stroke-linecap=\"round\" stroke-linejoin=\"round\"/>"
        );
    }

    #[test]
    fn clips_go_to_defs() {
        let mut g = Group {
            clip: Some(Path::polygon(&[[0.0, 0.0], [8.0, 0.0], [8.0, 8.0]])),
            ..Default::default()
        };
        g.push(Item::Path(PathItem {
            path: Path::circle(4.0, 4.0, 4.0),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: None,
        }));
        // A clipped root is kept as a group.
        let doc = write_svg(
            &DisplayList {
                root: g,
                ..Default::default()
            },
            8,
            8,
            None,
            &SvgOptions::default(),
        )
        .unwrap();
        let body = doc.svg.split_once("viewBox=\"0 0 8 8\">\n").unwrap().1;
        assert!(
            body.starts_with(
                "<defs>\n<clipPath id=\"clip-1\"><path d=\"M0 0L8 0L8 8Z\"/></clipPath>\n</defs>\n\
                 <g clip-path=\"url(#clip-1)\">\n<path d=\"M8 4C8 6.21"
            ),
            "{body}"
        );
    }

    #[test]
    fn patterns_share_page_origin_and_svg_definition() {
        use carto_core::display_list::{ImageData, Pattern, PatternOrigin};
        let image = Arc::new(ImageData {
            width: 2,
            height: 2,
            rgba: Arc::new(PIXELS.to_vec()),
        });
        let paint = Paint {
            tagged: None,
            overprint: false,
            color: Color::WHITE.with_alpha(128),
            gradient: None,
            pattern: Some(Pattern {
                image,
                scale: 2.0,
                origin: PatternOrigin::Page,
            }),
        };
        let mut dl = DisplayList::default();
        // The shared boundary deliberately falls inside a tile.
        for (x0, x1) in [(0.0, 7.0), (7.0, 16.0)] {
            dl.root.push(Item::Path(PathItem {
                path: Path::polygon(&[[x0, 0.0], [x1, 0.0], [x1, 8.0], [x0, 8.0]]),
                fill: Some(paint.clone()),
                stroke: None,
                feature: None,
            }));
        }
        let doc = write_svg(&dl, 16, 8, Some(Color::WHITE), &SvgOptions::default()).unwrap();
        assert_eq!(doc.svg.matches("<pattern ").count(), 1);
        assert_eq!(doc.svg.matches("fill=\"url(#pattern-1)\"").count(), 2);
        assert!(doc.svg.contains("patternUnits=\"userSpaceOnUse\""));
        let pixels = crate::raster::render_rgba(&dl, 16, 8, Some(Color::WHITE)).unwrap();
        for y in 0..8 {
            for x in 0..12 {
                assert_eq!(
                    &pixels[(y * 16 + x) * 4..(y * 16 + x + 1) * 4],
                    &pixels[(y * 16 + x + 4) * 4..(y * 16 + x + 5) * 4]
                );
            }
        }
        let other = resvg_rgba(&doc.svg, 16, 8, Color::WHITE, false);
        assert!(
            pixels.iter().zip(&other).all(|(a, b)| a.abs_diff(*b) <= 2),
            "skia {:?}, svg {:?}",
            &pixels[..64],
            &other[..64]
        );
        let linked = write_svg(
            &dl,
            16,
            8,
            None,
            &SvgOptions {
                images: SvgImages::Link {
                    prefix: "tiles/".into(),
                },
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(linked.linked_images.len(), 1);
        assert!(linked.svg.contains("tiles/1.png"));
    }

    /// Every path painted with the same gradient refers to one definition;
    /// another gradient gets its own, a stroke's too, and a path without
    /// area takes the solid colour.
    #[test]
    fn gradients_go_to_defs_once_each() {
        use carto_core::display_list::GradientStop;
        let stops = |to: Color| {
            vec![
                GradientStop {
                    offset: 0.0,
                    color: Color::rgb(0xbb, 0xde, 0xfb),
                },
                GradientStop {
                    offset: 1.0,
                    color: to,
                },
            ]
        };
        let lake = Paint {
            tagged: None,
            overprint: false,
            pattern: None,
            color: Color::rgb(0x90, 0xca, 0xf9),
            gradient: Some(Box::new(Gradient::linear_at_angle(
                90.0,
                stops(Color::rgb(0x1e, 0x88, 0xe5)),
            ))),
        };
        let radial = Paint {
            tagged: None,
            overprint: false,
            pattern: None,
            color: Color::BLACK,
            gradient: Some(Box::new(Gradient::radial_in_bounds(stops(Color::rgba(
                0, 0, 0, 128,
            ))))),
        };
        let item = |path: Path, fill: Option<&Paint>, stroke: Option<&Paint>, id: i64| {
            Item::Path(PathItem {
                path,
                fill: fill.cloned(),
                stroke: stroke.map(|p| Stroke {
                    paint: p.clone(),
                    ..Stroke::new(Color::BLACK, 2.0)
                }),
                feature: Some(FeatureRef {
                    layer: layer_id(),
                    feature_id: id,
                }),
            })
        };
        let square = |x: f32| Path::polygon(&[[x, 0.0], [x + 8.0, 0.0], [x + 8.0, 8.0]]);
        let mut root = Group::default();
        root.push(item(square(0.0), Some(&lake), None, 1));
        root.push(item(square(10.0), Some(&lake), Some(&radial), 2));
        root.push(item(square(20.0), Some(&lake), None, 3));
        // A horizontal line has no height: its stroke is the solid colour.
        root.push(item(
            Path::polyline(&[[0.0, 12.0], [30.0, 12.0]]),
            None,
            Some(&radial),
            4,
        ));
        let dl = DisplayList {
            root,
            ..Default::default()
        };
        let svg = write_svg(&dl, 32, 16, None, &SvgOptions::default())
            .unwrap()
            .svg;
        assert_eq!(svg.matches("<linearGradient").count(), 1, "{svg}");
        assert_eq!(svg.matches("<radialGradient").count(), 1, "{svg}");
        assert!(
            svg.contains(
                "<defs>\n<linearGradient id=\"gradient-1\" gradientUnits=\"objectBoundingBox\" \
                 x1=\"0.5\" y1=\"1\" x2=\"0.5\" y2=\"0\"><stop offset=\"0\" \
                 stop-color=\"#bbdefb\"/><stop offset=\"1\" stop-color=\"#1e88e5\"/>\
                 </linearGradient>\n<radialGradient id=\"gradient-2\" \
                 gradientUnits=\"objectBoundingBox\" cx=\"0.5\" cy=\"0.5\" r=\"0.5\"><stop \
                 offset=\"0\" stop-color=\"#bbdefb\"/><stop offset=\"1\" stop-color=\"#000000\" \
                 stop-opacity=\"0.502\"/></radialGradient>\n</defs>\n"
            ),
            "{svg}"
        );
        assert_eq!(svg.matches("fill=\"url(#gradient-1)\"").count(), 3, "{svg}");
        assert!(
            svg.contains(
                "fill=\"url(#gradient-1)\" stroke=\"url(#gradient-2)\" stroke-width=\"2\""
            ),
            "{svg}"
        );
        assert!(
            svg.contains(
                "<path d=\"M0 12L30 12\" fill=\"none\" stroke=\"#000000\" stroke-width=\"2\""
            ),
            "{svg}"
        );

        // Gradients in points keep their coordinates in the document's
        // units and precision.
        let mut points = Gradient::radial_in_bounds(stops(Color::WHITE));
        points.units = GradientUnits::Points;
        points.kind = GradientKind::Radial {
            center: [16.123_456, 8.0],
            radius: 12.5,
        };
        let mut root = Group::default();
        let paint = Paint {
            tagged: None,
            overprint: false,
            pattern: None,
            color: Color::BLACK,
            gradient: Some(Box::new(points)),
        };
        root.push(item(
            Path::polyline(&[[0.0, 12.0], [30.0, 12.0]]),
            None,
            Some(&paint),
            5,
        ));
        let dl = DisplayList {
            root,
            ..Default::default()
        };
        let svg = write_svg(&dl, 32, 16, None, &SvgOptions::default())
            .unwrap()
            .svg;
        assert!(
            svg.contains(
                "<radialGradient id=\"gradient-1\" gradientUnits=\"userSpaceOnUse\" \
                 cx=\"16.12\" cy=\"8\" r=\"12.5\">"
            ),
            "{svg}"
        );
        assert!(svg.contains("stroke=\"url(#gradient-1)\""), "{svg}");
    }

    #[test]
    fn linked_images_are_returned_for_the_caller_to_write() {
        let opts = SvgOptions {
            images: SvgImages::Link {
                prefix: "my map-image-".into(),
            },
            ..Default::default()
        };
        let doc = write_svg(&scene(), 64, 32, None, &opts).unwrap();
        assert!(
            doc.svg.contains(" xlink:href=\"my%20map-image-1.png\"/>\n"),
            "{}",
            doc.svg
        );
        assert_eq!(doc.linked_images.len(), 1);
        assert_eq!(doc.linked_images[0].path, "my map-image-1.png");
        assert_eq!(decode_rgba(&doc.linked_images[0].png), PIXELS);
    }

    #[test]
    fn undrawable_dashes_and_empty_paths_match_the_raster_backend() {
        assert!(dash_is_drawn(&[4.0, 2.0]));
        assert!(!dash_is_drawn(&[4.0]));
        assert!(!dash_is_drawn(&[0.0, 0.0]));
        assert!(!dash_is_drawn(&[4.0, -1.0]));
        let mut root = Group::default();
        root.push(Item::Path(PathItem {
            path: Path::new(),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: None,
        }));
        root.push(Item::Path(PathItem {
            path: Path::polygon(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
            fill: None,
            stroke: None,
            feature: None,
        }));
        let svg = write_svg(
            &DisplayList {
                root,
                ..Default::default()
            },
            4,
            4,
            None,
            &SvgOptions::default(),
        )
        .unwrap()
        .svg;
        assert!(!svg.contains("<path"), "{svg}");
    }

    /// Skia would draw a zero width as a one-pixel hairline; the IR draws no
    /// line in either backend (`Stroke::is_drawn`, and the raster test
    /// `strokes_without_width_draw_nothing`).
    #[test]
    fn strokes_without_width_are_left_out() {
        let triangle = Path::polygon(&[[0.0, 0.0], [4.0, 0.0], [0.0, 4.0]]);
        let mut root = Group::default();
        for width in [0.0, -1.0, f32::NAN] {
            root.push(Item::Path(PathItem {
                path: triangle.clone(),
                fill: None,
                stroke: Some(Stroke::new(Color::BLACK, width)),
                feature: None,
            }));
        }
        root.push(Item::Path(PathItem {
            path: triangle,
            fill: Some(Color::WHITE.into()),
            stroke: Some(Stroke::new(Color::BLACK, 0.0)),
            feature: None,
        }));
        let svg = write_svg(
            &DisplayList {
                root,
                ..Default::default()
            },
            4,
            4,
            None,
            &SvgOptions::default(),
        )
        .unwrap()
        .svg;
        let paths: Vec<&str> = svg.lines().filter(|l| l.starts_with("<path")).collect();
        assert_eq!(
            paths,
            ["<path d=\"M0 0L4 0L0 4Z\" fill=\"#ffffff\"/>"],
            "only the fill is drawn"
        );
    }

    fn text_scene(items: impl IntoIterator<Item = TextItem>) -> DisplayList {
        let mut root = Group::default();
        for t in items {
            root.push(Item::Text(t));
        }
        DisplayList {
            root,
            ..Default::default()
        }
    }

    /// The SVG after the `<svg>` start tag.
    fn body(dl: &DisplayList, width: u32, height: u32) -> String {
        let svg = write_svg(dl, width, height, None, &SvgOptions::default())
            .unwrap()
            .svg;
        let start = format!("viewBox=\"0 0 {width} {height}\">\n");
        svg.split_once(&start).unwrap().1.to_string()
    }

    /// Text the raster backend draws nothing for writes no `<text>` (a
    /// negative size would be an SVG error that viewers replace with their
    /// default size).
    #[test]
    fn text_the_raster_backend_does_not_draw_is_left_out() {
        let sea = |size: f32| TextItem {
            halo: Some(Halo {
                color: Color::WHITE,
                width: 2.0,
            }),
            ..TextItem::new("Sea", [4.0, 20.0], size, Color::BLACK)
        };
        let short = Path::polyline(&[[0.0, 10.0], [4.0, 10.0]]);
        let items = [
            sea(0.0),
            sea(-5.0),
            sea(f32::NAN),
            sea(f32::INFINITY),
            TextItem {
                text: String::new(),
                ..sea(12.0)
            },
            TextItem {
                text: "  \n ".into(),
                ..sea(12.0)
            },
            TextItem {
                path: Some(Path::new()),
                ..sea(12.0)
            },
            // Every glyph past the end of the path.
            TextItem {
                path: Some(short),
                origin: [100.0, 0.0],
                ..sea(12.0)
            },
        ];
        let dl = text_scene(items);
        assert_eq!(body(&dl, 32, 32), "</svg>\n");
        let grey = Color::rgb(128, 128, 128);
        let png = crate::raster::render_rgba(&dl, 32, 32, Some(grey)).unwrap();
        assert!(
            png.chunks_exact(4).all(|p| p == [128, 128, 128, 255]),
            "the raster backend draws none of them either"
        );
    }

    #[test]
    fn one_line_is_plain_text_on_its_baseline() {
        // A leading break moves the line down; trailing spaces take no part
        // in alignment and are dropped.
        let t = TextItem {
            align: TextAlign::End,
            ..TextItem::new("\nSea  ", [40.0, 10.0], 12.0, Color::BLACK)
        };
        let baseline = text::lines(&t)[1].baseline;
        assert!(baseline > 10.0, "a line down, got {baseline}");
        let family = text::family(&t).unwrap();
        assert_eq!(
            body(&text_scene([t]), 64, 32),
            format!(
                "<text xml:space=\"preserve\" x=\"40\" y=\"{}\" font-family=\"'{family}'\" \
                 font-size=\"12\" text-anchor=\"end\" fill=\"#000000\">Sea</text>\n</svg>\n",
                fmt_num(10.0 + f64::from(baseline), 2)
            )
        );
    }

    #[test]
    fn font_family_names_the_face_the_png_shows() {
        let family_attr = |t: &TextItem| {
            let svg = body(&text_scene([t.clone()]), 64, 32);
            let value = svg.split("font-family=\"").nth(1).unwrap();
            value[..value.find('"').unwrap()].to_string()
        };
        let plain = TextItem::new("Sea", [0.0, 10.0], 12.0, Color::BLACK);
        let drawn = text::shape(&plain)[0].font.typeface().family_name();
        assert_eq!(family_attr(&plain), format!("'{drawn}'"));
        let mut missing = plain.clone();
        missing.font.family = Some("No Such Font Family 4c1d".into());
        assert_eq!(
            family_attr(&missing),
            format!("'{drawn}'"),
            "a family that is not installed names the fallback"
        );
        assert_eq!(css_string("Bob's \\ Font"), "'Bob\\'s \\\\ Font'");
    }

    /// Axes and features the shaper ignores are left out, as are SVG's
    /// defaults (weight 400, upright, no tracking, start alignment).
    #[test]
    fn font_settings_the_shaper_takes() {
        let mut t = TextItem::new("Sea", [0.0, 10.0], 12.0, Color::BLACK);
        t.font.weight = 2000;
        t.font.variations = vec![("wght".into(), f32::NAN), ("wdth".into(), 80.25)];
        t.font.features = vec![
            ("li".into(), 0),
            ("smcp".into(), u32::MAX),
            ("a'bc".into(), 1),
        ];
        t.tracking = -0.25;
        let svg = body(&text_scene([t.clone()]), 64, 32);
        assert!(
            svg.contains(
                " font-size=\"12\" font-weight=\"1000\" letter-spacing=\"-0.25\" \
                 style=\"font-variation-settings:'wdth' 80.25;\
                 font-feature-settings:'smcp' 2147483647\" fill="
            ),
            "{svg}"
        );
        t.font = FontSpec::default();
        t.tracking = f32::NAN;
        let svg = body(&text_scene([t]), 64, 32);
        for name in [
            "font-weight",
            "font-style",
            "letter-spacing",
            "text-anchor",
            "style",
        ] {
            assert!(!svg.contains(&format!(" {name}=")), "{svg}");
        }
    }

    #[test]
    fn text_on_a_path_is_a_text_path_per_line() {
        let mut arc = Path::new();
        arc.move_to([10.0, 50.0]);
        arc.cubic_to([10.0, 10.0], [90.0, 10.0], [90.0, 50.0]);
        let t = TextItem {
            path: Some(arc),
            origin: [50.0, -2.0],
            align: TextAlign::Center,
            halo: Some(Halo {
                color: Color::WHITE,
                width: 1.0,
            }),
            ..TextItem::new("Mediterranean\nSea", [0.0, 0.0], 8.0, Color::BLACK)
        };
        let family = text::family(&t).unwrap();
        let second = fmt_num(-2.0 + f64::from(text::lines(&t)[1].baseline), 2);
        let text = |paint: &str, line: &str, dy: &str| {
            format!(
                "<text xml:space=\"preserve\" font-family=\"'{family}'\" font-size=\"8\" \
                 text-anchor=\"middle\" {paint}><textPath xlink:href=\"#text-path-1\" \
                 startOffset=\"50\"><tspan dy=\"{dy}\">{line}</tspan></textPath></text>\n"
            )
        };
        let halo = "fill=\"none\" stroke=\"#ffffff\" stroke-width=\"2\" stroke-linejoin=\"round\"";
        let fill = "fill=\"#000000\"";
        assert_eq!(
            body(&text_scene([t.clone()]), 100, 60),
            format!(
                "<defs>\n<path id=\"text-path-1\" d=\"M10 50C10 10 90 10 90 50\"/>\n</defs>\n\
                 <g>\n{}{}{}{}</g>\n</svg>\n",
                text(halo, "Mediterranean", "-2"),
                text(halo, "Sea", &second),
                text(fill, "Mediterranean", "-2"),
                text(fill, "Sea", &second),
            )
        );

        // One line on the path, no halo and no offset: one `<text>`.
        let single = TextItem {
            text: "Sea".into(),
            origin: [50.0, 0.0],
            halo: None,
            ..t
        };
        let svg = body(&text_scene([single]), 100, 60);
        assert!(
            svg.contains(" startOffset=\"50\">Sea</textPath></text>\n</svg>\n"),
            "{svg}"
        );
        assert!(!svg.contains("<g>"), "{svg}");
    }

    fn outlined(precision: usize, illustrator: bool) -> SvgOptions {
        SvgOptions {
            precision,
            illustrator,
            outline_text: true,
            ..Default::default()
        }
    }

    /// The SVG after the `<svg>` start tag, text outlined.
    fn outlined_body(dl: &DisplayList, width: u32, height: u32, opts: &SvgOptions) -> String {
        let svg = write_svg(dl, width, height, None, opts).unwrap().svg;
        let start = format!("viewBox=\"0 0 {width} {height}\">\n");
        svg.split_once(&start).unwrap().1.to_string()
    }

    /// Every coordinate pair in the `d` attributes of `svg`'s paths.
    fn path_points(svg: &str) -> Vec<[f64; 2]> {
        let mut points = Vec::new();
        for d in svg.split(" d=\"").skip(1) {
            let d = &d[..d.find('"').unwrap()];
            let numbers: Vec<f64> = d
                .split(|c: char| c.is_ascii_alphabetic() || c == ' ')
                .filter(|n| !n.is_empty())
                .map(|n| n.parse().unwrap())
                .collect();
            points.extend(numbers.chunks_exact(2).map(|p| [p[0], p[1]]));
        }
        points
    }

    #[test]
    fn outlined_text_is_paths_grouped_per_item() {
        // A second item with characters the default face lacks, which the
        // shaper sets in a fallback font: a run per font.
        let mixed = TextItem::new("Sea 日本", [10.0, 40.0], 12.0, Color::BLACK);
        let dl = text_scene([label(), mixed.clone()]);
        let svg = outlined_body(&dl, 64, 64, &outlined(2, false));
        assert!(!svg.contains("<text"), "{svg}");
        assert!(!svg.contains("<defs>"), "{svg}");
        assert_eq!(svg.matches(" data-text=").count(), 2, "{svg}");

        // The label: its halo paths, then its fill paths, the same outlines
        // in the same order, one per run (per line here, at least).
        let runs = text::glyph_paths(&label());
        assert!(runs.len() >= 2, "a run per line, got {}", runs.len());
        let outlines: Vec<String> = runs
            .iter()
            .map(|p| path_data(&display_path(p), 3))
            .collect();
        let mut expected =
            String::from("<g data-id=\"3\" data-text=\"Lake &lt;Geneva&gt;&#10;&amp; co\">\n");
        for paint in [
            " fill=\"none\" stroke=\"#ffffff\" stroke-width=\"3\" stroke-linejoin=\"round\"",
            " fill=\"#000000\"",
        ] {
            for d in &outlines {
                expected.push_str(&format!("<path d=\"{d}\"{paint}/>\n"));
            }
        }
        expected.push_str("</g>\n");
        assert!(svg.starts_with(&expected), "{svg}\nexpected\n{expected}");

        // The mixed item: no halo, a fill path per font.
        let fonts: HashSet<String> = (text::shape(&mixed).iter())
            .map(|r| r.font.typeface().family_name())
            .collect();
        let rest = &svg[expected.len()..];
        assert!(rest.starts_with("<g data-text=\"Sea 日本\">\n"), "{rest}");
        assert_eq!(
            rest.matches("<path").count(),
            fonts.len(),
            "{fonts:?}\n{rest}"
        );
        assert!(!rest.contains("stroke"), "{rest}");

        // The outlines are where the PNG's glyphs are: inside their quads.
        let quads = text_quads(&label());
        let (min, max) = quads.iter().flatten().fold(
            ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
            |(lo, hi), p| {
                (
                    [lo[0].min(p[0]), lo[1].min(p[1])],
                    [hi[0].max(p[0]), hi[1].max(p[1])],
                )
            },
        );
        let label_svg = &svg[..expected.len()];
        for [x, y] in path_points(label_svg) {
            // Glyphs may overhang their advance a little (italics).
            let inside =
                |v: f64, lo: f32, hi: f32| v >= f64::from(lo) - 2.0 && v <= f64::from(hi) + 2.0;
            assert!(
                inside(x, min[0], max[0]) && inside(y, min[1], max[1]),
                "({x}, {y})"
            );
        }
    }

    #[test]
    fn outlined_text_on_a_path_follows_it() {
        let (c, r) = ([160.0_f32, 170.0_f32], 120.0_f32);
        let t = crate::raster::samples::sea_on_arc(c, r);
        let svg = outlined_body(&text_scene([t]), 320, 200, &outlined(2, false));
        assert!(
            !svg.contains("<text") && !svg.contains("<textPath"),
            "{svg}"
        );
        let fill = svg
            .split("<path")
            .filter(|p| p.contains("fill=\"#000000\""))
            .collect::<String>();
        let points = path_points(&fill);
        assert!(points.len() > 50, "{svg}");
        // Every outline point is between the descent inside the arc and the
        // ascent outside it, at 24 px.
        for [x, y] in &points {
            let d = (x - f64::from(c[0])).hypot(y - f64::from(c[1]));
            assert!(
                d > f64::from(r) - 9.0 && d < f64::from(r) + 26.0,
                "({x}, {y}) is {d} from the centre"
            );
        }
        // The glyphs bend round the arc: on both sides of the top, and
        // going down towards both ends.
        let (xs, ys): (Vec<f64>, Vec<f64>) = points.iter().map(|p| (p[0], p[1])).unzip();
        let lo = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(
            lo(&xs) < 80.0 && hi(&xs) > 240.0,
            "{}..{}",
            lo(&xs),
            hi(&xs)
        );
        assert!(hi(&ys) - lo(&ys) > 50.0, "{}..{}", lo(&ys), hi(&ys));
    }

    /// The Illustrator profile names each label's group after its text,
    /// unique among the document's ids.
    #[test]
    fn outlined_labels_are_named_in_the_illustrator_profile() {
        let sea = || TextItem::new("Sea", [4.0, 20.0], 12.0, Color::BLACK);
        let mut labels = Group::named("labels");
        labels.push(Item::Text(sea()));
        labels.push(Item::Text(TextItem::new(
            "Lake Geneva",
            [4.0, 40.0],
            12.0,
            Color::BLACK,
        )));
        labels.push(Item::Text(sea()));
        let mut root = Group::default();
        root.push(Item::Group(labels));
        let dl = DisplayList {
            root,
            ..Default::default()
        };
        let svg = outlined_body(&dl, 64, 64, &outlined(2, true));
        let groups: Vec<&str> = svg.lines().filter(|l| l.starts_with("<g")).collect();
        assert_eq!(
            groups,
            [
                "<g id=\"labels\">",
                "<g id=\"Sea\" data-text=\"Sea\">",
                "<g id=\"Lake_Geneva\" data-text=\"Lake Geneva\">",
                "<g id=\"Sea-2\" data-text=\"Sea\">",
            ]
        );
        // Without the profile: no ids.
        let svg = outlined_body(&dl, 64, 64, &outlined(2, false));
        assert!(svg.contains("<g data-text=\"Sea\">\n"), "{svg}");
        assert!(!svg.contains(" id="), "{svg}");
    }

    /// Glyph outlines keep three decimals at any coarser precision, as
    /// stroke widths do: at 0 decimals a 6 px glyph would be a few whole
    /// points.
    #[test]
    fn outlined_text_keeps_three_decimals() {
        let t = TextItem::new("Sea", [4.25, 20.0], 6.0, Color::BLACK);
        let dl = text_scene([t]);
        let decimals = |precision| {
            let svg = outlined_body(&dl, 64, 32, &outlined(precision, false));
            let d = svg.split(" d=\"").nth(1).unwrap();
            let d = &d[..d.find('"').unwrap()];
            d.split(|c: char| c.is_ascii_alphabetic() || c == ' ')
                .map(|n| n.split_once('.').map_or(0, |(_, f)| f.len()))
                .max()
                .unwrap()
        };
        assert_eq!(decimals(0), 3);
        assert_eq!(decimals(2), 3);
        assert_eq!(decimals(5), 5);
    }

    /// A conic, which glyph outlines may hold and SVG cannot, becomes quads
    /// that stay on it.
    #[test]
    fn conics_become_quads() {
        let mut builder = skia_safe::PathBuilder::new();
        builder.move_to((0.0, 0.0));
        builder.conic_to((10.0, 0.0), (10.0, 10.0), std::f32::consts::FRAC_1_SQRT_2);
        builder.close();
        let path = display_path(&builder.detach());
        let quads = path
            .commands
            .iter()
            .filter(|c| matches!(c, PathCmd::QuadTo(..)))
            .count();
        assert_eq!(quads, 4, "{:?}", path.commands);
        assert!(matches!(
            path.commands.first(),
            Some(PathCmd::MoveTo([0.0, 0.0]))
        ));
        assert!(matches!(path.commands.last(), Some(PathCmd::Close)));
        // Every end point lies on the quarter circle round (0, 10).
        for cmd in &path.commands {
            if let PathCmd::QuadTo(_, p) = cmd {
                let d = p[0].hypot(p[1] - 10.0);
                assert!((d - 10.0).abs() < 1e-3, "{p:?}");
            }
        }
    }

    /// `Group::transform` (#840) means the same in both backends: a group
    /// turned 30°, scaled 2 × 1 and moved, with a clip in its own space and
    /// a stroke that scales with it, drawn by the raster backend and, as
    /// SVG `matrix()`, by resvg. An untransformed group writes no attribute.
    #[test]
    fn group_transforms_draw_alike_in_the_raster_and_svg_backends() {
        let (c, s) = (30f32.to_radians().cos(), 30f32.to_radians().sin());
        let mut g = Group {
            transform: [2.0 * c, 2.0 * s, -s, c, 20.0, 6.0],
            clip: Some(Path::polygon(&[
                [0.0, 0.0],
                [12.0, 0.0],
                [12.0, 9.0],
                [0.0, 9.0],
            ])),
            ..Group::named("turned")
        };
        let mut stroke = Stroke::new(Color::BLACK, 1.5);
        stroke.join = LineJoin::Miter;
        g.push(Item::Path(PathItem {
            path: Path::polygon(&[[2.0, 2.0], [14.0, 2.0], [14.0, 7.0], [2.0, 7.0]]),
            fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
            stroke: Some(stroke),
            feature: None,
        }));
        let mut dl = DisplayList::default();
        dl.root.push(Item::Group(g));
        let (w, h) = (48, 40);
        let doc = write_svg(&dl, w, h, Some(Color::WHITE), &SvgOptions::default()).unwrap();
        assert!(
            doc.svg
                .contains("transform=\"matrix(1.732051 1 -0.5 0.866025 20 6)\""),
            "{}",
            doc.svg
        );
        let skia = crate::raster::render_rgba(&dl, w, h, Some(Color::WHITE)).unwrap();
        let other = resvg_rgba(&doc.svg, w, h, Color::WHITE, false);
        let score = carto_testkit::golden::dssim(&skia, &other, w, h);
        assert!(score < carto_testkit::golden::THRESHOLD, "DSSIM {score}");
        // The transform moved the drawing: the untransformed one differs.
        let mut plain = dl.clone();
        let Item::Group(g) = &mut plain.root.items[0] else {
            unreachable!()
        };
        g.transform = carto_core::display_list::IDENTITY_TRANSFORM;
        let unmoved = crate::raster::render_rgba(&plain, w, h, Some(Color::WHITE)).unwrap();
        assert!(carto_testkit::golden::dssim(&skia, &unmoved, w, h) > 0.1);
        let plain_svg = write_svg(&plain, w, h, Some(Color::WHITE), &SvgOptions::default())
            .unwrap()
            .svg;
        assert!(!plain_svg.contains("transform="), "{plain_svg}");
    }

    /// `svg` drawn by resvg over `background`, as unpremultiplied RGBA.
    fn resvg_rgba(svg: &str, width: u32, height: u32, background: Color, fonts: bool) -> Vec<u8> {
        use resvg::{tiny_skia, usvg};
        let mut options = usvg::Options::default();
        if fonts {
            options.fontdb_mut().load_system_fonts();
        }
        let tree = usvg::Tree::from_str(svg, &options).expect("resvg parses the SVG");
        let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(
            background.r,
            background.g,
            background.b,
            background.a,
        ));
        resvg::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
        pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect()
    }

    use super::sheet;

    /// The sheet with only the text items `keep` keeps.
    fn sheet_where(keep: impl Fn(&TextItem) -> bool) -> DisplayList {
        let mut dl = sheet::sheet();
        dl.root
            .items
            .retain(|item| !matches!(item, Item::Text(t) if !keep(t)));
        dl
    }

    /// DSSIM between `png` drawn by the raster backend and `svg` written as
    /// SVG with `opts` and drawn by resvg (with the system fonts when
    /// `fonts`), both the sheet's size over its background. Over
    /// `threshold`, both renderings and the SVG are left in the diff
    /// directory.
    fn resvg_score(
        png: &DisplayList,
        svg: &DisplayList,
        opts: &SvgOptions,
        fonts: bool,
        threshold: f64,
    ) -> f64 {
        let (w, h) = (sheet::WIDTH, sheet::HEIGHT);
        let skia = crate::raster::render_rgba(png, w, h, Some(sheet::SEA)).unwrap();
        let svg = write_svg(svg, w, h, None, opts).unwrap().svg;
        let resvg = resvg_rgba(&svg, w, h, sheet::SEA, fonts);
        let score = carto_testkit::golden::dssim(&skia, &resvg, w, h);
        if score > threshold {
            let dir = carto_testkit::diff_dir();
            let name = if opts.outline_text {
                "outlined"
            } else {
                "text"
            };
            let _ = std::fs::create_dir_all(&dir);
            let png = |kind: &str, rgba: &[u8]| {
                let path = dir.join(format!("svg-sheet-{name}.{kind}.png"));
                let _ = carto_testkit::golden::write_png(&path, rgba, w, h);
            };
            png("skia", &skia);
            png("resvg", &resvg);
            let _ = std::fs::write(dir.join(format!("svg-sheet-{name}.svg")), &svg);
        }
        score
    }

    /// The largest DSSIM between resvg's rendering of the outlined sheet and
    /// the raster backend's PNG. The golden [`THRESHOLD`] holds everywhere
    /// but at the 30 px curved italic: the raster backend draws glyphs from
    /// CoreText's masks, whose stems are a little heavier than the same
    /// outline filled with plain anti-aliasing (0.026 there, under 0.02
    /// elsewhere, on macOS 27). A missing label scores 0.30 (checked
    /// below).
    ///
    /// [`THRESHOLD`]: carto_testkit::golden::THRESHOLD
    const OUTLINED_THRESHOLD: f64 = 0.035;

    /// Outlined text needs no fonts to render, so a second renderer that
    /// has none draws the label sheet as the raster backend does: the
    /// glyphs, the halos, text on a path, two lines, alignment, tracking,
    /// features and axes all survive the trip.
    #[test]
    fn outlined_text_renders_like_the_png_in_resvg() {
        let opts = outlined(2, false);
        let full = sheet::sheet();
        let score = resvg_score(&full, &full, &opts, false, OUTLINED_THRESHOLD);
        assert!(
            score <= OUTLINED_THRESHOLD,
            "DSSIM {score} over {OUTLINED_THRESHOLD}"
        );
        // The threshold still sees a small label go missing.
        let without = sheet_where(|t| t.text != "Lake\nGeneva");
        let missing = resvg_score(&full, &without, &opts, false, f64::INFINITY);
        assert!(missing > 2.0 * OUTLINED_THRESHOLD, "DSSIM {missing}");
    }

    /// The largest DSSIM between resvg's rendering of straight `<text>` and
    /// the raster backend's. resvg shapes and rasterises with its own
    /// engine, but on a straight baseline it lands the glyphs where Skia
    /// does: 0.018 on the sheet (macOS 27), a missing label 0.30.
    const TEXT_THRESHOLD: f64 = 0.03;

    /// The same for text on a path, much looser: resvg places the glyphs of
    /// a `<textPath>` by its own measure, a few pixels along the path from
    /// Skia's on the curved label (0.33 on macOS 27), and applies no
    /// `font-feature-settings` (the river label is not in small caps). It
    /// catches a label missing (0.47) or off its path, not a few pixels.
    const PATH_TEXT_THRESHOLD: f64 = 0.4;

    #[test]
    fn text_renders_like_the_png_in_resvg() {
        let missing: Vec<&str> = (sheet::FAMILIES.iter().copied())
            .filter(|family| {
                let mut t = TextItem::new("Sea", [0.0, 0.0], 12.0, Color::BLACK);
                t.font.family = Some((*family).into());
                text::family(&t).as_deref() != Some(*family)
            })
            .collect();
        if !missing.is_empty() {
            eprintln!("skipped: {missing:?} not installed");
            return;
        }
        let opts = SvgOptions::default();
        let straight = sheet_where(|t| t.path.is_none());
        let score = resvg_score(&straight, &straight, &opts, true, TEXT_THRESHOLD);
        assert!(
            score <= TEXT_THRESHOLD,
            "straight text: DSSIM {score} over {TEXT_THRESHOLD}"
        );
        let without = sheet_where(|t| t.path.is_none() && t.text != "Lake\nGeneva");
        let missing = resvg_score(&straight, &without, &opts, true, f64::INFINITY);
        assert!(missing > 2.0 * TEXT_THRESHOLD, "DSSIM {missing}");

        let on_path = sheet_where(|t| t.path.is_some());
        let score = resvg_score(&on_path, &on_path, &opts, true, PATH_TEXT_THRESHOLD);
        assert!(
            score <= PATH_TEXT_THRESHOLD,
            "text on a path: DSSIM {score} over {PATH_TEXT_THRESHOLD}"
        );
        let without = sheet_where(|t| t.path.is_some() && !t.text.starts_with("Mediterranean"));
        let missing = resvg_score(&on_path, &without, &opts, true, f64::INFINITY);
        assert!(missing > PATH_TEXT_THRESHOLD, "DSSIM {missing}");
    }

    #[test]
    fn numbers_are_trimmed() {
        assert_eq!(fmt_num(1.5, 2), "1.5");
        assert_eq!(fmt_num(2.0, 2), "2");
        assert_eq!(fmt_num(-0.001, 2), "0");
        assert_eq!(fmt_num(-1.006, 2), "-1.01");
        assert_eq!(fmt_num(100.0, 0), "100");
        assert_eq!(fmt_num(f64::NAN, 2), "0");
    }

    #[test]
    fn escapes_markup_and_control_characters() {
        assert_eq!(
            escape("a<b>&\"c\"\u{1}\n"),
            "a&lt;b&gt;&amp;&quot;c&quot;\n"
        );
    }
}

#[cfg(test)]
mod bounded_export_tests {
    use super::*;
    use crate::export_admission::ExportSceneAdmission;
    use carto_core::display_list::{ImageData, Pattern, PatternOrigin};
    use std::sync::Arc;
    #[test]
    fn linked_pattern_write_failure_refuses_export_instead_of_falling_back_to_solid() {
        let control = carto_terrain::TerrainReadControl::new(256 << 20).unwrap();
        let _retained = control.reserve_bytes(128 << 20).unwrap();
        let admission = Arc::new(ExportSceneAdmission::new(control.clone(), 64 << 20));
        let mut dl = DisplayList::default();
        dl.root.push(Item::Path(PathItem {
            path: Path::polygon(&[[0., 0.], [10., 0.], [10., 10.], [0., 10.]]),
            fill: Some(Paint {
                tagged: None,
                overprint: false,
                color: Color::WHITE,
                gradient: None,
                pattern: Some(Pattern {
                    image: Arc::new(ImageData {
                        width: 1,
                        height: 1,
                        rgba: vec![255, 0, 0, 255].into(),
                    }),
                    scale: 1.,
                    origin: PatternOrigin::Page,
                }),
            }),
            stroke: None,
            feature: None,
        }));
        let options = SvgOptions {
            images: SvgImages::Link {
                prefix: "tile-".into(),
            },
            ..Default::default()
        };
        let mut body = Vec::new();
        let mut called = false;
        let error = write_svg_stream_header(
            &dl,
            [10., 10.],
            None,
            &options,
            SvgStream {
                body: &mut body,
                image: &mut |_| {
                    called = true;
                    Err(RenderError::Build(
                        "injected companion write failure".into(),
                    ))
                },
                terrain: &mut |_, _| Ok(()),
                check: &mut || Ok(()),
                admission,
                control: control.clone(),
            },
        )
        .unwrap_err();
        assert!(called);
        assert!(
            error
                .to_string()
                .contains("injected companion write failure")
        );
        assert_eq!(
            control.used_bytes(),
            128 << 20,
            "failed encode released all temporary leases"
        );
    }
    #[test]
    fn streamed_image_scratch_is_released_after_each_flushed_fragment() {
        let control = carto_terrain::TerrainReadControl::new(16 << 20).unwrap();
        let admission = Arc::new(ExportSceneAdmission::new(control.clone(), 1 << 20));
        let mut dl = DisplayList::default();
        dl.root.push(Item::Group(Group {
            id: Some("terrain".into()),
            ..Default::default()
        }));
        let mut body = Vec::new();
        let mut baseline = None;
        let options = SvgOptions::default();
        write_svg_stream_header(
            &dl,
            [4., 4.],
            None,
            &options,
            SvgStream {
                body: &mut body,
                image: &mut |_| Ok(()),
                terrain: &mut |group, emit| {
                    if group.id.as_deref() == Some("terrain") {
                        for _ in 0..20 {
                            let used = control.used_bytes();
                            if let Some(base) = baseline {
                                assert_eq!(used, base);
                            } else {
                                baseline = Some(used);
                            }
                            emit(&Item::Image(ImageItem {
                                width: 4,
                                height: 4,
                                rgba: vec![128; 64].into(),
                                dest: [0., 0., 4., 4.],
                            }))?;
                            assert_eq!(
                                control.used_bytes(),
                                used,
                                "fragment encoding buffer lease survives until flush then releases"
                            );
                        }
                    }
                    Ok(())
                },
                check: &mut || Ok(()),
                admission,
                control: control.clone(),
            },
        )
        .unwrap();
        assert_eq!(control.used_bytes(), 0);
    }
}

#[cfg(test)]
#[path = "svg/knockout_tests.rs"]
mod knockout_tests;
