use std::cell::{Cell, RefCell};
use std::io::Write;
use std::rc::Rc;

use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Gradient, GradientKind, GradientUnits, Group, ImageItem,
    Item, LineCap, LineJoin, Mask, MaskKind, Paint, Path, PathCmd, PathItem, TextItem,
};
use carto_core::style::Color;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::{
    AlphaType, BlendMode as SkBlend, Canvas, ClipOp, Color as SkColor, Color4f, ColorType,
    FilterMode, Image, ImageInfo, Matrix, MipmapMode, Paint as SkPaint, PaintCap, PaintJoin,
    PaintStyle, Path as SkPath, PathBuilder, PathEffect, PathFillType, Picture, RSXform, Rect,
    SamplingOptions, Shader, Surface, TileMode, gradient, surfaces,
};

use crate::{RenderError, text};

/// Render to PNG bytes: one point per pixel, through [`render_tiled`] and
/// [`PngWriter`], so a PNG in memory is byte for byte the PNG an export of
/// the same size writes to a file.
pub fn render_png(
    dl: &DisplayList,
    width: u32,
    height: u32,
    background: Option<Color>,
) -> Result<Vec<u8>, RenderError> {
    let mut png = PngWriter::new(Vec::new(), width, height, has_alpha(background), 72.0)
        .map_err(|_| RenderError::Encode)?;
    render_tiled(
        dl,
        1.0,
        (width, height),
        background,
        DEFAULT_TILE,
        &mut |strip| {
            png.write_strip(strip).map_err(|_| RenderError::Encode)?;
            Ok(true)
        },
    )?;
    png.finish().map_err(|_| RenderError::Encode)
}

/// Whether an image drawn on `background` can have transparent pixels: an
/// exported PNG or TIFF then carries an alpha channel.
pub fn has_alpha(background: Option<Color>) -> bool {
    background.is_none_or(|c| c.a < 255)
}

/// Largest tile side [`render_tiled`] draws by default, in pixels: a tile
/// surface is at most 16 MB, a strip of tiles 8 KB per pixel of width (32 MB
/// and 16 KB at 16 bits a sample).
pub const DEFAULT_TILE: u32 = 2048;

/// Bits per sample of a [`Strip`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SampleDepth {
    #[default]
    Eight,
    /// Drawn into a 16-bit Skia surface (`R16G16B16A16UNorm`), so blending
    /// and anti-aliasing keep 16 bits; see [`StripRenderer::widened`].
    Sixteen,
}

impl SampleDepth {
    pub fn bits(self) -> u8 {
        match self {
            SampleDepth::Eight => 8,
            SampleDepth::Sixteen => 16,
        }
    }

    /// Bytes of one RGBA pixel.
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            SampleDepth::Eight => 4,
            SampleDepth::Sixteen => 8,
        }
    }

    fn color_type(self) -> ColorType {
        match self {
            SampleDepth::Eight => ColorType::RGBA8888,
            SampleDepth::Sixteen => ColorType::R16G16B16A16UNorm,
        }
    }
}

/// One band of rows of a tiled rendering, the full image width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strip {
    /// The first row, from the top of the image.
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub depth: SampleDepth,
    /// Unpremultiplied RGBA, row-major, `width × height` pixels of
    /// `depth.bytes_per_pixel()` bytes: one byte a sample at 8 bits, a
    /// native-endian `u16` at 16 ([`samples16`](Self::samples16)).
    pub rgba: Vec<u8>,
}

impl Strip {
    /// The samples of a 16-bit strip, R, G, B, A of each pixel in turn.
    pub fn samples16(&self) -> impl Iterator<Item = u16> + '_ {
        debug_assert_eq!(self.depth, SampleDepth::Sixteen);
        self.rgba
            .chunks_exact(2)
            .map(|b| u16::from_ne_bytes([b[0], b[1]]))
    }
}

/// Draw `dl`, laid out in points, at `pixels_per_point` into an image of
/// `pixels` (width, height) without ever holding the whole image: tiles of
/// at most `tile` pixels a side are drawn one after the other on one small
/// surface, under `translate(-x, -y)` then `scale(s, s)`, and each row of
/// tiles is handed to `sink` as one 8-bit [`Strip`], top to bottom. Memory
/// is one strip plus one tile, whatever the image's height. A
/// [`StripRenderer`] hands out the same strips one at a time, at 8 or 16
/// bits.
///
/// The tile offsets are whole pixels, so geometry lands on the same pixel
/// grid in every tile. An image of one tile (up to `tile` a side) is byte
/// for byte the render of one surface; with more tiles, anti-aliased edge
/// pixels differ slightly, because Skia chops path edges at each tile's
/// bounds before scan conversion (`tiled_rendering_matches_one_surface`
/// bounds the difference). Labels are placed once, when the display list
/// is built, so every tile draws the same placement.
///
/// `sink` returns `false` to stop; the result is then `Ok(false)`, and
/// `Ok(true)` once every strip was delivered. An image without area is
/// refused with [`RenderError::Surface`].
pub fn render_tiled(
    dl: &DisplayList,
    pixels_per_point: f64,
    pixels: (u32, u32),
    background: Option<Color>,
    tile: u32,
    sink: &mut dyn FnMut(&Strip) -> Result<bool, RenderError>,
) -> Result<bool, RenderError> {
    let mut strips = StripRenderer::new(
        dl,
        pixels_per_point,
        pixels,
        background,
        tile,
        SampleDepth::Eight,
    )?;
    while let Some(strip) = strips.next_strip()? {
        if !sink(strip)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The strips of a tiled rendering ([`render_tiled`]), drawn one at a time
/// as they are asked for: the pull side, for an encoder that asks for rows
/// ([`write_jpeg`]), and the one that draws 16-bit strips.
pub struct StripRenderer<'a> {
    dl: &'a DisplayList,
    scale: f32,
    width: u32,
    height: u32,
    background: Option<Color>,
    tile: (u32, u32),
    surface: Surface,
    widened: bool,
    strip: Strip,
    next_y: u32,
}

/// Pull source shared by static-IR exports and bounded terrain hydration.
pub trait StripSource {
    fn size(&self) -> (u32, u32);
    fn depth(&self) -> SampleDepth;
    fn current(&self) -> &Strip;
    fn next_strip(&mut self) -> Result<Option<&Strip>, RenderError>;
}
impl StripSource for StripRenderer<'_> {
    fn size(&self) -> (u32, u32) {
        self.size()
    }
    fn depth(&self) -> SampleDepth {
        self.depth()
    }
    fn current(&self) -> &Strip {
        self.current()
    }
    fn next_strip(&mut self) -> Result<Option<&Strip>, RenderError> {
        self.next_strip()
    }
}

