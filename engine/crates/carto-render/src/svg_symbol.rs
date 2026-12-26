//! SVG files from a package's assets, as marker symbols (#207).
//!
//! [`SvgSymbol::parse`] reads an SVG with `usvg`, which resolves its
//! transforms, `<use>`s, CSS and units, and turns `<text>` into glyph
//! outlines, and keeps the result as plain paths with solid fills and
//! strokes in a unit box (the SVG's canvas, its longer side 1). A scene
//! places those paths per marker ([`SvgSymbol::place`]) and pushes them as
//! ordinary path items, so every backend and the SVG export draw them as
//! vectors (ADR 0002).
//!
//! What a marker cannot be is simplified, with a warning: a gradient or a
//! pattern is drawn in its average colour, an embedded image as a
//! rectangle in its average colour; filters, clip paths and masks are
//! left out.
//!
//! Parsed symbols are kept per asset name and content hash in one cache
//! for the process ([`symbol_for`]), which the canvas's render thread and
//! the scenes exports build share, so a symbol is parsed once however many
//! layers and scenes draw it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use carto_core::Asset;
use carto_core::Color;
use carto_core::display_list::{FillRule, LineCap, LineJoin, Path, PathCmd};
use usvg::tiny_skia_path::{PathSegment, Point, Transform};

/// An SVG that could not be read: usvg's message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SvgSymbolError(pub String);

/// One path of a symbol, in the symbol's unit box.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolPath {
    /// The outline, with its fill rule.
    pub path: Path,
    /// The fill colour, its opacity in the alpha; `None` for no fill.
    pub fill: Option<Color>,
    pub stroke: Option<SymbolStroke>,
}

/// A symbol path's outline, in the symbol's units.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolStroke {
    pub color: Color,
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub dash: Option<Vec<f32>>,
}

/// An SVG as marker paths. The paths are in a box `width` × `height` with
/// the longer side 1, the SVG's canvas (its `viewBox`, or its width and
/// height), y down; the symbol's centre is that box's centre.
#[derive(Debug, Clone, PartialEq)]
pub struct SvgSymbol {
    pub paths: Vec<SymbolPath>,
    pub width: f32,
    pub height: f32,
    /// The source viewBox's longer side in points (canvas size when absent), for tiles.
    pub native_size: f32,
    /// What was simplified to draw the SVG as paths, one line each.
    pub warnings: Vec<String>,
}

/// What [`SvgSymbol::parse`] met that a marker draws simplified.
#[derive(Default)]
struct Simplified {
    gradients: bool,
    patterns: bool,
    images: bool,
    effects: bool,
}

impl SvgSymbol {
    /// The width over the height of the SVG's canvas.
    pub fn aspect(&self) -> f32 {
        self.width / self.height
    }

