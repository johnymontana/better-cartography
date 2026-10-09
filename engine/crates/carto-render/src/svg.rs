//! SVG writer: display list → structured SVG.
//!
//! Skia's SVG canvas is not used because its output is flat (ADR 0002). This
//! writer keeps the display list's structure: one `<g>` per group (one per
//! layer) with its id and name, a `data-id` on every feature's path, real
//! `<text>`, and images embedded as PNG or linked. The output is
//! deterministic: the same display list and options give the same bytes.
//!
//! Coordinates are scene units (points, y down) and are written as they are;
//! the `viewBox` spans the page and the unit option only changes the page size
//! the `width` and `height` attributes report.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use base64::Engine as _;
use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Group, ImageItem, Item, LineCap, LineJoin, Path, PathCmd,
    PathItem, Stroke, TextAlign, TextItem,
};
use carto_core::style::Color;
use skia_safe::EncodedImageFormat;

use crate::RenderError;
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
    if opts.precision > SvgOptions::MAX_PRECISION {
        return Err(RenderError::SvgPrecision(opts.precision));
    }
    let mut w = Writer {
        opts,
        body: String::new(),
        defs: String::new(),
        ids: HashSet::new(),
        group_ids: HashMap::new(),
        clips: 0,
        text_paths: 0,
        linked_images: Vec::new(),
    };
    let (page_w, page_h) = (f64::from(width), f64::from(height));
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
    let plain = root.id.is_none()
        && root.opacity >= 1.0
        && root.blend == BlendMode::Normal
        && root.clip.is_none();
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
    if plain {
        for item in &root.items {
            w.item(item, None)?;
        }
    } else {
        w.group(root, None)?;
    }

    let (size_w, size_h, unit) = match opts.unit {
        SvgUnit::Px => (page_w, page_h, "px"),
        SvgUnit::Pt => (page_w, page_h, "pt"),
        SvgUnit::Mm => (page_w * 25.4 / 72.0, page_h * 25.4 / 72.0, "mm"),
    };
    // The page size keeps three decimals even at a coarse precision so that
    // its aspect matches the viewBox.
    let size_precision = opts.precision.max(3);
    let mut svg = String::with_capacity(w.body.len() + w.defs.len() + 512);
    svg.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" \
         xmlns:xlink=\"http://www.w3.org/1999/xlink\" version=\"1.1\" \
         width=\"{}{unit}\" height=\"{}{unit}\" viewBox=\"0 0 {} {}\">",
        fmt_num(size_w, size_precision),
        fmt_num(size_h, size_precision),
        w.num(page_w),
        w.num(page_h),
    );
    if !w.defs.is_empty() {
        svg.push_str("<defs>\n");
        svg.push_str(&w.defs);
        svg.push_str("</defs>\n");
    }
    svg.push_str(&w.body);
    svg.push_str("</svg>\n");
    Ok(SvgDocument {
        svg,
        linked_images: w.linked_images,
    })
}

struct Writer<'a> {
    opts: &'a SvgOptions,
    body: String,
    /// `<defs>` content (clip paths, text paths), written before the body.
    defs: String,
    /// Every `id` taken so far; they must be unique in the document.
    ids: HashSet<String>,
    /// The id of each group that has one, by address, from
    /// [`Writer::reserve_group_ids`].
    group_ids: HashMap<*const Group, String>,
    clips: usize,
    text_paths: usize,
    linked_images: Vec<LinkedImage>,
}

