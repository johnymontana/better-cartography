use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Group, ImageItem, Item, LineCap, LineJoin, Path, PathCmd,
    PathItem, TextItem,
};
use carto_core::style::Color;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::{
    AlphaType, BlendMode as SkBlend, Canvas, ClipOp, Color as SkColor, ColorType, Data,
    EncodedImageFormat, FilterMode, Image, ImageInfo, MipmapMode, Paint as SkPaint, PaintCap,
    PaintJoin, PaintStyle, Path as SkPath, PathBuilder, PathEffect, PathFillType, Picture, RSXform,
    Rect, SamplingOptions, Surface, images, surfaces,
};

use crate::{RenderError, text};

/// Render to PNG bytes.
pub fn render_png(
    dl: &DisplayList,
    width: u32,
    height: u32,
    background: Option<Color>,
) -> Result<Vec<u8>, RenderError> {
    let mut surface = new_surface(width, height)?;
    draw(surface.canvas(), dl, background);
    let image = surface.image_snapshot();
    let data = image
        .encode(None, EncodedImageFormat::PNG, 100)
        .ok_or(RenderError::Encode)?;
    Ok(data.as_bytes().to_vec())
}

/// Render to unpremultiplied RGBA8 pixels (row-major), mainly for tests.
pub fn render_rgba(
    dl: &DisplayList,
    width: u32,
    height: u32,
    background: Option<Color>,
) -> Result<Vec<u8>, RenderError> {
    let mut surface = new_surface(width, height)?;
    draw(surface.canvas(), dl, background);
    let info = ImageInfo::new(
        (width as i32, height as i32),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    let mut buf = vec![0u8; (width * height * 4) as usize];
    if !surface.read_pixels(&info, &mut buf, (width * 4) as usize, (0, 0)) {
        return Err(RenderError::Encode);
    }
    Ok(buf)
}

fn new_surface(width: u32, height: u32) -> Result<Surface, RenderError> {
    surfaces::raster_n32_premul((width as i32, height as i32))
        .ok_or(RenderError::Surface(width, height))
}

/// Clear to `background` and draw the display list under the canvas's
/// current matrix. Every Skia backend draws through this one function (CPU
/// raster here, Metal in [`crate::metal`]), so they produce the same picture.
pub(crate) fn draw(canvas: &Canvas, dl: &DisplayList, background: Option<Color>) {
    canvas.clear(background.map(sk_color).unwrap_or(SkColor::TRANSPARENT));
    draw_group(canvas, &dl.root);
}

fn draw_group(canvas: &Canvas, g: &Group) {
    draw_group_with(canvas, g, Markers::AsPaths, &mut |_| None);
}

/// Draw `g`, with its items replaced by a picture wherever `picture` has one
/// for a group (`crate::picture`); the group's clip, opacity and blend mode
/// still apply around it.
pub(crate) fn draw_group_with(
    canvas: &Canvas,
    g: &Group,
    markers: Markers,
    picture: &mut dyn FnMut(&Group) -> Option<Picture>,
) {
    let count = canvas.save();
    // The clip applies to the group's composite, which also bounds the layer.
    if let Some(clip) = &g.clip {
        canvas.clip_path(&sk_path(clip), ClipOp::Intersect, true);
    }
    // An isolated group (see `Group::clip`) is drawn into a layer of its own,
    // then composited with its opacity and blend mode.
    if g.opacity < 1.0 || g.blend != BlendMode::Normal || g.clip.is_some() {
        let mut paint = SkPaint::default();
        paint.set_alpha_f(g.opacity.clamp(0.0, 1.0));
        paint.set_blend_mode(sk_blend(g.blend));
        canvas.save_layer(&SaveLayerRec::default().paint(&paint));
    }
    match picture(g) {
        Some(p) => {
            canvas.draw_picture(&p, None, None);
        }
        None => draw_item_list(canvas, &g.items, markers, picture),
    }
    canvas.restore_to_count(count);
}

/// Draw a group's items, without the group's own clip, opacity and blend
/// mode: what a picture of the group holds.
pub(crate) fn draw_items(canvas: &Canvas, items: &[Item], markers: Markers) {
    draw_item_list(canvas, items, markers, &mut |_| None);
}

fn draw_item_list(
    canvas: &Canvas,
    items: &[Item],
    markers: Markers,
    picture: &mut dyn FnMut(&Group) -> Option<Picture>,
) {
    let mut i = 0;
    while i < items.len() {
        if markers == Markers::Batched
            && let Some(drawn) = draw_marker_run(canvas, &items[i..])
        {
            i += drawn;
            continue;
        }
        match &items[i] {
            Item::Group(child) => draw_group_with(canvas, child, markers, picture),
            Item::Path(p) => draw_path(canvas, p),
            Item::Text(t) => draw_text(canvas, t),
            Item::Image(i) => draw_image(canvas, i),
        }
        i += 1;
    }
}

/// How markers are drawn. Exports draw every marker as the circle path the
/// display list has ([`Path::circle`]). The canvas's pictures
/// (`crate::picture`) draw a run of [`MIN_RUN`] or more consecutive
/// markers of one size and paint as a sprite atlas: the marker rasterized
/// once at [`SPRITE_SCALE`] pixels per point, drawn at each centre in one
/// call, in order, so markers still overlap as they would. A million marker
/// paths take Ganesh a second a frame; their atlas, about 12 ms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Markers {
    AsPaths,
    Batched,
}