/// Replay immutable global IR under a disjoint pixel clip. Terrain ImageItems
/// have already been hydrated by the session worker; this backend performs no
/// source reads. Independent x/y scales preserve physical page rounding.
pub fn render_export_tile(
    dl: &DisplayList,
    pixel_rect: [u32; 4],
    scale: [f64; 2],
    background: Option<Color>,
    depth: SampleDepth,
    control: &carto_terrain::TerrainReadControl,
) -> Result<Strip, RenderError> {
    let [x, y, width, height] = pixel_rect;
    let mut strip = render_export_window(
        dl,
        [f64::from(x), f64::from(y)],
        [width, height],
        scale,
        background,
        depth,
        control,
    )?;
    strip.y = y;
    Ok(strip)
}

/// Draw a proof crop at a fractional display scale while retaining the
/// native origin. The returned rows are local to the requested window.
pub fn render_export_window(
    dl: &DisplayList,
    origin: [f64; 2],
    [width, height]: [u32; 2],
    scale: [f64; 2],
    background: Option<Color>,
    depth: SampleDepth,
    control: &carto_terrain::TerrainReadControl,
) -> Result<Strip, RenderError> {
    if origin
        .iter()
        .any(|v| !v.is_finite() || *v < 0. || *v > f64::from(u32::MAX))
    {
        return Err(RenderError::Surface(width, height));
    }
    let [x, y] = origin;
    let error = |e: carto_terrain::TerrainReadError| RenderError::Build(e.to_string());
    control.check_cancelled().map_err(error)?;
    if width == 0
        || height == 0
        || width > 2048
        || height > 2048
        || scale
            .iter()
            .any(|v| !v.is_finite() || *v <= 0. || *v > f64::from(f32::MAX))
    {
        return Err(RenderError::Surface(width, height));
    }
    let mut surface = match depth {
        SampleDepth::Eight => new_surface(width, height)?,
        SampleDepth::Sixteen => {
            new_surface_16(width, height).ok_or(RenderError::Surface(width, height))?
        }
    };
    let canvas = surface.canvas();
    canvas.translate((-(x as f32), -(y as f32)));
    canvas.scale((scale[0] as f32, scale[1] as f32));
    draw(canvas, dl, background);
    control.check_cancelled().map_err(error)?;
    let row = width as usize * depth.bytes_per_pixel();
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(row * height as usize)
        .map_err(|e| RenderError::Build(e.to_string()))?;
    rgba.resize(row * height as usize, 0);
    let info = ImageInfo::new(
        (width as i32, height as i32),
        depth.color_type(),
        AlphaType::Unpremul,
        None,
    );
    if !surface.read_pixels(&info, &mut rgba, row, (0, 0)) {
        return Err(RenderError::Encode);
    }
    Ok(Strip {
        y: 0,
        width,
        height,
        depth,
        rgba,
    })
}

impl<'a> StripRenderer<'a> {
    /// A renderer of `dl` at `pixels_per_point` into `pixels` (width,
    /// height) in tiles of at most `tile` pixels a side, with samples of
    /// `depth`. An image without area is refused with
    /// [`RenderError::Surface`].
    pub fn new(
        dl: &'a DisplayList,
        pixels_per_point: f64,
        pixels: (u32, u32),
        background: Option<Color>,
        tile: u32,
        depth: SampleDepth,
    ) -> Result<Self, RenderError> {
        let (width, height) = pixels;
        if width == 0 || height == 0 {
            return Err(RenderError::Surface(width, height));
        }
        let tile = tile.max(1);
        let (tile_w, tile_h) = (tile.min(width), tile.min(height));
        let (surface, widened) = match depth {
            SampleDepth::Eight => (new_surface(tile_w, tile_h)?, false),
            SampleDepth::Sixteen => match new_surface_16(tile_w, tile_h) {
                Some(surface) => (surface, false),
                None => (new_surface(tile_w, tile_h)?, true),
            },
        };
        Ok(StripRenderer {
            dl,
            scale: pixels_per_point as f32,
            width,
            height,
            background,
            tile: (tile_w, tile_h),
            surface,
            widened,
            strip: Strip {
                y: 0,
                width,
                height: 0,
                depth,
                rgba: Vec::new(),
            },
            next_y: 0,
        })
    }

    /// The image size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The bits per sample of the strips.
    pub fn depth(&self) -> SampleDepth {
        self.strip.depth
    }

    /// Whether 16-bit strips are 8-bit drawings widened (each level `v`
    /// read back as `v × 257`) because Skia's CPU raster refused a 16-bit
    /// surface. The Skia this engine links draws into `R16G16B16A16UNorm`
    /// (`sixteen_bit_strips_keep_sixteen_bits` checks), so this is the
    /// fallback that keeps 16-bit exports working should a Skia stop.
    pub fn widened(&self) -> bool {
        self.widened
    }

    /// Draw the next strip, top to bottom; `None` after the last.
    pub fn next_strip(&mut self) -> Result<Option<&Strip>, RenderError> {
        let y = self.next_y;
        if y >= self.height {
            return Ok(None);
        }
        let (tile_w, tile_h) = self.tile;
        let depth = self.strip.depth;
        let pixel = depth.bytes_per_pixel();
        let row_bytes = self.width as usize * pixel;
        let strip_h = tile_h.min(self.height - y);
        self.strip.y = y;
        self.strip.height = strip_h;
        self.strip.rgba.resize(row_bytes * strip_h as usize, 0);
        let mut x = 0;
        while x < self.width {
            let w = tile_w.min(self.width - x);
            let canvas = self.surface.canvas();
            canvas.save();
            canvas.reset_matrix();
            canvas.translate((-(x as f32), -(y as f32)));
            canvas.scale((self.scale, self.scale));
            draw(canvas, self.dl, self.background);
            canvas.restore();
            let info = ImageInfo::new(
                (w as i32, strip_h as i32),
                depth.color_type(),
                AlphaType::Unpremul,
                None,
            );
            let start = x as usize * pixel;
            if !self
                .surface
                .read_pixels(&info, &mut self.strip.rgba[start..], row_bytes, (0, 0))
            {
                return Err(RenderError::Encode);
            }
            x += w;
        }
        self.next_y = y + strip_h;
        Ok(Some(&self.strip))
    }

    /// The strip [`next_strip`](Self::next_strip) drew last (no rows
    /// before the first).
    pub fn current(&self) -> &Strip {
        &self.strip
    }
}

/// A 16-bit tile surface, or `None` where Skia's CPU raster refuses one.
fn new_surface_16(width: u32, height: u32) -> Option<Surface> {
    let info = ImageInfo::new(
        (width as i32, height as i32),
        ColorType::R16G16B16A16UNorm,
        AlphaType::Premul,
        None,
    );
    surfaces::raster(&info, None, None)
}