impl Writer<'_> {
    fn num(&self, v: f64) -> String {
        fmt_num(v, self.opts.precision)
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
        match item {
            Item::Group(g) => self.group(g, scope)?,
            Item::Path(p) => self.path(p, scope),
            Item::Text(t) => self.text(t),
            Item::Image(i) => self.image(i)?,
        }
        Ok(())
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
        for item in &g.items {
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
        for item in &g.items {
            if let Item::Group(child) = item {
                self.reserve_inner_group_ids(child, enclosing);
            }
        }
    }

    fn group(&mut self, g: &Group, scope: Option<&str>) -> Result<(), RenderError> {
        let id = self.group_ids.get(&std::ptr::from_ref(g)).cloned();
        let clip = g.clip.as_ref().map(|clip| self.clip_path(clip));

        self.body.push_str("<g");
        if let Some(id) = &id {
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
        if let Some(clip) = clip {
            attr(&mut self.body, "clip-path", &format!("url(#{clip})"));
        }
        // Kept in the Illustrator profile too: if Illustrator ignores it the
        // attribute costs nothing, and dropping it would turn a multiply
        // hillshade into a normal one wherever Illustrator does read it.
        if let Some(mode) = css_blend(g.blend) {
            attr(&mut self.body, "style", &format!("mix-blend-mode:{mode}"));
        }
        self.body.push_str(">\n");
        // Features are named after their layer, not after a symbol level or
        // another group inside it, whose id may change with other layers.
        let scope = g.id.as_ref().and(id.as_deref()).or(scope);
        for item in &g.items {
            self.item(item, scope)?;
        }
        self.body.push_str("</g>\n");
        Ok(())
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

    fn path(&mut self, p: &PathItem, scope: Option<&str>) {
        // A stroke without width draws nothing in the raster backend either
        // (not a hairline, which SVG cannot express).
        let stroke = p.stroke.as_ref().filter(|s| s.is_drawn());
        // Nothing to draw, as in the raster backend.
        if p.path.is_empty() || (p.fill.is_none() && stroke.is_none()) {
            return;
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
        let out = &mut self.body;
        out.push_str("<path");
        if let Some(id) = &id {
            attr(out, "id", id);
        }
        attr(out, "d", &d);
        if p.path.fill_rule == FillRule::EvenOdd {
            attr(out, "fill-rule", "evenodd");
        }
        match &p.fill {
            Some(fill) => paint_attrs(out, "fill", fill.color),
            None => attr(out, "fill", "none"),
        }
        if let Some(stroke) = stroke {
            stroke_attrs(out, stroke, style_precision);
        }
        if let Some(f) = &p.feature {
            attr(out, "data-id", &f.feature_id.to_string());
        }
        out.push_str("/>\n");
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
    /// TODO(#100): the outlined-text option, glyph paths from the same shaped
    /// runs instead of `<text>`.
    fn text(&mut self, t: &TextItem) {
        let lines: Vec<text::Line> = text::lines(t)
            .into_iter()
            .filter(|line| !line.text.is_empty())
            .collect();
        if lines.is_empty() || (t.path.is_some() && text::text_blob(t).is_none()) {
            return;
        }
        // Each `<text>` to write: its position attributes and content.
        let texts: Vec<(String, String)> = match &t.path {
            None => vec![self.straight_text(t, &lines)],
            Some(path) => self.text_on_path(t, path, &lines),
        };
        let font = self.font_attrs(t);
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

        let grouped = paints.len() * texts.len() > 1;
        let out = &mut self.body;
        if grouped {
            out.push_str("<g>\n");
        }
        for paint in &paints {
            for (position, content) in &texts {
                out.push_str("<text");
                attr(out, "xml:space", "preserve");
                out.push_str(position);
                out.push_str(&font);
                out.push_str(paint);
                out.push('>');
                out.push_str(content);
                out.push_str("</text>\n");
            }
        }
        if grouped {
            out.push_str("</g>\n");
        }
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

    fn image(&mut self, i: &ImageItem) -> Result<(), RenderError> {
        // Skipped, as in the raster backend, when the pixels do not form an image.
        let Some(image) = sk_image(i) else {
            return Ok(());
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
                let path = format!("{prefix}{}.png", self.linked_images.len() + 1);
                let href = percent_encode(&path);
                self.linked_images.push(LinkedImage { path, png });
                href
            }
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

fn stroke_attrs(out: &mut String, stroke: &Stroke, precision: usize) {
    paint_attrs(out, "stroke", stroke.paint.color);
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
            rgba: Arc::new(PIXELS.to_vec()),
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
            <g>\n\
            <text {font} fill=\"none\" stroke=\"#ffffff\" stroke-width=\"3\" \
            stroke-linejoin=\"round\">{lines}</text>\n\
            <text {font} fill=\"#000000\">{lines}</text>\n\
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