    /// Parse `bytes` (SVG, or gzipped SVGZ). Fails with usvg's message when
    /// it is no SVG usvg can read; an SVG that draws nothing is a symbol
    /// without paths.
    pub fn parse(bytes: &[u8]) -> Result<SvgSymbol, SvgSymbolError> {
        let options = usvg::Options {
            fontdb: if needs_fonts(bytes) {
                system_fonts()
            } else {
                Arc::new(usvg::fontdb::Database::new())
            },
            // Embedded images only: an asset never reads other files.
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_string: Box::new(|_, _| None),
                ..Default::default()
            },
            ..Default::default()
        };
        let tree =
            usvg::Tree::from_data(bytes, &options).map_err(|e| SvgSymbolError(e.to_string()))?;
        let size = tree.size();
        let longer = size.width().max(size.height());
        // A pattern's scale is in source viewBox points, independent of the
        // display width/height a reusable SVG symbol advertises.
        let native_size = std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| {
                let doc = usvg::roxmltree::Document::parse(text).ok()?;
                let view_box = doc.root_element().attribute("viewBox")?;
                let values = view_box
                    .split(|c: char| c.is_ascii_whitespace() || c == ',')
                    .filter(|s| !s.is_empty())
                    .map(str::parse::<f32>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                let [_, _, w, h] = values.as_slice() else {
                    return None;
                };
                (w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0).then_some(w.max(*h))
            })
            .unwrap_or(longer);
        let mut symbol = SvgSymbol {
            paths: Vec::new(),
            native_size,
            width: size.width() / longer,
            height: size.height() / longer,
            warnings: Vec::new(),
        };
        let unit = Transform::from_scale(1.0 / longer, 1.0 / longer);
        let mut simplified = Simplified::default();
        symbol.add_group(tree.root(), unit, 1.0, &mut simplified);
        let Simplified {
            gradients,
            patterns,
            images,
            effects,
        } = simplified;
        let mut note = |yes: bool, what: &str| {
            if yes {
                symbol.warnings.push(what.to_string());
            }
        };
        note(gradients, "its gradients are drawn in their average colour");
        note(patterns, "its patterns are drawn in their average colour");
        note(
            images,
            "its images are drawn as rectangles in their average colour",
        );
        note(effects, "its filters, clip paths and masks are left out");
        Ok(symbol)
    }

    fn add_group(
        &mut self,
        group: &usvg::Group,
        unit: Transform,
        opacity: f32,
        simplified: &mut Simplified,
    ) {
        if !group.filters().is_empty() || group.clip_path().is_some() || group.mask().is_some() {
            simplified.effects = true;
        }
        let opacity = opacity * group.opacity().get();
        for node in group.children() {
            match node {
                usvg::Node::Group(g) => self.add_group(g, unit, opacity, simplified),
                usvg::Node::Path(p) => self.add_path(p, unit, opacity, simplified),
                usvg::Node::Text(t) => self.add_group(t.flattened(), unit, opacity, simplified),
                usvg::Node::Image(image) => self.add_image(image, unit, opacity, simplified),
            }
        }
    }

    fn add_path(
        &mut self,
        p: &usvg::Path,
        unit: Transform,
        opacity: f32,
        simplified: &mut Simplified,
    ) {
        if !p.is_visible() {
            return;
        }
        let transform = p.abs_transform().post_concat(unit);
        let Some(mut path) = convert_path(p.data(), transform) else {
            return;
        };
        let fill = p.fill().and_then(|f| {
            path.fill_rule = match f.rule() {
                usvg::FillRule::NonZero => FillRule::NonZero,
                usvg::FillRule::EvenOdd => FillRule::EvenOdd,
            };
            paint_color(f.paint(), opacity * f.opacity().get(), simplified)
        });
        let scale = transform_scale(&transform);
        let stroke = p.stroke().and_then(|s| {
            let color = paint_color(s.paint(), opacity * s.opacity().get(), simplified)?;
            Some(SymbolStroke {
                color,
                width: s.width().get() * scale,
                cap: match s.linecap() {
                    usvg::LineCap::Butt => LineCap::Butt,
                    usvg::LineCap::Round => LineCap::Round,
                    usvg::LineCap::Square => LineCap::Square,
                },
                join: match s.linejoin() {
                    usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => LineJoin::Miter,
                    usvg::LineJoin::Round => LineJoin::Round,
                    usvg::LineJoin::Bevel => LineJoin::Bevel,
                },
                dash: s.dasharray().map(|d| d.iter().map(|v| v * scale).collect()),
            })
        });
        if fill.is_none() && stroke.is_none() {
            return;
        }
        // A path item draws its fill, then its stroke: one stroked under its
        // fill is two items.
        if p.paint_order() == usvg::PaintOrder::StrokeAndFill && fill.is_some() && stroke.is_some()
        {
            self.paths.push(SymbolPath {
                path: path.clone(),
                fill: None,
                stroke,
            });
            self.paths.push(SymbolPath {
                path,
                fill,
                stroke: None,
            });
        } else {
            self.paths.push(SymbolPath { path, fill, stroke });
        }
    }

    fn add_image(
        &mut self,
        image: &usvg::Image,
        unit: Transform,
        opacity: f32,
        simplified: &mut Simplified,
    ) {
        if !image.is_visible() {
            return;
        }
        simplified.images = true;
        let Some(color) = image_color(image.kind(), opacity) else {
            return;
        };
        let rect = image.bounding_box();
        let t = image.abs_transform().post_concat(unit);
        let corners = [
            (rect.left(), rect.top()),
            (rect.right(), rect.top()),
            (rect.right(), rect.bottom()),
            (rect.left(), rect.bottom()),
        ]
        .map(|(x, y)| map(&t, x, y));
        self.paths.push(SymbolPath {
            path: Path::polygon(&corners),
            fill: Some(color),
            stroke: None,
        });
    }

    /// The symbol's paths as drawn for one marker: the unit box scaled so
    /// its longer side is `size`, turned `rotation_deg` clockwise about its
    /// centre, the centre at `at`. Each comes with its fill and stroke
    /// colour, `fill` and `stroke` replacing those it has (each keeping its
    /// path's opacity).
    pub fn place(
        &self,
        at: [f32; 2],
        size: f32,
        rotation_deg: f32,
        fill: Option<Color>,
        stroke: Option<Color>,
    ) -> impl Iterator<Item = PlacedPath> + '_ {
        let (sin, cos) = rotation_deg.to_radians().sin_cos();
        let (cx, cy) = (self.width / 2.0, self.height / 2.0);
        let place = move |[x, y]: [f32; 2]| {
            let (x, y) = ((x - cx) * size, (y - cy) * size);
            [at[0] + x * cos - y * sin, at[1] + x * sin + y * cos]
        };
        self.paths.iter().map(move |p| PlacedPath {
            path: Path {
                commands: p
                    .path
                    .commands
                    .iter()
                    .map(|c| match *c {
                        PathCmd::MoveTo(a) => PathCmd::MoveTo(place(a)),
                        PathCmd::LineTo(a) => PathCmd::LineTo(place(a)),
                        PathCmd::QuadTo(a, b) => PathCmd::QuadTo(place(a), place(b)),
                        PathCmd::CubicTo(a, b, c) => PathCmd::CubicTo(place(a), place(b), place(c)),
                        PathCmd::Close => PathCmd::Close,
                    })
                    .collect(),
                fill_rule: p.path.fill_rule,
            },
            fill: p.fill.map(|own| recolor(own, fill)),
            stroke: p.stroke.as_ref().map(|s| SymbolStroke {
                color: recolor(s.color, stroke),
                width: s.width * size,
                cap: s.cap,
                join: s.join,
                dash: s
                    .dash
                    .as_ref()
                    .map(|d| d.iter().map(|v| v * size).collect()),
            }),
        })
    }
}