/// Shortest run of markers drawn as an atlas.
const MIN_RUN: usize = 16;
/// Sprite pixels per point: the canvas draws at 2 pixels per point, and up
/// to twice that zoomed during a gesture before the scene is rebuilt.
const SPRITE_SCALE: f32 = 4.0;
/// Largest sprite, in pixels; bigger markers are drawn as paths.
const MAX_SPRITE: f32 = 256.0;

/// If `items` starts with a run of [`MIN_RUN`] or more markers alike, draw
/// it as an atlas and return how many items it drew.
fn draw_marker_run(canvas: &Canvas, items: &[Item]) -> Option<usize> {
    fn marker(item: &Item) -> Option<(&PathItem, [f32; 2], f32)> {
        match item {
            Item::Path(p) => circle_of(&p.path).map(|(centre, radius)| (p, centre, radius)),
            _ => None,
        }
    }
    let (first, _, radius) = marker(items.first()?)?;
    let alike = |p: &PathItem, r: f32| {
        (r - radius).abs() <= radius * 1e-4 && p.fill == first.fill && p.stroke == first.stroke
    };
    let mut centres = Vec::new();
    for item in items {
        match marker(item) {
            Some((p, centre, r)) if alike(p, r) => centres.push(centre),
            _ => break,
        }
    }
    if centres.len() < MIN_RUN {
        return None;
    }
    let stroke = first
        .stroke
        .as_ref()
        .filter(|s| s.is_drawn())
        .map_or(0.0, |s| s.width);
    // Half the sprite, in points: the circle, its stroke and a pixel of
    // anti-aliasing.
    let half = radius + stroke / 2.0 + 1.0 / SPRITE_SCALE;
    let size = (2.0 * half * SPRITE_SCALE).ceil();
    if !size.is_finite() || size > MAX_SPRITE {
        return None;
    }
    let mut surface = surfaces::raster_n32_premul((size as i32, size as i32))?;
    let sprite = surface.canvas();
    sprite.clear(SkColor::TRANSPARENT);
    sprite.scale((SPRITE_SCALE, SPRITE_SCALE));
    draw_path(
        sprite,
        &PathItem {
            path: Path::circle(half, half, radius),
            ..first.clone()
        },
    );
    let image = surface.image_snapshot().with_default_mipmaps()?;
    let xforms: Vec<RSXform> = centres
        .iter()
        .map(|c| RSXform::new(1.0 / SPRITE_SCALE, 0.0, (c[0] - half, c[1] - half)))
        .collect();
    let tex = vec![Rect::from_wh(size, size); centres.len()];
    canvas.draw_atlas(
        &image,
        &xforms,
        &tex,
        None,
        SkBlend::SrcOver,
        SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
        None,
        None,
    );
    Some(centres.len())
}

