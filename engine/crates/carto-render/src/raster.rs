use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Group, ImageItem, Item, LineCap, LineJoin, Path, PathCmd,
    PathItem, TextItem,
};
use carto_core::style::Color;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::{
    AlphaType, BlendMode as SkBlend, Canvas, Color as SkColor, ColorType, Data, EncodedImageFormat,
    Font, FontMgr, FontStyle, ImageInfo, Paint as SkPaint, PaintCap, PaintJoin, PaintStyle,
    Path as SkPath, PathBuilder, PathEffect, PathFillType, Rect, Surface, images, surfaces,
};

use crate::RenderError;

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
    if g.opacity < 1.0 || g.blend != BlendMode::Normal {
        let mut paint = SkPaint::default();
        paint.set_alpha_f(g.opacity.clamp(0.0, 1.0));
        paint.set_blend_mode(sk_blend(g.blend));
        canvas.save_layer(&SaveLayerRec::default().paint(&paint));
    } else {
        canvas.save();
    }
    for item in &g.items {
        match item {
            Item::Group(child) => draw_group(canvas, child),
            Item::Path(p) => draw_path(canvas, p),
            Item::Text(t) => draw_text(canvas, t),
            Item::Image(i) => draw_image(canvas, i),
        }
    }
    canvas.restore();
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
    if let Some(stroke) = &item.stroke {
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

fn draw_text(canvas: &Canvas, t: &TextItem) {
    let font = match FontMgr::new().legacy_make_typeface(None, FontStyle::default()) {
        Some(typeface) => Font::from_typeface(typeface, t.size),
        None => Font::default(),
    };
    let mut paint = SkPaint::default();
    paint.set_anti_alias(true);
    paint.set_color(sk_color(t.paint.color));
    canvas.draw_str(&t.text, (t.origin[0], t.origin[1]), &font, &paint);
}

fn draw_image(canvas: &Canvas, i: &ImageItem) {
    let info = ImageInfo::new(
        (i.width as i32, i.height as i32),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    let data = Data::new_copy(&i.rgba);
    if let Some(image) = images::raster_from_data(&info, data, (i.width * 4) as usize) {
        let dest = Rect::from_xywh(i.dest[0], i.dest[1], i.dest[2], i.dest[3]);
        let paint = SkPaint::default();
        canvas.draw_image_rect(&image, None, dest, &paint);
    }
}

fn sk_path(path: &Path) -> SkPath {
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

fn sk_color(c: Color) -> SkColor {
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

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::Stroke;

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
        let dl = DisplayList { root };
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
        let buf = render_rgba(&DisplayList { root }, 16, 16, Some(Color::WHITE)).unwrap();
        let p = pixel(&buf, 16, 8, 8);
        assert!(
            (120..=136).contains(&p[0]),
            "half-transparent black over white ≈ mid grey, got {p:?}"
        );
    }

    #[test]
    fn png_encodes() {
        let png = render_png(&DisplayList::default(), 4, 4, Some(Color::WHITE)).unwrap();
        assert_eq!(&png[1..4], b"PNG");
    }
}
