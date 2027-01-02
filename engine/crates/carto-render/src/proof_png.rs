//! A native-resolution page proof in display-list paint order. The caller
//! hydrates one guarded plate window at a time and owns the unpublished file.
use crate::{RenderError, SampleDepth, Strip, has_alpha, raster::render_export_tile};
use carto_core::{
    Color,
    art::transform::{Affine, compose, scaling},
    display_list::{DisplayList, Effect, Group, Item},
};
use carto_terrain::{TerrainReadControl, TerrainReadError};
use std::io::{self, Write};

#[cfg(test)]
mod tests;

const TILE_WIDTH: u32 = 1024;
const STRIP_HEIGHT: u32 = 256;
const STRIP_LIMIT: usize = 16 << 20;
// Plate resampling and CPU antialiasing get real neighbouring pixels across
// every internal boundary. Skia separately grows isolated layers by their
// filters' reach, with the complete vector artwork available on every draw.
const GUARD: u32 = 8;

#[derive(Clone, Copy, Debug)]
pub struct ProofPng {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    /// Straight-alpha sRGB over this matte, or transparent paper with None.
    pub background: Option<Color>,
}

fn failure(reason: impl std::fmt::Display) -> RenderError {
    RenderError::Build(format!("Could not write the PNG proof. {reason}"))
}

/// Upper allowance for overlapping CPU isolation, mask and filter surfaces.
/// Siblings finish in order. Include neighbours needed by inner shadows too,
/// whose visible bounds alone do not reveal the filter's input radius.
fn layer_bytes(group: &Group, parent: Affine, size: [u64; 2]) -> u64 {
    let world = compose(&parent, &group.transform.map(f64::from));
    let [a, b, c, d, ..] = world;
    let scale = (a.abs() + c.abs())
        .max(b.abs() + d.abs())
        .max(a.hypot(b))
        .max(c.hypot(d));
    let mut margin = 0.;
    for effect in &group.effects {
        let (sigma, spread, [x, y]) = match *effect {
            Effect::Blur { sigma } => (sigma, 0., [0.; 2]),
            Effect::DropShadow { offset, sigma, .. } => (sigma, 0., offset),
            Effect::EdgeLight {
                spread,
                offset,
                sigma,
                ..
            } => (sigma, spread, offset),
        };
        // Two CPU kernels can split the requested variance. Five sigma
        // covers the sum of both three-sigma radii plus rounding slack.
        margin += 3. + scale * f64::from(5. * sigma + spread + x.abs().max(y.abs()));
    }
    if !margin.is_finite() {
        return u64::MAX;
    }
    let extent = (margin.ceil() as u64).saturating_mul(2);
    let size = size.map(|n| n.saturating_add(extent));
    let layers = u64::from(group.isolates() || group.knockout)
        + u64::from(group.mask.is_some()) * 2
        + group.effects.len() as u64 * 6;
    let nested = group
        .items
        .iter()
        .chain(group.mask.iter().flat_map(|m| &m.items))
        .filter_map(|item| match item {
            Item::Group(child) => Some(layer_bytes(child, world, size)),
            _ => None,
        })
        .max()
        .unwrap_or_default();
    size[0]
        .saturating_mul(size[1])
        .saturating_mul(layers * 4)
        .saturating_add(nested)
}

struct Layout {
    row: usize,
    rows: u32,
    channels: usize,
    bytes: u64,
}

impl ProofPng {
    fn layout(self, root: &Group) -> Result<Layout, RenderError> {
        let Self {
            width,
            height,
            dpi,
            background,
        } = self;
        if !(1..=65_535).contains(&width)
            || !(1..=65_535).contains(&height)
            || !(72..=450).contains(&dpi)
        {
            return Err(failure(
                "Use the prepared sheet dimensions and 72 to 450 ppi.",
            ));
        }
        let channels = if has_alpha(background) { 4 } else { 3 };
        let row = width as usize * channels;
        let rows = height.min(STRIP_HEIGHT).min((STRIP_LIMIT / row) as u32);
        let tile = [
            width.min(TILE_WIDTH + GUARD * 2),
            height.min(rows + GUARD * 2),
        ]
        .map(u64::from);
        let scale = f64::from(dpi) / 72.;
        // One band, three PNG filter rows, deflater and IDAT buffers, draw
        // surface, RGBA readback and a possible knockout matte. The session
        // separately charges each hydrated plate window and the retained IR.
        let bytes = row as u64 * (u64::from(rows) + 3) + (4 << 20) + tile[0] * tile[1] * 12;
        Ok(Layout {
            row,
            rows,
            channels,
            bytes: bytes.saturating_add(layer_bytes(root, scaling(scale, scale), tile)),
        })
    }

    fn guarded(self, [x, y, w, h]: [u32; 4]) -> [u32; 4] {
        let left = x.saturating_sub(GUARD);
        let top = y.saturating_sub(GUARD);
        [
            left,
            top,
            self.width.min(x + w + GUARD) - left,
            self.height.min(y + h + GUARD) - top,
        ]
    }
}