fn draw_path(canvas: &Canvas, item: &PathItem) {
    let path = sk_path(&item.path);
    if let Some(fill) = &item.fill {
        let mut paint = SkPaint::default();
        paint.set_anti_alias(true);
        paint.set_style(PaintStyle::Fill);
        paint.set_color(sk_color(fill.color));
        canvas.draw_path(&path, &paint);
    }
    // A zero width would be Skia's hairline; the IR draws no line instead.
    if let Some(stroke) = item.stroke.as_ref().filter(|s| s.is_drawn()) {
        let mut paint = SkPaint::default();
        paint.set_anti_alias(true);
        paint.set_style(PaintStyle::Stroke);
        paint.set_color(sk_color(stroke.paint.color));
        paint.set_stroke_width(stroke.width);
        paint.set_stroke_cap(match stroke.cap {
            LineCap::Butt => PaintCap::Butt,
            LineCap::Round => PaintCap::Round,
            LineCap::Square => PaintCap::Square,
        });
        paint.set_stroke_join(match stroke.join {
            LineJoin::Miter => PaintJoin::Miter,
            LineJoin::Round => PaintJoin::Round,
            LineJoin::Bevel => PaintJoin::Bevel,
        });
        if let Some(dash) = &stroke.dash
            && let Some(effect) = PathEffect::dash(dash, 0.0)
        {
            paint.set_path_effect(effect);
        }
        canvas.draw_path(&path, &paint);
    }
}

/// The centre and radius of a path that [`Path::circle`] made.
fn circle_of(path: &Path) -> Option<([f32; 2], f32)> {
    let [
        PathCmd::MoveTo(start),
        PathCmd::CubicTo(_, _, bottom),
        PathCmd::CubicTo(..),
        PathCmd::CubicTo(..),
        PathCmd::CubicTo(..),
        PathCmd::Close,
    ] = path.commands.as_slice()
    else {
        return None;
    };
    let (cx, cy) = (bottom[0], start[1]);
    let r = start[0] - cx;
    if !(r.is_finite() && r > 0.0) {
        return None;
    }
    let tolerance = r * 1e-3;
    let near = |a: &[f32; 2], b: &[f32; 2]| {
        (a[0] - b[0]).abs() <= tolerance && (a[1] - b[1]).abs() <= tolerance
    };
    let same = Path::circle(cx, cy, r)
        .commands
        .iter()
        .zip(&path.commands)
        .all(|pair| match pair {
            (PathCmd::MoveTo(a), PathCmd::MoveTo(b)) => near(a, b),
            (PathCmd::CubicTo(a1, a2, a3), PathCmd::CubicTo(b1, b2, b3)) => {
                near(a1, b1) && near(a2, b2) && near(a3, b3)
            }
            (PathCmd::Close, PathCmd::Close) => true,
            _ => false,
        });
    same.then_some(([cx, cy], r))
}

/// Shaped text, straight or along its path: the halo as the glyphs stroked
/// with round joins, then the fill on top.
fn draw_text(canvas: &Canvas, t: &TextItem) {
    let Some(blob) = text::text_blob(t) else {
        return;
    };
    if let Some(halo) = &t.halo
        && halo.width.is_finite()
        && halo.width > 0.0
    {
        let mut paint = SkPaint::default();
        paint.set_anti_alias(true);
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(2.0 * halo.width);
        paint.set_stroke_join(PaintJoin::Round);
        paint.set_color(sk_color(halo.color));
        canvas.draw_text_blob(&blob, (0.0, 0.0), &paint);
    }
    let mut paint = SkPaint::default();
    paint.set_anti_alias(true);
    paint.set_style(PaintStyle::Fill);
    paint.set_color(sk_color(t.paint.color));
    canvas.draw_text_blob(&blob, (0.0, 0.0), &paint);
}

fn draw_image(canvas: &Canvas, i: &ImageItem) {
    if let Some(image) = sk_image(i) {
        let dest = Rect::from_xywh(i.dest[0], i.dest[1], i.dest[2], i.dest[3]);
        let paint = SkPaint::default();
        canvas.draw_image_rect(&image, None, dest, &paint);
    }
}