/// Largest JPEG side, in pixels: the format's 16-bit size fields.
pub const JPEG_MAX_SIDE: u32 = 65_535;

/// Why [`write_jpeg`] failed.
#[derive(Debug, thiserror::Error)]
pub enum JpegError {
    #[error(transparent)]
    Render(#[from] RenderError),
    #[error(transparent)]
    Write(#[from] std::io::Error),
}

/// Encode the strips of `strips` (8-bit) as a baseline JPEG to `out`, at
/// `quality` (1–100) with `dpi` in the JFIF header, holding no more than
/// one strip: `jpeg-encoder` asks for rows top to bottom, one row of MCUs
/// (8 or 16 pixel rows) at a time, interleaved and with its standard
/// Huffman tables (optimized tables or a progressive scan would make it
/// hold the whole image), and each strip is drawn when the encoder reaches
/// it. Below quality 90 chroma is subsampled 4:2:0, as libjpeg does by
/// default. Alpha is dropped: draw on an opaque background.
///
/// `step` hears each strip as it is drawn and returns `false` to stop;
/// the result is then `Ok(false)`, with what was written so far left in
/// `out`, and `Ok(true)` once the image is complete and `out` flushed.
pub fn write_jpeg<W: Write>(
    strips: &mut dyn StripSource,
    out: W,
    quality: u8,
    dpi: f64,
    step: &mut dyn FnMut(&Strip) -> bool,
) -> Result<bool, JpegError> {
    let (width, height) = strips.size();
    if width > JPEG_MAX_SIDE || height > JPEG_MAX_SIDE || strips.depth() != SampleDepth::Eight {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "a JPEG has 8 bits a sample and at most {JPEG_MAX_SIDE} pixels a side, \
                 not {width} × {height} at {} bits",
                strips.depth().bits()
            ),
        )
        .into());
    }
    let stopped = Rc::new(Cell::new(false));
    let mut out = Stoppable {
        inner: out,
        stopped: stopped.clone(),
    };
    let rows = JpegRows {
        width: width as u16,
        height: height as u16,
        pull: RefCell::new(Pull {
            strips,
            step,
            stopped: stopped.clone(),
            failure: None,
        }),
    };
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    let dpi = dpi.round().clamp(1.0, f64::from(u16::MAX)) as u16;
    encoder.set_density(jpeg_encoder::PixelDensity::dpi(dpi));
    let encoded = encoder.encode_image(&rows);
    if let Some(e) = rows.pull.into_inner().failure {
        return Err(e.into());
    }
    if stopped.get() {
        return Ok(false);
    }
    match encoded {
        Ok(()) => {
            out.inner.flush()?;
            Ok(true)
        }
        Err(jpeg_encoder::EncodingError::IoError(e)) => Err(e.into()),
        Err(e) => Err(std::io::Error::other(e.to_string()).into()),
    }
}

/// The writer under the JPEG encoder: it fails every write once the rows
/// stopped, so that the encoder, which cannot be told, stops too.
struct Stoppable<W> {
    inner: W,
    stopped: Rc<Cell<bool>>,
}

impl<W: Write> Write for Stoppable<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.stopped.get() {
            return Err(std::io::Error::other("the JPEG export stopped"));
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// The rows of a [`StripRenderer`] as `jpeg-encoder` asks for them.
struct JpegRows<'r, 's> {
    width: u16,
    height: u16,
    pull: RefCell<Pull<'r, 's>>,
}

struct Pull<'r, 's> {
    strips: &'r mut dyn StripSource,
    step: &'s mut dyn FnMut(&Strip) -> bool,
    stopped: Rc<Cell<bool>>,
    failure: Option<RenderError>,
}

impl Pull<'_, '_> {
    /// The strip holding row `y`, drawn when the encoder first reaches it;
    /// `None` once stopped.
    fn strip_for(&mut self, y: u32) -> Option<&Strip> {
        loop {
            if self.stopped.get() {
                return None;
            }
            let s = self.strips.current();
            if (s.y..s.y + s.height).contains(&y) {
                return Some(self.strips.current());
            }
            match self.strips.next_strip() {
                Ok(Some(strip)) => {
                    if !(self.step)(strip) {
                        self.stopped.set(true);
                    }
                }
                Ok(None) => self.stopped.set(true),
                Err(e) => {
                    self.failure = Some(e);
                    self.stopped.set(true);
                }
            }
        }
    }
}

impl jpeg_encoder::ImageBuffer for &JpegRows<'_, '_> {
    fn get_jpeg_color_type(&self) -> jpeg_encoder::JpegColorType {
        jpeg_encoder::JpegColorType::Ycbcr
    }

    fn width(&self) -> u16 {
        self.width
    }

    fn height(&self) -> u16 {
        self.height
    }

    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        let mut pull = self.pull.borrow_mut();
        let width = usize::from(self.width);
        let Some(strip) = pull.strip_for(u32::from(y)) else {
            // Stopped: the writer refuses what the encoder makes of these.
            for b in buffers.iter_mut().take(3) {
                b.extend(std::iter::repeat_n(0, width));
            }
            return;
        };
        let start = (u32::from(y) - strip.y) as usize * width * 4;
        for p in strip.rgba[start..start + width * 4].chunks_exact(4) {
            let (luma, cb, cr) = jpeg_encoder::rgb_to_ycbcr(p[0], p[1], p[2]);
            buffers[0].push(luma);
            buffers[1].push(cb);
            buffers[2].push(cr);
        }
    }
}

/// A PNG written strip by strip with the `png` crate's streaming encoder:
/// RGBA8, or RGB8 when `alpha` is off (the strips' alpha is then dropped).
/// Strips come top to bottom, as [`render_tiled`] delivers them;
/// [`finish`](Self::finish) completes the image and hands the writer back.
pub struct PngWriter<W: Write + 'static> {
    stream: png::StreamWriter<'static, Shared<W>>,
    out: Shared<W>,
    alpha: bool,
    row: Vec<u8>,
}

/// The writer under a [`PngWriter`]: the encoder owns one handle, the
/// `PngWriter` the other, so that the writer comes back after the encoder
/// (which writes the last chunk when dropped) is gone.
struct Shared<W>(Rc<RefCell<W>>);

impl<W: Write> Write for Shared<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