impl Layout {
    /// Copy only disjoint centres. Never blend overlapping guards twice.
    fn place(
        &self,
        band: &mut [u8],
        tile: Strip,
        [x, y, w, h]: [u32; 4],
        rect: [u32; 4],
    ) -> Result<(), RenderError> {
        let [left, top, width, height] = rect;
        if tile.depth != SampleDepth::Eight
            || (tile.y, tile.width, tile.height) != (top, width, height)
            || tile.rgba.len() != (width * height * 4) as usize
        {
            return Err(failure(
                "The prepared window does not match its requested pixels.",
            ));
        }
        for line in 0..h {
            let start = (((y - top + line) * width + x - left) * 4) as usize;
            let src = &tile.rgba[start..start + w as usize * 4];
            let offset = line as usize * self.row + x as usize * self.channels;
            let dst = &mut band[offset..offset + w as usize * self.channels];
            if self.channels == 4 {
                dst.copy_from_slice(src);
            } else {
                for (rgb, rgba) in dst.chunks_exact_mut(3).zip(src.chunks_exact(4)) {
                    rgb.copy_from_slice(&rgba[..3]);
                }
            }
        }
        Ok(())
    }
}

/// The encoder can finish a buffered IDAT chunk in Drop. Remember every
/// underlying failure, including attempted short writes during teardown,
/// even when no encoder method reports it.
struct Checked<'a, W> {
    out: &'a mut W,
    failed: bool,
}

impl<W: Write> Write for Checked<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::other("The output stream has failed."));
        }
        match self.out.write(buf) {
            Ok(n) if n == buf.len() => Ok(n),
            result => {
                self.failed = true;
                Err(result.err().unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::WriteZero, "Short write to the PNG file.")
                }))
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("The output stream has failed."));
        }
        let result = self.out.flush();
        self.failed = result.is_err();
        result
    }
}

type Draw<'a, E> = dyn FnMut(&DisplayList) -> Result<Strip, E> + 'a;

/// Stream 8-bit tagged sRGB to a private staging writer. The window callback
/// binds the requested full-resolution plate pixels, invokes draw on the
/// same IR and restores the bindings. Only the caller publishes, after
/// checking this result, synchronizing the file and verifying source identity.
/// Progress counts rows passed to the encoder, not publication.
pub fn write<W: Write, E: From<RenderError> + From<TerrainReadError>>(
    out: &mut W,
    list: &mut DisplayList,
    spec: ProofPng,
    control: &TerrainReadControl,
    mut window: impl FnMut(&mut DisplayList, [u32; 4], &mut Draw<'_, E>) -> Result<Strip, E>,
    mut progress: impl FnMut(u32),
) -> Result<(), E> {
    control.check_cancelled()?;
    let layout = spec.layout(&list.root)?;
    let _lease = control.reserve_bytes(layout.bytes)?;
    let length = layout.row * layout.rows as usize;
    let mut band = Vec::new();
    band.try_reserve_exact(length).map_err(failure)?;
    band.resize(length, 0);
    let mut checked = Checked { out, failed: false };
    let mut encoder = png::Encoder::new(&mut checked, spec.width, spec.height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_color(if layout.channels == 4 {
        png::ColorType::Rgba
    } else {
        png::ColorType::Rgb
    });
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder.set_compression(png::Compression::Fast);
    let ppm = (f64::from(spec.dpi) / 0.0254).round() as u32;
    encoder.set_pixel_dims(Some(png::PixelDimensions {
        xppu: ppm,
        yppu: ppm,
        unit: png::Unit::Meter,
    }));
    let mut writer = encoder.write_header().map_err(failure)?;
    let mut stream = writer.stream_writer_with_size(64 << 10).map_err(failure)?;
    let scale = [f64::from(spec.dpi) / 72.; 2];
    for y in (0..spec.height).step_by(layout.rows as usize) {
        let h = layout.rows.min(spec.height - y);
        let rows = &mut band[..layout.row * h as usize];
        for x in (0..spec.width).step_by(TILE_WIDTH as usize) {
            control.check_cancelled()?;
            let core = [x, y, TILE_WIDTH.min(spec.width - x), h];
            let rect = spec.guarded(core);
            let tile = window(list, rect, &mut |hydrated| {
                let rendered = render_export_tile(
                    hydrated,
                    rect,
                    scale,
                    spec.background,
                    SampleDepth::Eight,
                    control,
                );
                control.check_cancelled()?;
                rendered.map_err(E::from)
            })?;
            layout.place(rows, tile, core, rect)?;
        }
        for row in rows.chunks_exact(layout.row) {
            control.check_cancelled()?;
            stream.write_all(row).map_err(failure)?;
        }
        progress(y + h);
    }
    control.check_cancelled()?;
    stream.finish().map_err(failure)?;
    writer.finish().map_err(failure)?;
    control.check_cancelled()?;
    if checked.failed {
        return Err(failure("The PNG stream did not finish writing.").into());
    }
    Ok(())
}