/// The item's pixels as a Skia image; `None` when they do not form one (an
/// empty image, or fewer bytes than its size needs).
pub(crate) fn sk_image(i: &ImageItem) -> Option<Image> {
    let info = ImageInfo::new(
        (i.width as i32, i.height as i32),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    let data = Data::new_copy(&i.rgba);
    images::raster_from_data(&info, data, (i.width * 4) as usize)
}

pub(crate) fn sk_path(path: &Path) -> SkPath {
    let mut sk = PathBuilder::new();
    sk.set_fill_type(match path.fill_rule {
        FillRule::NonZero => PathFillType::Winding,
        FillRule::EvenOdd => PathFillType::EvenOdd,
    });
    for cmd in &path.commands {
        match *cmd {
            PathCmd::MoveTo(p) => {
                sk.move_to((p[0], p[1]));
            }
            PathCmd::LineTo(p) => {
                sk.line_to((p[0], p[1]));
            }
            PathCmd::QuadTo(c, p) => {
                sk.quad_to((c[0], c[1]), (p[0], p[1]));
            }
            PathCmd::CubicTo(c1, c2, p) => {
                sk.cubic_to((c1[0], c1[1]), (c2[0], c2[1]), (p[0], p[1]));
            }
            PathCmd::Close => {
                sk.close();
            }
        }
    }
    sk.detach()
}

pub(crate) fn sk_color(c: Color) -> SkColor {
    SkColor::from_argb(c.a, c.r, c.g, c.b)
}

fn sk_blend(b: BlendMode) -> SkBlend {
    match b {
        BlendMode::Normal => SkBlend::SrcOver,
        BlendMode::Multiply => SkBlend::Multiply,
        BlendMode::Screen => SkBlend::Screen,
        BlendMode::Overlay => SkBlend::Overlay,
        BlendMode::Darken => SkBlend::Darken,
        BlendMode::Lighten => SkBlend::Lighten,
        BlendMode::SoftLight => SkBlend::SoftLight,
        BlendMode::HardLight => SkBlend::HardLight,
    }
}

/// Text scenes shared by the raster and Metal tests.
#[cfg(test)]
pub(crate) mod samples {
    use carto_core::display_list::{DisplayList, Group, Halo, Item, Path, TextAlign, TextItem};
    use carto_core::style::Color;

    pub const SEA: &str = "Mediterranean Sea";

    /// The upper half of the circle around `c`, left to right over the top.
    pub fn upper_semicircle(c: [f32; 2], r: f32) -> Path {
        const K: f32 = 0.552_284_8;
        let k = K * r;
        let [x, y] = c;
        let mut p = Path::new();
        p.move_to([x - r, y]);
        p.cubic_to([x - r, y - k], [x - k, y - r], [x, y - r]);
        p.cubic_to([x + k, y - r], [x + r, y - k], [x + r, y]);
        p
    }

    /// Black 24 px "Mediterranean Sea" centred over the top of a semicircle
    /// around `c`, with a 2 px white halo.
    pub fn sea_on_arc(c: [f32; 2], r: f32) -> TextItem {
        TextItem {
            origin: [std::f32::consts::PI * r / 2.0, 0.0],
            align: TextAlign::Center,
            halo: Some(Halo {
                color: Color::WHITE,
                width: 2.0,
            }),
            path: Some(upper_semicircle(c, r)),
            ..TextItem::new(SEA, [0.0, 0.0], 24.0, Color::BLACK)
        }
    }

    pub fn scene(items: impl IntoIterator<Item = TextItem>) -> DisplayList {
        let mut root = Group::default();
        for t in items {
            root.push(Item::Text(t));
        }
        DisplayList {
            root,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::samples::{SEA, scene, sea_on_arc};
    use super::*;
    use carto_core::display_list::{Halo, Stroke, TextAlign};
    use skia_safe::font_arguments::variation_position::Coordinate;
    use skia_safe::{FontMgr, FontStyle};

    fn pixel(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn fills_and_strokes_land_where_expected() {
        let mut root = Group::default();
        root.push(Item::Path(PathItem {
            path: Path::polygon(&[[8.0, 8.0], [56.0, 8.0], [56.0, 56.0], [8.0, 56.0]]),
            fill: Some(Color::rgb(255, 0, 0).into()),
            stroke: Some(Stroke::new(Color::rgb(0, 0, 255), 4.0)),
            feature: None,
        }));
        let dl = DisplayList {
            root,
            ..Default::default()
        };
        let buf = render_rgba(&dl, 64, 64, Some(Color::WHITE)).unwrap();
        assert_eq!(
            pixel(&buf, 64, 32, 32),
            [255, 0, 0, 255],
            "center is the fill"
        );
        assert_eq!(
            pixel(&buf, 64, 8, 32),
            [0, 0, 255, 255],
            "edge is the stroke"
        );
        assert_eq!(
            pixel(&buf, 64, 2, 2),
            [255, 255, 255, 255],
            "outside is background"
        );
    }

    #[test]
    fn group_opacity_blends_with_background() {
        let mut g = Group {
            opacity: 0.5,
            ..Default::default()
        };
        g.push(Item::Path(PathItem {
            path: Path::polygon(&[[0.0, 0.0], [16.0, 0.0], [16.0, 16.0], [0.0, 16.0]]),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: None,
        }));
        let mut root = Group::default();
        root.push(Item::Group(g));
        let dl = DisplayList {
            root,
            ..Default::default()
        };
        let buf = render_rgba(&dl, 16, 16, Some(Color::WHITE)).unwrap();
        let p = pixel(&buf, 16, 8, 8);
        assert!(
            (120..=136).contains(&p[0]),
            "half-transparent black over white ≈ mid grey, got {p:?}"
        );
    }

    /// A clip isolates its group, as SVG's `clip-path` does: a multiply
    /// group inside blends with the clipped group's own items, not with what
    /// is under it.
    #[test]
    fn a_clipped_group_is_isolated() {
        let square = || Path::polygon(&[[0.0, 0.0], [16.0, 0.0], [16.0, 16.0], [0.0, 16.0]]);
        let render = |clip: Option<Path>| {
            let mut multiply = Group {
                blend: BlendMode::Multiply,
                ..Default::default()
            };
            multiply.push(Item::Path(PathItem {
                path: square(),
                fill: Some(GREY.into()),
                stroke: None,
                feature: None,
            }));
            let mut clipped = Group {
                clip,
                ..Default::default()
            };
            clipped.push(Item::Group(multiply));
            let mut root = Group::default();
            root.push(Item::Group(clipped));
            let red = Color::rgb(255, 0, 0);
            let buf = render_rgba(
                &DisplayList {
                    root,
                    ..Default::default()
                },
                16,
                16,
                Some(red),
            )
            .unwrap();
            pixel(&buf, 16, 8, 8)
        };
        let near =
            |p: [u8; 4], expected: [u8; 4]| p.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1);
        let unclipped = render(None);
        assert!(
            near(unclipped, [128, 0, 0, 255]),
            "grey multiplies the red under it, got {unclipped:?}"
        );
        let clipped = render(Some(square()));
        assert!(
            near(clipped, [128, 128, 128, 255]),
            "inside the clip the grey has nothing to multiply, got {clipped:?}"
        );
    }

    #[test]
    fn group_clip_limits_its_content() {
        let mut g = Group {
            clip: Some(Path::polygon(&[
                [0.0, 0.0],
                [8.0, 0.0],
                [8.0, 16.0],
                [0.0, 16.0],
            ])),
            ..Default::default()
        };
        g.push(Item::Path(PathItem {
            path: Path::polygon(&[[0.0, 0.0], [16.0, 0.0], [16.0, 16.0], [0.0, 16.0]]),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: None,
        }));
        let mut root = Group::default();
        root.push(Item::Group(g));
        let buf = render_rgba(
            &DisplayList {
                root,
                ..Default::default()
            },
            16,
            16,
            Some(Color::WHITE),
        )
        .unwrap();
        assert_eq!(pixel(&buf, 16, 4, 8), [0, 0, 0, 255], "inside the clip");
        assert_eq!(pixel(&buf, 16, 12, 8), [255, 255, 255, 255], "clipped away");
    }

    #[test]
    fn strokes_without_width_draw_nothing() {
        let mut root = Group::default();
        for (y, width) in [(4.0, 0.0), (8.0, -1.0), (12.0, f32::NAN)] {
            root.push(Item::Path(PathItem {
                path: Path::polyline(&[[0.0, y], [16.0, y]]),
                fill: None,
                stroke: Some(Stroke::new(Color::BLACK, width)),
                feature: None,
            }));
        }
        let buf = render_rgba(
            &DisplayList {
                root,
                ..Default::default()
            },
            16,
            16,
            Some(Color::WHITE),
        )
        .unwrap();
        assert!(
            buf.chunks(4).all(|p| p == [255, 255, 255, 255]),
            "no hairlines"
        );
    }

    #[test]
    fn png_encodes() {
        let png = render_png(&DisplayList::default(), 4, 4, Some(Color::WHITE)).unwrap();
        assert_eq!(&png[1..4], b"PNG");
    }

    // Text. These probe pixels; the golden-image harness (#25) should turn
    // the halo, curved and variable-font scenes below into goldens.

    const GREY: Color = Color::rgb(128, 128, 128);

    /// Grey level of an opaque grey/black/white pixel.
    fn level(buf: &[u8], width: u32, x: u32, y: u32) -> u8 {
        pixel(buf, width, x, y)[0]
    }

    fn dark_pixels(buf: &[u8]) -> usize {
        buf.chunks_exact(4).filter(|p| p[0] < 128).count()
    }

    /// Compare black text drawn over grey without and with a white halo:
    /// every background pixel next to a glyph pixel turns white, and the
    /// glyphs stay black on top. Returns how many edge pixels were checked.
    fn assert_white_halo(plain: &[u8], haloed: &[u8], width: u32, height: u32) -> usize {
        let mut edges = 0;
        for y in 1..height - 1 {
            for x in 1..width - 1 {
                let v = level(plain, width, x, y);
                // A glyph pixel at least 7/8 covered stays at least as dark
                // over white (at most 255 / 8).
                if v < 16 {
                    let h = level(haloed, width, x, y);
                    assert!(h < 40, "({x}, {y}) is ink, but {h} with a halo");
                }
                let next_to_ink = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                    .iter()
                    .any(|&(x, y)| level(plain, width, x, y) < 64);
                if v.abs_diff(128) <= 2 && next_to_ink {
                    edges += 1;
                    let h = level(haloed, width, x, y);
                    assert!(h > 230, "({x}, {y}) just outside a glyph is {h}, not white");
                }
            }
        }
        edges
    }

    #[test]
    fn halo_is_drawn_under_the_glyphs() {
        let (w, h) = (240, 40);
        let plain = TextItem::new(SEA, [8.0, 30.0], 24.0, Color::BLACK);
        let haloed = TextItem {
            halo: Some(Halo {
                color: Color::WHITE,
                width: 2.0,
            }),
            ..plain.clone()
        };
        let a = render_rgba(&scene([plain]), w, h, Some(GREY)).unwrap();
        let b = render_rgba(&scene([haloed]), w, h, Some(GREY)).unwrap();
        assert!(dark_pixels(&a) > 300, "the text is drawn");
        let edges = assert_white_halo(&a, &b, w, h);
        assert!(edges > 100, "only {edges} glyph edges found");
        assert_eq!(level(&b, w, 2, 2), 128, "the background away from text");
    }

    #[test]
    fn curved_text_follows_its_path() {
        let (w, h) = (300, 180);
        let (c, r) = ([150.0, 150.0], 120.0);
        let curved = TextItem {
            halo: None,
            ..sea_on_arc(c, r)
        };
        let straight = TextItem {
            origin: c,
            path: None,
            ..curved.clone()
        };
        let on_arc = render_rgba(&scene([curved]), w, h, Some(Color::WHITE)).unwrap();
        let flat = render_rgba(&scene([straight]), w, h, Some(Color::WHITE)).unwrap();
        let ink_near = |buf: &[u8], cx: u32, cy: u32| {
            (cy - 6..=cy + 6).any(|y| (cx - 6..=cx + 6).any(|x| level(buf, w, x, y) < 128))
        };
        // The chord joins the arc's ends; its midpoint is the circle's centre.
        assert!(
            ink_near(&flat, 150, 142),
            "straight text runs through the chord midpoint"
        );
        assert!(!ink_near(&on_arc, 150, 142), "curved text leaves it");

        // Every inked pixel lies in a band over the arc (the baseline is on
        // it, the caps reach outward), and the ink spreads along it.
        let mut sectors = [false; 8];
        for y in 0..h {
            for x in 0..w {
                if level(&on_arc, w, x, y) >= 128 {
                    continue;
                }
                let (dx, dy) = (x as f32 + 0.5 - c[0], c[1] - (y as f32 + 0.5));
                let d = dx.hypot(dy);
                assert!(
                    d > r - 4.0 && d < r + 22.0,
                    "ink at ({x}, {y}) is {d} from the centre, off the arc"
                );
                let degrees = dy.atan2(dx).to_degrees();
                if (50.0..130.0).contains(&degrees) {
                    sectors[((degrees - 50.0) / 10.0) as usize] = true;
                }
            }
        }
        assert_eq!(sectors, [true; 8], "ink in every 10° from 50° to 130°");
    }

    /// The issue's acceptance scene: "Mediterranean Sea" curved along a
    /// line, with a white halo, in a font the user chose.
    #[test]
    fn sea_curves_along_a_line_with_a_halo_in_a_chosen_font() {
        let (w, h) = (300, 180);
        let (c, r) = ([150.0, 150.0], 120.0);
        let mut haloed = sea_on_arc(c, r);
        haloed.font.family = Some("Georgia".into());
        let used = text::shape(&haloed)[0].font.typeface().family_name();
        if used != "Georgia" {
            eprintln!("skipped: Georgia is not installed (got {used})");
            return;
        }
        let plain = TextItem {
            halo: None,
            ..haloed.clone()
        };
        let a = render_rgba(&scene([plain]), w, h, Some(GREY)).unwrap();
        let b = render_rgba(&scene([haloed]), w, h, Some(GREY)).unwrap();
        assert!(dark_pixels(&a) > 300, "the text is drawn");
        let edges = assert_white_halo(&a, &b, w, h);
        assert!(edges > 100, "only {edges} glyph edges found");
    }

    #[test]
    fn variable_font_weight_axis_changes_the_strokes() {
        let Some(axis) = FontMgr::new()
            .match_family_style("Skia", FontStyle::normal())
            .and_then(|tf| tf.variation_design_parameters())
            .and_then(|axes| axes.into_iter().find(|a| a.tag == Coordinate::wght))
        else {
            eprintln!("skipped: no Skia variable font with a wght axis");
            return;
        };
        let ink = |wght: f32| {
            let mut t = TextItem::new(SEA, [8.0, 40.0], 32.0, Color::BLACK);
            t.font.family = Some("Skia".into());
            t.font.variations = vec![("wght".into(), wght)];
            let buf = render_rgba(&scene([t]), 420, 56, Some(Color::WHITE)).unwrap();
            dark_pixels(&buf)
        };
        let (light, heavy) = (ink(axis.min), ink(axis.max));
        assert!(
            heavy as f32 > 1.5 * light as f32,
            "wght {} covers {heavy} px, wght {} {light} px",
            axis.max,
            axis.min
        );
    }

    #[test]
    fn empty_text_draws_nothing() {
        let t = TextItem {
            halo: Some(Halo {
                color: Color::WHITE,
                width: 3.0,
            }),
            align: TextAlign::Center,
            ..TextItem::new("", [16.0, 20.0], 24.0, Color::BLACK)
        };
        let off_path = TextItem {
            path: Some(Path::polyline(&[[0.0, 0.0], [4.0, 0.0]])),
            origin: [100.0, 0.0],
            ..TextItem::new(SEA, [0.0, 0.0], 24.0, Color::BLACK)
        };
        let buf = render_rgba(&scene([t, off_path]), 32, 32, Some(GREY)).unwrap();
        assert!(buf.chunks_exact(4).all(|p| p == [128, 128, 128, 255]));
    }
}