/// One symbol path placed for a marker; see [`SvgSymbol::place`].
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedPath {
    pub path: Path,
    pub fill: Option<Color>,
    pub stroke: Option<SymbolStroke>,
}

/// `own`, or `with` at `own`'s opacity times its own.
fn recolor(own: Color, with: Option<Color>) -> Color {
    match with {
        None => own,
        Some(c) => Color {
            a: ((u16::from(c.a) * u16::from(own.a) + 127) / 255) as u8,
            ..c
        },
    }
}

/// Whether parsing `bytes` may need fonts: it has a `<text` element, or is
/// gzipped (and cannot be searched).
fn needs_fonts(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b]) || bytes.windows(5).any(|w| w == b"<text")
}

/// Shared local font catalogue for SVG markers and editable SVG import.
pub fn system_fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        })
        .clone()
}

fn map(t: &Transform, x: f32, y: f32) -> [f32; 2] {
    let mut p = Point::from_xy(x, y);
    t.map_point(&mut p);
    [p.x, p.y]
}

/// How much `t` scales lengths, on average over directions.
fn transform_scale(t: &Transform) -> f32 {
    (t.sx * t.sy - t.kx * t.ky).abs().sqrt()
}

fn convert_path(data: &usvg::tiny_skia_path::Path, t: Transform) -> Option<Path> {
    let mut path = Path::new();
    let m = |p: Point| map(&t, p.x, p.y);
    for segment in data.segments() {
        match segment {
            PathSegment::MoveTo(p) => path.move_to(m(p)),
            PathSegment::LineTo(p) => path.line_to(m(p)),
            PathSegment::QuadTo(c, p) => path.quad_to(m(c), m(p)),
            PathSegment::CubicTo(c1, c2, p) => path.cubic_to(m(c1), m(c2), m(p)),
            PathSegment::Close => path.close(),
        };
    }
    let finite = path.commands.iter().all(|c| match *c {
        PathCmd::MoveTo(a) | PathCmd::LineTo(a) => a.iter().all(|v| v.is_finite()),
        PathCmd::QuadTo(a, b) => [a, b].iter().flatten().all(|v| v.is_finite()),
        PathCmd::CubicTo(a, b, c) => [a, b, c].iter().flatten().all(|v| v.is_finite()),
        PathCmd::Close => true,
    });
    (finite && !path.is_empty()).then_some(path)
}