impl<W: Write + 'static> PngWriter<W> {
    /// Store `dpi` as square-pixel pHYs metadata. PNG uses integer pixels
    /// per metre, so resolution is rounded and clamped to that range.
    pub fn new(out: W, width: u32, height: u32, alpha: bool, dpi: f64) -> std::io::Result<Self> {
        if !(dpi.is_finite() && dpi > 0.0) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "PNG resolution must be a positive finite number of dots per inch",
            ));
        }
        let out = Rc::new(RefCell::new(out));
        let mut encoder = png::Encoder::new(Shared(out.clone()), width, height);
        encoder.set_color(if alpha {
            png::ColorType::Rgba
        } else {
            png::ColorType::Rgb
        });
        encoder.set_depth(png::BitDepth::Eight);
        let pixels_per_metre = (dpi / 0.0254).round().clamp(1.0, f64::from(u32::MAX)) as u32;
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: pixels_per_metre,
            yppu: pixels_per_metre,
            unit: png::Unit::Meter,
        }));
        let stream = encoder
            .write_header()
            .and_then(|w| w.into_stream_writer())
            .map_err(png_io)?;
        Ok(PngWriter {
            stream,
            out: Shared(out),
            alpha,
            row: Vec::new(),
        })
    }

    pub fn write_strip(&mut self, strip: &Strip) -> std::io::Result<()> {
        if self.alpha {
            return self.stream.write_all(&strip.rgba);
        }
        for row in strip.rgba.chunks_exact(strip.width as usize * 4) {
            self.row.clear();
            self.row
                .extend(row.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
            self.stream.write_all(&self.row)?;
        }
        Ok(())
    }

    /// Write the end of the image and return the writer, flushed. Fails
    /// when rows are missing.
    pub fn finish(self) -> std::io::Result<W> {
        // The stream writes the image data's last chunk; the encoder it
        // owns writes IEND as it is dropped, here.
        self.stream.finish().map_err(png_io)?;
        let out = Rc::try_unwrap(self.out.0)
            .map_err(|_| std::io::Error::other("the PNG encoder outlived its stream"))?;
        let mut out = out.into_inner();
        out.flush()?;
        Ok(out)
    }
}

fn png_io(e: png::EncodingError) -> std::io::Error {
    match e {
        png::EncodingError::IoError(e) => e,
        e => std::io::Error::other(e),
    }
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
    with_matte(canvas, &dl.root, background, || {
        draw_group(canvas, &dl.root)
    });
}

/// The root matte sits behind erased map pixels, like a page behind a frame.
pub(crate) fn with_matte(
    canvas: &Canvas,
    root: &Group,
    background: Option<Color>,
    draw: impl FnOnce(),
) {
    if background.is_some_and(|color| color.a > 0) && root.erases_backdrop() {
        let count = canvas.save_layer(&SaveLayerRec::default());
        draw();
        canvas.restore_to_count(count);
    } else {
        draw();
    }
}

fn draw_group(canvas: &Canvas, g: &Group) {
    draw_group_with(canvas, g, Markers::AsPaths, &mut |_| None);
}