/// A colour as premultiplied RGBA sums with a weight, for averages.
#[derive(Default, Clone, Copy)]
struct Mean {
    rgba: [f64; 4],
    weight: f64,
}

impl Mean {
    fn add(&mut self, c: Color, weight: f64) {
        let a = f64::from(c.a) / 255.0;
        for (sum, v) in self.rgba.iter_mut().zip([c.r, c.g, c.b]) {
            *sum += f64::from(v) * a * weight;
        }
        self.rgba[3] += a * weight;
        self.weight += weight;
    }

    fn color(&self) -> Option<Color> {
        if self.weight <= 0.0 {
            return None;
        }
        let a = self.rgba[3] / self.weight;
        if a <= 0.0 {
            return Some(Color::rgba(0, 0, 0, 0));
        }
        let channel = |v: f64| (v / self.rgba[3]).round().clamp(0.0, 255.0) as u8;
        Some(Color::rgba(
            channel(self.rgba[0]),
            channel(self.rgba[1]),
            channel(self.rgba[2]),
            (a * 255.0).round().clamp(0.0, 255.0) as u8,
        ))
    }
}

fn usvg_color(c: usvg::Color, opacity: f32) -> Color {
    Color::rgba(
        c.red,
        c.green,
        c.blue,
        (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

/// `paint`'s colour at `opacity`: a gradient's or a pattern's average.
fn paint_color(paint: &usvg::Paint, opacity: f32, simplified: &mut Simplified) -> Option<Color> {
    let mean = match paint {
        usvg::Paint::Color(c) => return Some(usvg_color(*c, opacity)),
        usvg::Paint::LinearGradient(g) => {
            simplified.gradients = true;
            stops_mean(g.stops())
        }
        usvg::Paint::RadialGradient(g) => {
            simplified.gradients = true;
            stops_mean(g.stops())
        }
        usvg::Paint::Pattern(p) => {
            simplified.patterns = true;
            group_mean(p.root())
        }
    };
    let c = mean.color()?;
    Some(Color {
        a: (f32::from(c.a) * opacity.clamp(0.0, 1.0)).round() as u8,
        ..c
    })
}

/// The average colour along a gradient over 0..1, padded with its end
/// colours.
fn stops_mean(stops: &[usvg::Stop]) -> Mean {
    let mut mean = Mean::default();
    let at = |s: &usvg::Stop| (s.offset().get(), usvg_color(s.color(), s.opacity().get()));
    let points: Vec<(f32, Color)> = stops.iter().map(at).collect();
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return mean;
    };
    mean.add(first.1, f64::from(first.0.max(0.0)));
    for pair in points.windows(2) {
        let span = f64::from((pair[1].0 - pair[0].0).max(0.0));
        // A linear ramp between two stops averages to their mean.
        mean.add(pair[0].1, span / 2.0);
        mean.add(pair[1].1, span / 2.0);
    }
    mean.add(last.1, f64::from((1.0 - last.0).max(0.0)));
    if mean.weight <= 0.0 {
        mean.add(first.1, 1.0);
    }
    mean
}

/// The average fill colour of `group`'s paths, by their bounding boxes'
/// areas: what a pattern or an embedded SVG looks like from afar.
fn group_mean(group: &usvg::Group) -> Mean {
    let mut mean = Mean::default();
    let mut ignored = Simplified::default();
    walk_group(group, &mut |p: &usvg::Path| {
        let b = p.abs_bounding_box();
        let area = f64::from(b.width() * b.height()).max(1e-6);
        if let Some(c) = p
            .fill()
            .and_then(|f| paint_color(f.paint(), f.opacity().get(), &mut ignored))
        {
            mean.add(c, area);
        }
    });
    mean
}

fn walk_group(group: &usvg::Group, f: &mut dyn FnMut(&usvg::Path)) {
    for node in group.children() {
        match node {
            usvg::Node::Group(child) => walk_group(child, f),
            usvg::Node::Text(t) => walk_group(t.flattened(), f),
            usvg::Node::Path(p) if p.is_visible() => f(p),
            _ => {}
        }
    }
}

/// An embedded image's average colour at `opacity`: decoded by Skia for a
/// bitmap, from its paths for an SVG.
fn image_color(kind: &usvg::ImageKind, opacity: f32) -> Option<Color> {
    let mean = match kind {
        usvg::ImageKind::SVG(tree) => group_mean(tree.root()),
        usvg::ImageKind::PNG(data)
        | usvg::ImageKind::JPEG(data)
        | usvg::ImageKind::GIF(data)
        | usvg::ImageKind::WEBP(data) => bitmap_mean(data)?,
    };
    let c = mean.color()?;
    Some(Color {
        a: (f32::from(c.a) * opacity.clamp(0.0, 1.0)).round() as u8,
        ..c
    })
}

/// The average colour of an encoded bitmap, drawn down to at most 64 × 64
/// pixels first.
fn bitmap_mean(data: &[u8]) -> Option<Mean> {
    use skia_safe::{
        AlphaType, ColorType, Data, FilterMode, ImageInfo, MipmapMode, Rect, SamplingOptions,
        images, surfaces,
    };
    let image = images::deferred_from_encoded_data(Data::new_copy(data), None)?;
    let (w, h) = (image.width().clamp(1, 64), image.height().clamp(1, 64));
    let info = ImageInfo::new((w, h), ColorType::RGBA8888, AlphaType::Premul, None);
    let mut surface = surfaces::raster(&info, None, None)?;
    surface.canvas().draw_image_rect_with_sampling_options(
        &image,
        None,
        Rect::from_wh(w as f32, h as f32),
        SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
        &skia_safe::Paint::default(),
    );
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    if !surface.read_pixels(&info, &mut pixels, (w * 4) as usize, (0, 0)) {
        return None;
    }
    let mut mean = Mean::default();
    for px in pixels.chunks_exact(4) {
        // Premultiplied already, as `Mean` sums them; alpha in 0..1.
        for (sum, v) in mean.rgba.iter_mut().zip(&px[..3]) {
            *sum += f64::from(*v);
        }
        mean.rgba[3] += f64::from(px[3]) / 255.0;
        mean.weight += 1.0;
    }
    Some(mean)
}

/// A parsed symbol, or why the asset is none.
pub type ParsedSymbol = Arc<Result<SvgSymbol, SvgSymbolError>>;

/// The symbol of the asset `name`, parsed once per name and content in
/// this process.
pub fn symbol_for(name: &str, asset: &Asset) -> ParsedSymbol {
    type Cache = Mutex<HashMap<(String, u64), ParsedSymbol>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Cache::default);
    let key = (name.to_string(), asset.hash);
    if let Some(parsed) = cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return parsed.clone();
    }
    // Parsed outside the lock: layers built in parallel parse theirs at once.
    let parsed = Arc::new(SvgSymbol::parse(&asset.bytes));
    cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(key)
        .or_insert(parsed)
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pin 10 × 16: a dark body, a white dot at half opacity and a grey
    /// line under it.
    const PIN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 16">
        <path d="M5 0a5 5 0 0 1 5 5c0 4-5 11-5 11S0 9 0 5a5 5 0 0 1 5-5z" fill="#333"/>
        <circle cx="5" cy="5" r="2" fill="#fff" fill-opacity="0.5"/>
        <path d="M1 15h8" stroke="#888" stroke-width="2" fill="none"/>
    </svg>"##;

    fn bounds(p: &Path) -> [f32; 4] {
        p.bounds().unwrap()
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn a_pin_keeps_its_paths_colours_and_aspect() {
        let pin = SvgSymbol::parse(PIN.as_bytes()).unwrap();
        assert!(pin.warnings.is_empty(), "{:?}", pin.warnings);
        // The longer side, the height, is 1.
        assert!(near(pin.height, 1.0) && near(pin.width, 10.0 / 16.0));
        assert!(near(pin.aspect(), 10.0 / 16.0));
        assert_eq!(pin.paths.len(), 3);
        assert_eq!(pin.paths[0].fill, Some(Color::rgb(0x33, 0x33, 0x33)));
        assert_eq!(pin.paths[0].stroke, None);
        assert_eq!(pin.paths[1].fill, Some(Color::rgba(255, 255, 255, 128)));
        assert_eq!(pin.paths[2].fill, None);
        let line = pin.paths[2].stroke.as_ref().unwrap();
        assert_eq!(line.color, Color::rgb(0x88, 0x88, 0x88));
        assert!(near(line.width, 2.0 / 16.0));
        // The body fills the unit box.
        let b = bounds(&pin.paths[0].path);
        assert!(near(b[0], 0.0) && near(b[2], 10.0 / 16.0), "{b:?}");
        assert!(b[1] >= -1e-3 && near(b[3], 1.0), "{b:?}");
    }

    /// Placed, the box's longer side is the size and its centre the
    /// anchor; a rotation turns it clockwise; `fill` and `stroke` recolour
    /// every path that has one, at its own opacity.
    #[test]
    fn placing_scales_turns_and_recolours() {
        let pin = SvgSymbol::parse(PIN.as_bytes()).unwrap();
        let red = Color::rgb(0xe5, 0x39, 0x35);
        let placed: Vec<PlacedPath> = pin.place([100.0, 50.0], 16.0, 0.0, None, None).collect();
        let b = bounds(&placed[0].path);
        assert!(
            near(b[0], 95.0) && near(b[2], 105.0) && near(b[3], 58.0),
            "{b:?}"
        );
        assert_eq!(placed[0].fill, pin.paths[0].fill);
        assert!(near(placed[2].stroke.as_ref().unwrap().width, 2.0));

        let recoloured: Vec<PlacedPath> = pin
            .place([0.0, 0.0], 16.0, 0.0, Some(red), Some(Color::BLACK))
            .collect();
        assert_eq!(recoloured[0].fill, Some(red));
        assert_eq!(recoloured[1].fill, Some(Color { a: 128, ..red }));
        assert_eq!(recoloured[2].fill, None, "no fill gets none");
        assert_eq!(recoloured[2].stroke.as_ref().unwrap().color, Color::BLACK);

        // A quarter turn clockwise lays the pin's tip (bottom) to the left.
        let turned: Vec<PlacedPath> = pin.place([0.0, 0.0], 16.0, 90.0, None, None).collect();
        let b = bounds(&turned[0].path);
        assert!(
            near(b[0], -8.0) && near(b[1], -5.0) && near(b[3], 5.0),
            "{b:?}"
        );
    }

    #[test]
    fn text_becomes_paths() {
        if system_fonts().is_empty() {
            eprintln!("skipped text_becomes_paths: no system fonts");
            return;
        }
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 20">
            <text x="2" y="16" font-family="Helvetica, Arial, sans-serif" font-size="16"
                fill="#1e88e5">Hi</text></svg>"##;
        let symbol = SvgSymbol::parse(svg.as_bytes()).unwrap();
        assert!(!symbol.paths.is_empty(), "the glyphs are paths");
        assert!(
            symbol
                .paths
                .iter()
                .all(|p| p.fill == Some(Color::rgb(0x1e, 0x88, 0xe5)))
        );
        assert!(near(symbol.width, 1.0) && near(symbol.height, 0.5));
    }

    #[test]
    fn unreadable_files_are_errors_with_usvgs_message() {
        for bad in [&b"not an svg"[..], b"<svg", b"\xff\xfe"] {
            let e = SvgSymbol::parse(bad).unwrap_err();
            let usvg = usvg::Tree::from_data(bad, &usvg::Options::default())
                .err()
                .unwrap()
                .to_string();
            assert_eq!(e.0, usvg);
            assert!(!e.0.is_empty());
        }
    }

    /// A gradient is drawn in its average colour, an embedded image as a
    /// rectangle in its average colour, and each says so once; filters are
    /// left out with a warning.
    #[test]
    fn what_a_marker_cannot_draw_is_simplified_with_warnings() {
        // A 1×1 opaque red PNG.
        let mut png_bytes = Vec::new();
        {
            let mut e = png::Encoder::new(&mut png_bytes, 1, 1);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            e.write_header()
                .unwrap()
                .write_image_data(&[255, 0, 0, 255])
                .unwrap();
        }
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
            <defs><linearGradient id="g"><stop offset="0" stop-color="#000"/>
                <stop offset="1" stop-color="#fff"/></linearGradient>
                <filter id="f"><feGaussianBlur stdDeviation="1"/></filter></defs>
            <rect width="10" height="5" fill="url(#g)"/>
            <rect width="10" height="5" y="5" fill="url(#g)" filter="url(#f)"/>
            <image x="2" y="2" width="4" height="4" href="data:image/png;base64,{data}"/>
            </svg>"##
        );
        let symbol = SvgSymbol::parse(svg.as_bytes()).unwrap();
        assert_eq!(
            symbol.warnings,
            [
                "its gradients are drawn in their average colour",
                "its images are drawn as rectangles in their average colour",
                "its filters, clip paths and masks are left out",
            ]
        );
        let grey = symbol.paths[0].fill.unwrap();
        assert!(
            (126..=129).contains(&grey.r) && grey.r == grey.g && grey.g == grey.b,
            "{grey:?}"
        );
        let image = symbol.paths.last().unwrap();
        assert_eq!(image.fill, Some(Color::rgb(255, 0, 0)));
        let b = bounds(&image.path);
        assert!(near(b[0], 0.2) && near(b[3], 0.6), "{b:?}");
    }

    /// A path stroked under its fill comes out as two, the stroke first.
    #[test]
    fn stroke_under_fill_is_two_paths() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
            <rect width="8" height="8" x="1" y="1" fill="#f00" stroke="#00f"
                paint-order="stroke"/></svg>"##;
        let symbol = SvgSymbol::parse(svg.as_bytes()).unwrap();
        assert_eq!(symbol.paths.len(), 2);
        assert!(symbol.paths[0].fill.is_none() && symbol.paths[0].stroke.is_some());
        assert!(symbol.paths[1].fill.is_some() && symbol.paths[1].stroke.is_none());
    }

    #[test]
    fn symbols_are_parsed_once_per_content() {
        let first = symbol_for("pin.svg", &Asset::new(PIN.as_bytes().to_vec()));
        let again = symbol_for("pin.svg", &Asset::new(PIN.as_bytes().to_vec()));
        assert!(Arc::ptr_eq(&first, &again));
        let other = symbol_for("pin.svg", &Asset::new(b"<svg/>".to_vec()));
        assert!(!Arc::ptr_eq(&first, &other));
        assert!(first.as_ref().as_ref().is_ok());
    }
}