/// One normal source-over image has no siblings to blend with. Its clip can
/// apply directly to the draw, avoiding a separate MSAA layer per terrain frame.
/// Keep the clip itself (including its transformed antialiased edge). All other
/// isolation semantics, including masks and knockouts, stay in force. GPU
/// admission must follow the same decision as the actual canvas.
pub(crate) fn needs_layer(g: &Group) -> bool {
    let single_terrain = g.clip.is_some()
        && g.opacity == 1.
        && g.blend == BlendMode::Normal
        && g.mask.is_none()
        && g.effects.is_empty()
        && matches!(g.items.as_slice(), [Item::Image(image)] if image.rgba.has_owner());
    g.knockout || (g.isolates() && !single_terrain)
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
    // The group's own space: its clip and items are in it (`Group::transform`).
    // The identity is skipped, so untransformed lists draw exactly as before.
    if g.is_transformed() {
        canvas.concat(&sk_matrix(&g.transform));
    }
    // The clip applies to the group's composite, which also bounds the layer.
    if let Some(clip) = &g.clip {
        canvas.clip_path(&sk_path(clip), ClipOp::Intersect, true);
    }
    // An isolated group (see `Group::clip`) is drawn into a layer of its own,
    // then composited with its opacity and blend mode, through its effects'
    // image filter (#885, `crate::effects`). The layer has no bounds: Skia
    // grows it by the filter's reach, so a tile draws the halo of what lies
    // outside it. A mask (#882) isolates its group too.
    let isolated = needs_layer(g);
    // Whether the effects have a layer inside the group's, under its mask.
    let mut effects_layer = false;
    if isolated {
        let mut paint = SkPaint::default();
        paint.set_alpha_f(g.opacity.clamp(0.0, 1.0));
        paint.set_blend_mode(if g.knockout {
            skia_safe::BlendMode::DstOut
        } else {
            sk_blend(g.blend)
        });
        if !g.effects.is_empty() {
            // The CPU blur is sized to the device pixels it draws in; a GPU
            // canvas, or a picture being recorded (no pixels, replayed at a
            // scale not known yet), gets σ as it is.
            let on_cpu = canvas.recording_context().is_none()
                && canvas.image_info().color_type() != skia_safe::ColorType::Unknown;
            let cpu_scale = on_cpu.then(|| {
                let m = canvas.local_to_device_as_3x3();
                [m.scale_x().hypot(m.skew_y()), m.skew_x().hypot(m.scale_y())]
            });
            if let Some(filter) = crate::effects::image_filter(&g.effects, cpu_scale) {
                // A masked group's effects apply before its mask, as SVG's
                // `filter` does before its `mask`: the items are filtered
                // in a layer of their own, which the mask then cuts in the
                // group's layer. Unmasked, the group's layer filters them.
                if g.mask.is_some() {
                    canvas.save_layer(&SaveLayerRec::default().paint(&paint));
                    paint = SkPaint::default();
                    effects_layer = true;
                }
                paint.set_image_filter(filter);
            }
        }
        canvas.save_layer(&SaveLayerRec::default().paint(&paint));
    }
    match picture(g) {
        Some(p) => {
            canvas.draw_picture(&p, None, None);
        }
        None => draw_item_list(canvas, &g.items, markers, picture),
    }
    // After the picture, so a cached group is masked too; after its
    // effects' layer, so the mask cuts their halo as well.
    if let Some(mask) = &g.mask {
        if effects_layer {
            canvas.restore();
        }
        draw_mask(canvas, mask, markers, picture);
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
    // A gradient in scene units differs from marker to marker; one across
    // each marker's bounds is the same on every sprite.
    let in_points = |paint: Option<&Paint>| {
        paint
            .and_then(|p| p.gradient.as_ref())
            .is_some_and(|g| g.units != GradientUnits::Bounds)
    };
    if in_points(first.fill.as_ref()) || in_points(first.stroke.as_ref().map(|s| &s.paint)) {
        return None;
    }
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
    let stroke = item.stroke.as_ref().filter(|s| s.is_drawn());
    let gradients = item.fill.iter().chain(stroke.map(|s| &s.paint));
    let bounds = if gradients.into_iter().any(|p| p.gradient.is_some()) {
        item.path.bounds()
    } else {
        None
    };
    if let Some(fill) = &item.fill {
        let mut paint = SkPaint::default();
        paint.set_anti_alias(true);
        paint.set_style(PaintStyle::Fill);
        set_paint(&mut paint, fill, bounds);
        canvas.draw_path(&path, &paint);
    }
    // A zero width would be Skia's hairline; the IR draws no line instead.
    if let Some(stroke) = stroke {
        let mut paint = stroke_shape_paint(stroke);
        set_paint(&mut paint, &stroke.paint, bounds);
        canvas.draw_path(&path, &paint);
    }
}

pub(crate) fn stroke_shape_paint(stroke: &carto_core::display_list::Stroke) -> SkPaint {
    let mut paint = SkPaint::default();
    paint.set_anti_alias(true);
    paint.set_style(PaintStyle::Stroke);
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
    paint
}

/// Paint with `p`'s gradient where it applies to an item with `bounds`
/// ([`Paint::gradient_for`]), else with its colour.
fn set_paint(paint: &mut SkPaint, p: &Paint, bounds: Option<[f32; 4]>) {
    paint.set_color(sk_color(p.color));
    if let Some(pattern) = &p.pattern {
        let i = ImageItem {
            width: pattern.image.width,
            height: pattern.image.height,
            rgba: pattern.image.rgba.clone().into(),
            dest: [0.0; 4],
        };
        if let Some(image) = sk_image(&i) {
            let mut placement = sk_matrix(&pattern.origin.matrix());
            placement.pre_scale((pattern.scale, pattern.scale), None);
            paint.set_shader(image.to_shader(
                (TileMode::Repeat, TileMode::Repeat),
                SamplingOptions::new(FilterMode::Nearest, MipmapMode::None),
                &placement,
            ));
            return;
        }
    }
    if let Some(shader) = p
        .gradient_for(bounds)
        .and_then(|g| gradient_shader(g, bounds))
    {
        // The shader's colours carry their own alpha.
        paint.set_alpha(255);
        paint.set_shader(shader);
    }
}

/// `g` as a Skia shader. A gradient in [`GradientUnits::Bounds`] is made
/// in the unit square and mapped onto `bounds` by its local matrix, as SVG
/// maps `objectBoundingBox`. Skia's defaults match SVG's: the end colours
/// continue past the ends (clamp, `spreadMethod="pad"`), and colours are
/// interpolated unpremultiplied.
pub(crate) fn gradient_shader(g: &Gradient, bounds: Option<[f32; 4]>) -> Option<Shader> {
    let colors: Vec<Color4f> = g
        .stops
        .iter()
        .map(|s| Color4f::from(sk_color(s.color)))
        .collect();
    let offsets: Vec<f32> = g.stops.iter().map(|s| s.offset).collect();
    let colors = gradient::Colors::new(&colors, Some(&offsets), TileMode::Clamp, None);
    let skia = gradient::Gradient::new(colors, gradient::Interpolation::default());
    let matrix = match g.units {
        GradientUnits::Points => None,
        GradientUnits::TransformedPoints(t) => Some(sk_matrix(&t.matrix())),
        GradientUnits::Bounds => {
            let [x0, y0, x1, y1] = bounds?;
            let mut m = Matrix::translate((x0, y0));
            m.pre_scale((x1 - x0, y1 - y0), None);
            Some(m)
        }
    };
    match g.kind {
        GradientKind::Linear { start, end } => gradient::shaders::linear_gradient(
            ((start[0], start[1]), (end[0], end[1])),
            &skia,
            matrix.as_ref(),
        ),
        GradientKind::Radial { center, radius } => gradient::shaders::radial_gradient(
            ((center[0], center[1]), radius),
            &skia,
            matrix.as_ref(),
        ),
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
        // Bilinear: a raster layer's image has two samples a point
        // (`raster_layer`), which a nearest pick would alias at one pixel
        // a point, differently on the CPU and on Metal.
        let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
        canvas.draw_image_rect_with_sampling_options(&image, None, dest, sampling, &paint);
    }
}

/// The item's pixels as a Skia image; `None` when they do not form one (an
/// empty image, or fewer bytes than its size needs).
pub(crate) fn sk_image(i: &ImageItem) -> Option<Image> {
    crate::image_resource::image(i)
}

/// Skia's matrix of an IR transform `[a, b, c, d, e, f]`
/// (`x' = a·x + c·y + e`, `y' = b·x + d·y + f`).
pub(crate) fn sk_matrix(t: &[f32; 6]) -> Matrix {
    let [a, b, c, d, e, f] = *t;
    Matrix::new_all(a, c, e, b, d, f, 0.0, 0.0, 1.0)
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

pub(crate) fn sk_blend(b: BlendMode) -> SkBlend {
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

/// Mask what is drawn in the current layer, a masked group's content, by
/// `mask` (#882): its items are drawn into a layer of their own that is
/// composited onto the content with `DstIn`, which keeps each content pixel
/// by the mask layer's alpha. The layer paint's colour filter turns the
/// mask's drawing into that alpha first: its luminance times its alpha
/// ([`MaskKind::Luminance`], Skia's luma filter, as SVG's luminance mask)
/// or its alpha ([`MaskKind::Alpha`]), then `1 − alpha` when inverted. The
/// filter covers the whole layer, transparent pixels included, so where
/// a clipping mask draws nothing its value is 0, and 1 inverted. A mask
/// that does not clip is drawn over opaque white, whose value is 1.
fn draw_mask(
    canvas: &Canvas,
    mask: &Mask,
    markers: Markers,
    picture: &mut dyn FnMut(&Group) -> Option<Picture>,
) {
    let mut paint = SkPaint::default();
    paint.set_blend_mode(SkBlend::DstIn);
    if let Some(filter) = mask_filter(mask) {
        paint.set_color_filter(filter);
    }
    canvas.save_layer(&SaveLayerRec::default().paint(&paint));
    if !mask.clip {
        canvas.draw_color(skia_safe::Color::WHITE, SkBlend::SrcOver);
    }
    draw_item_list(canvas, &mask.items, markers, picture);
    canvas.restore();
}

/// The colour filter that makes a mask layer's alpha its value (see
/// [`draw_mask`]); `None` for a plain alpha mask, whose alpha it is.
fn mask_filter(mask: &Mask) -> Option<skia_safe::ColorFilter> {
    use skia_safe::color_filters;
    // A' = 1 − A; colour unchanged (it no longer matters under DstIn).
    #[rustfmt::skip]
    let invert = mask.invert.then(|| {
        color_filters::matrix_row_major(
            &[
                1.0, 0.0, 0.0, 0.0, 0.0,
                0.0, 1.0, 0.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 0.0, -1.0, 1.0,
            ],
            None,
        )
    });
    match mask.kind {
        MaskKind::Luminance => {
            let luma = skia_safe::luma_color_filter::new();
            match invert {
                Some(invert) => invert.composed(luma),
                None => Some(luma),
            }
        }
        MaskKind::Alpha => invert,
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

    fn two_stops(from: Color, to: Color) -> Vec<carto_core::display_list::GradientStop> {
        use carto_core::display_list::GradientStop;
        vec![
            GradientStop {
                offset: 0.0,
                color: from,
            },
            GradientStop {
                offset: 1.0,
                color: to,
            },
        ]
    }

    fn gradient_scene(items: Vec<PathItem>) -> DisplayList {
        let mut root = Group::default();
        for item in items {
            root.push(Item::Path(item));
        }
        DisplayList {
            root,
            ..Default::default()
        }
    }

    /// A gradient spans each item's bounding box: bottom to top at 90°,
    /// from the centre out when radial, and in points when asked.
    #[test]
    fn gradients_fill_each_items_bounds() {
        let (red, blue) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));
        let square =
            |x: f32| Path::polygon(&[[x, 0.0], [x + 32.0, 0.0], [x + 32.0, 32.0], [x, 32.0]]);
        let linear = Paint {
            tagged: None,
            overprint: false,
            pattern: None,
            color: Color::BLACK,
            gradient: Some(Box::new(Gradient::linear_at_angle(
                90.0,
                two_stops(red, blue),
            ))),
        };
        let radial = Paint {
            tagged: None,
            overprint: false,
            pattern: None,
            color: Color::BLACK,
            gradient: Some(Box::new(Gradient::radial_in_bounds(two_stops(red, blue)))),
        };
        let fill = |path, paint: &Paint| PathItem {
            path,
            fill: Some(paint.clone()),
            stroke: None,
            feature: None,
        };
        let dl = gradient_scene(vec![
            fill(square(0.0), &linear),
            fill(square(32.0), &radial),
        ]);
        let buf = render_rgba(&dl, 64, 32, Some(Color::WHITE)).unwrap();
        let near = |p: [u8; 4], c: [u8; 3], tol: u8| {
            p[..3].iter().zip(c).all(|(a, b)| a.abs_diff(b) <= tol)
        };
        // Pixel centres sit half a pixel in: 1/64 of the way at either end.
        assert!(
            near(pixel(&buf, 64, 16, 31), [251, 0, 4], 2),
            "{:?}",
            pixel(&buf, 64, 16, 31)
        );
        assert!(
            near(pixel(&buf, 64, 16, 0), [4, 0, 251], 2),
            "{:?}",
            pixel(&buf, 64, 16, 0)
        );
        assert!(
            near(pixel(&buf, 64, 16, 16), [131, 0, 124], 3),
            "{:?}",
            pixel(&buf, 64, 16, 16)
        );
        // The second square's centre is red, its sides blue.
        assert!(
            near(pixel(&buf, 64, 48, 16), [255, 0, 0], 12),
            "{:?}",
            pixel(&buf, 64, 48, 16)
        );
        assert!(
            near(pixel(&buf, 64, 32, 16), [0, 0, 255], 12),
            "{:?}",
            pixel(&buf, 64, 32, 16)
        );

        // The same gradient in points across the whole 64 pt: the left
        // square only gets its first half.
        let mut points = Gradient::linear_at_angle(0.0, two_stops(red, blue));
        points.units = GradientUnits::Points;
        points.kind = GradientKind::Linear {
            start: [0.0, 0.0],
            end: [64.0, 0.0],
        };
        let paint = Paint {
            tagged: None,
            overprint: false,
            pattern: None,
            color: Color::BLACK,
            gradient: Some(Box::new(points)),
        };
        let dl = gradient_scene(vec![fill(square(0.0), &paint), fill(square(32.0), &paint)]);
        let buf = render_rgba(&dl, 64, 32, Some(Color::WHITE)).unwrap();
        assert!(
            near(pixel(&buf, 64, 31, 16), [130, 0, 125], 3),
            "{:?}",
            pixel(&buf, 64, 31, 16)
        );
        assert!(
            near(pixel(&buf, 64, 63, 16), [2, 0, 253], 2),
            "{:?}",
            pixel(&buf, 64, 63, 16)
        );
    }

    /// A gradient stroke follows the line's box; a horizontal line has no
    /// height, so it is drawn in the paint's colour, as SVG does.
    #[test]
    fn gradient_strokes_and_their_fallback() {
        let (red, blue) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));
        let paint = Paint {
            tagged: None,
            overprint: false,
            pattern: None,
            color: Color::rgb(0, 255, 0),
            gradient: Some(Box::new(Gradient::linear_at_angle(
                0.0,
                two_stops(red, blue),
            ))),
        };
        let line = |points: &[[f32; 2]]| PathItem {
            path: Path::polyline(points),
            fill: None,
            stroke: Some(Stroke {
                paint: paint.clone(),
                ..Stroke::new(Color::BLACK, 4.0)
            }),
            feature: None,
        };
        let dl = gradient_scene(vec![
            line(&[[0.0, 4.0], [32.0, 4.0]]),
            line(&[[0.0, 16.0], [64.0, 28.0]]),
        ]);
        let buf = render_rgba(&dl, 64, 32, Some(Color::WHITE)).unwrap();
        assert_eq!(
            pixel(&buf, 64, 16, 4),
            [0, 255, 0, 255],
            "the fallback colour"
        );
        let left = pixel(&buf, 64, 4, 17);
        let right = pixel(&buf, 64, 60, 27);
        assert!(left[0] > 200 && left[2] < 50, "{left:?}");
        assert!(right[2] > 200 && right[0] < 50, "{right:?}");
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

    /// A 320×200 point scene with what can differ at a tile seam: fills
    /// and dashed strokes across seams, a clipped group drawn through a
    /// layer, markers, and haloed curved text.
    fn seam_scene() -> DisplayList {
        let mut root = Group::default();
        root.push(Item::Path(PathItem {
            path: Path::polygon(&[[10.3, 12.7], [300.1, 20.5], [250.9, 190.2], [30.4, 170.6]]),
            fill: Some(Color::rgb(0xcf, 0xd8, 0xdc).into()),
            stroke: Some(Stroke::new(Color::rgb(0x45, 0x5a, 0x64), 1.3)),
            feature: None,
        }));
        root.push(Item::Path(PathItem {
            path: Path::polyline(&[[0.0, 100.0], [77.7, 15.2], [160.5, 180.1], [319.0, 33.3]]),
            fill: None,
            stroke: Some(Stroke {
                dash: Some(vec![6.0, 3.5]),
                ..Stroke::new(Color::rgb(200, 30, 30), 2.7)
            }),
            feature: None,
        }));
        let mut clipped = Group {
            clip: Some(Path::circle(170.0, 100.0, 47.3)),
            opacity: 0.6,
            blend: BlendMode::Multiply,
            ..Default::default()
        };
        for i in 0..12 {
            let c = 120.0 + 9.1 * i as f32;
            clipped.push(Item::Path(PathItem {
                path: Path::circle(c, 60.0 + 7.3 * i as f32, 3.0),
                fill: Some(Color::rgb(30, 90, 200).into()),
                stroke: None,
                feature: None,
            }));
        }
        root.push(Item::Group(clipped));
        root.push(Item::Text(sea_on_arc([160.0, 150.0], 90.0)));
        DisplayList {
            root,
            ..Default::default()
        }
    }

    /// `dl` drawn at `scale` on one surface of `width`×`height` pixels.
    fn single_surface(dl: &DisplayList, scale: f32, width: u32, height: u32) -> Vec<u8> {
        let mut surface = new_surface(width, height).unwrap();
        surface.canvas().scale((scale, scale));
        draw(surface.canvas(), dl, None);
        let info = ImageInfo::new(
            (width as i32, height as i32),
            ColorType::RGBA8888,
            AlphaType::Unpremul,
            None,
        );
        let mut buf = vec![0u8; (width * height * 4) as usize];
        assert!(surface.read_pixels(&info, &mut buf, (width * 4) as usize, (0, 0)));
        buf
    }

    /// The tiles' strips, joined.
    fn tiled(dl: &DisplayList, scale: f64, width: u32, height: u32, tile: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut next_y = 0;
        let done = render_tiled(dl, scale, (width, height), None, tile, &mut |strip| {
            assert_eq!((strip.y, strip.width), (next_y, width));
            assert!(strip.height <= tile);
            next_y += strip.height;
            out.extend_from_slice(&strip.rgba);
            Ok(true)
        })
        .unwrap();
        assert!(done);
        assert_eq!(next_y, height);
        out
    }

    /// Largest difference of a premultiplied channel, 0–255, between two
    /// unpremultiplied RGBA renderings.
    fn max_premultiplied_difference(a: &[u8], b: &[u8]) -> u32 {
        let pm = |p: &[u8], i: usize| u32::from(p[i]) * u32::from(p[3]) / 255;
        a.chunks(4)
            .zip(b.chunks(4))
            .map(|(a, b)| {
                (0..3)
                    .map(|i| pm(a, i).abs_diff(pm(b, i)))
                    .chain([u32::from(a[3]).abs_diff(u32::from(b[3]))])
                    .max()
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0)
    }

    /// One tile is the single-surface rendering, byte for byte. Smaller
    /// tiles are not, and cannot be: Skia's CPU rasterizer chops a path's
    /// edges at the device bounds before scan conversion, so an edge that
    /// crosses a tile's edge is re-quantized with a slightly different
    /// slope, and its anti-aliased pixels (along the whole edge, not only at
    /// the seam) change by up to about 60 of 255 levels. That is accepted
    /// (#23); this test pins it at that size and perceptually far below the
    /// golden-image threshold, at 72 and 144 dpi. A larger difference,
    /// or any difference with one tile, is a regression.
    #[test]
    fn tiled_rendering_matches_one_surface() {
        let dl = seam_scene();
        for scale in [1u32, 2] {
            let (w, h) = (320 * scale, 200 * scale);
            let one = single_surface(&dl, scale as f32, w, h);
            assert!(one.chunks(4).any(|p| p[3] == 0), "transparent paper");
            assert!(one.chunks(4).any(|p| p[3] == 255), "something drawn");
            assert!(
                tiled(&dl, scale.into(), w, h, DEFAULT_TILE) == one,
                "{scale}×: one tile is the single surface"
            );
            for tile in [16, 100, 160] {
                let tiles = tiled(&dl, scale.into(), w, h, tile);
                let max = max_premultiplied_difference(&one, &tiles);
                assert!(max <= 80, "{scale}×, {tile}-px tiles: {max} levels");
                let score = carto_testkit::golden::dssim(&one, &tiles, w, h);
                assert!(
                    score < carto_testkit::golden::THRESHOLD / 4.0,
                    "{scale}×, {tile}-px tiles: dssim {score}"
                );
            }
        }
    }

    #[test]
    fn tiled_rendering_stops_when_the_sink_says_so() {
        let mut strips = 0;
        let done = render_tiled(&seam_scene(), 1.0, (320, 200), None, 64, &mut |_| {
            strips += 1;
            Ok(strips < 2)
        })
        .unwrap();
        assert!(!done);
        assert_eq!(strips, 2);
        assert!(matches!(
            render_tiled(&seam_scene(), 1.0, (0, 200), None, 64, &mut |_| Ok(true)),
            Err(RenderError::Surface(0, 200))
        ));
    }

    /// The seam scene with a half-transparent black square over white
    /// paper at its top left, whose grey is 0.5 of white at 16 bits.
    fn half_grey_scene() -> DisplayList {
        let mut dl = seam_scene();
        let mut half = Group {
            opacity: 0.5,
            ..Default::default()
        };
        half.push(Item::Path(PathItem {
            path: Path::polygon(&[[0.0, 0.0], [8.0, 0.0], [8.0, 8.0], [0.0, 8.0]]),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: None,
        }));
        dl.root.push(Item::Group(half));
        dl
    }

    /// All strips of `strips`, joined.
    fn all_strips(strips: &mut StripRenderer) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(strip) = strips.next_strip().unwrap() {
            out.extend_from_slice(&strip.rgba);
        }
        out
    }

    /// 16-bit strips come from a 16-bit surface, not a widened 8-bit one
    /// (a 0.5 grey is a level no 8-bit level × 257 makes), and rounded to
    /// 8 bits they are the 8-bit strips but for the rounding of blends.
    #[test]
    fn sixteen_bit_strips_keep_sixteen_bits() {
        let dl = half_grey_scene();
        let (w, h) = (320, 200);
        let paper = Some(Color::WHITE);
        let mut sixteen =
            StripRenderer::new(&dl, 1.0, (w, h), paper, 64, SampleDepth::Sixteen).unwrap();
        assert!(!sixteen.widened(), "Skia draws into R16G16B16A16UNorm");
        let mut samples = Vec::new();
        while let Some(strip) = sixteen.next_strip().unwrap() {
            assert_eq!(strip.depth, SampleDepth::Sixteen);
            assert_eq!(strip.rgba.len(), (w * strip.height * 8) as usize);
            samples.extend(strip.samples16());
        }
        let grey = samples[(4 * w + 4) as usize * 4];
        assert!(
            grey.abs_diff(u16::MAX / 2) <= 8 && grey % 257 != 0,
            "half black over white is {grey}"
        );
        let mut eight =
            StripRenderer::new(&dl, 1.0, (w, h), paper, 64, SampleDepth::Eight).unwrap();
        let eight = all_strips(&mut eight);
        assert_eq!(eight, tiled_on(&dl, paper, 64));
        let narrowed: Vec<u8> = samples
            .iter()
            .map(|&v| ((u32::from(v) + 128) / 257) as u8)
            .collect();
        let max = max_premultiplied_difference(&eight, &narrowed);
        assert!(max <= 2, "{max} levels");
    }

    /// [`tiled`] on `background`.
    fn tiled_on(dl: &DisplayList, background: Option<Color>, tile: u32) -> Vec<u8> {
        let mut out = Vec::new();
        render_tiled(dl, 1.0, (320, 200), background, tile, &mut |strip| {
            out.extend_from_slice(&strip.rgba);
            Ok(true)
        })
        .unwrap();
        out
    }

    /// A writer whose bytes the test can look at while the encoder holds it.
    #[derive(Clone, Default)]
    struct SharedBytes(Rc<RefCell<Vec<u8>>>);

    impl Write for SharedBytes {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A JPEG decoded by GDAL: (width, height, RGBA with alpha 255).
    fn decode_jpeg(bytes: &[u8]) -> (usize, usize, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("decode.jpg");
        std::fs::write(&path, bytes).unwrap();
        let ds = gdal::Dataset::open(&path).unwrap();
        assert_eq!(ds.driver().short_name(), "JPEG");
        let (w, h) = ds.raster_size();
        assert_eq!(ds.raster_count(), 3);
        let bands: Vec<Vec<u8>> = (1..=3)
            .map(|b| {
                let band = ds.rasterband(b).unwrap();
                band.read_as::<u8>((0, 0), (w, h), (w, h), None)
                    .unwrap()
                    .into_shape_and_vec()
                    .1
            })
            .collect();
        let rgba = (0..w * h)
            .flat_map(|i| [bands[0][i], bands[1][i], bands[2][i], 255])
            .collect();
        (w, h, rgba)
    }

    /// A JPEG is encoded as the encoder reaches each strip: when a strip
    /// is drawn, the rows above it are already written, so no more than a
    /// strip is held. It decodes to the picture, and carries the dpi.
    #[test]
    fn jpeg_streams_strip_by_strip() {
        let dl = seam_scene();
        let paper = Some(Color::WHITE);
        let out = SharedBytes::default();
        let mut strips =
            StripRenderer::new(&dl, 1.0, (320, 200), paper, 64, SampleDepth::Eight).unwrap();
        let mut written_at_strip = Vec::new();
        let done = write_jpeg(&mut strips, out.clone(), 95, 144.0, &mut |strip| {
            written_at_strip.push((strip.y, out.0.borrow().len()));
            true
        })
        .unwrap();
        assert!(done);
        assert_eq!(
            written_at_strip.iter().map(|s| s.0).collect::<Vec<_>>(),
            [0, 64, 128, 192]
        );
        // Rows 0–63 hold 4 whole rows of 16-pixel MCUs: all encoded before
        // the second strip is drawn, as the rows before each later one.
        let sizes: Vec<usize> = written_at_strip.iter().map(|s| s.1).collect();
        assert!(sizes.windows(2).all(|w| w[0] < w[1]), "{sizes:?}");
        let bytes = out.0.take();
        assert!(sizes[1] > 1000 && sizes[3] < bytes.len(), "{sizes:?}");
        assert_eq!(&bytes[..2], [0xff, 0xd8]);
        assert_eq!(&bytes[6..11], b"JFIF\0");
        assert_eq!(bytes[13], 1, "density in dots per inch");
        assert_eq!(&bytes[14..18], [0, 144, 0, 144]);

        let (w, h, rgba) = decode_jpeg(&bytes);
        assert_eq!((w, h), (320, 200));
        let reference = render_rgba(&dl, 320, 200, paper).unwrap();
        let score = carto_testkit::golden::dssim(&reference, &rgba, 320, 200);
        assert!(score < carto_testkit::golden::THRESHOLD, "dssim {score}");
    }

    #[test]
    fn jpeg_stops_and_refuses_what_it_cannot_hold() {
        let dl = seam_scene();
        let paper = Some(Color::WHITE);
        let mut strips =
            StripRenderer::new(&dl, 1.0, (320, 200), paper, 64, SampleDepth::Eight).unwrap();
        let mut drawn = 0;
        let done = write_jpeg(&mut strips, Vec::new(), 85, 72.0, &mut |_| {
            drawn += 1;
            drawn < 2
        })
        .unwrap();
        assert!(!done);
        assert_eq!(drawn, 2, "no strip after the stop");

        for (size, depth) in [
            ((JPEG_MAX_SIDE + 1, 8), SampleDepth::Eight),
            ((16, 16), SampleDepth::Sixteen),
        ] {
            let mut strips = StripRenderer::new(&dl, 1.0, size, paper, 64, depth).unwrap();
            let err = write_jpeg(&mut strips, Vec::new(), 85, 72.0, &mut |_| true).unwrap_err();
            assert!(matches!(err, JpegError::Write(_)), "{err}");
        }
    }

    /// Decoded with the `png` crate: (colour type, pixels as RGBA).
    fn decode(png: &[u8]) -> (png::ColorType, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        let rgba = match info.color_type {
            png::ColorType::Rgb => buf
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            _ => buf,
        };
        (info.color_type, rgba)
    }

    /// An opaque background gives an RGB PNG, none an RGBA one, each with
    /// the pixels `render_rgba` draws.
    #[test]
    fn png_is_rgb_on_paper_and_rgba_without() {
        let dl = seam_scene();
        for (background, color_type) in [
            (Some(Color::WHITE), png::ColorType::Rgb),
            (None, png::ColorType::Rgba),
        ] {
            let (ty, pixels) = decode(&render_png(&dl, 320, 200, background).unwrap());
            assert_eq!(ty, color_type);
            assert!(pixels == render_rgba(&dl, 320, 200, background).unwrap());
        }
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
