//! Physical SVG pages. The normal writer emits all XML and opens each
//! named relief group. Record that group's insertion boundary, never a
//! string sentinel. Then write one continuous PNG per frame between those
//! bounded XML fragments. No tile or strip has its own edge in the SVG.
use super::{
    Color, DisplayList, Group, Item, RenderError, SvgImages, SvgOptions, SvgStream,
    write_svg_stream_header,
};
use crate::export_admission::ExportSceneAdmission;
use carto_core::display_list::ImagePixels;
use carto_terrain::TerrainReadControl;
use std::{
    cell::Cell,
    collections::BTreeMap,
    io::{self, Write},
    sync::Arc,
};

mod template;
#[cfg(test)]
mod tests;

const XML_LIMIT: u64 = 64 << 20;
const PAYLOAD_LIMIT: u64 = 512 << 20;

/// Keys are the proof's placeholder ImagePixels::cache_identity(). Return
/// tightly packed top-to-bottom RGBA8 scanlines for (key, first, count)
/// from the immutable full-resolution frame. The producer retains each
/// read's grant on its ImagePixels until that strip has been encoded.
pub struct SvgPlateSource<'a> {
    pub films: &'a BTreeMap<u64, [u32; 2]>,
    pub read: &'a mut dyn FnMut(u64, u32, u32) -> Result<ImagePixels, RenderError>,
    pub control: TerrainReadControl,
    pub max_bytes: u64,
}

fn fail(e: impl std::fmt::Display) -> RenderError {
    RenderError::Build(e.to_string())
}

struct Slot {
    ordinal: usize,
    key: u64,
    film: [u32; 2],
    dest: [f32; 4],
}

// Keep ordinary artwork, image definitions and tags under their own
// admission. A plate never enters this buffer, even as compressed bytes.
struct Body<'a> {
    parts: Vec<Vec<u8>>,
    boundary: &'a Cell<usize>,
    budget: ExportSceneAdmission,
}

impl Write for Body<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.budget
            .charge(buf.len() as u64 + 64, "SVG page body")
            .map_err(|e| io::Error::other(e.to_string()))?;
        self.parts.push(buf.to_vec());
        self.boundary.set(self.parts.len());
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Output<'a> {
    dest: &'a mut dyn Write,
    control: TerrainReadControl,
    limit: u64,
    written: u64,
}

impl Write for Output<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.control
            .check_cancelled()
            .map_err(|e| io::Error::other(e.to_string()))?;
        if buf.len() as u64 > self.limit - self.written {
            return Err(io::Error::other(
                "The embedded image exceeds the available SVG payload. Reduce frame dimensions or choose a lower resolution and proof again.",
            ));
        }
        let n = self.dest.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.control
            .check_cancelled()
            .map_err(|e| io::Error::other(e.to_string()))?;
        self.dest.flush()
    }
}

/// Write a self-contained SVG to an unpublished, caller-owned destination.
/// No linked files. Coordinates use six decimals in physical page points.
/// A failure (including Stop) invalidates the entire private destination.
/// Returns bytes written, including definitions, embedded imagery and EOF.
pub fn write_svg_plates(
    dl: &DisplayList,
    page: [f64; 2],
    background: Option<Color>,
    opts: &SvgOptions,
    out: &mut dyn Write,
    source: SvgPlateSource<'_>,
) -> Result<u64, RenderError> {
    if opts.images != SvgImages::Embed {
        return Err(fail(
            "Terrain SVG must be self-contained. Choose embedded images.",
        ));
    }
    if opts.precision > SvgOptions::MAX_PRECISION {
        return Err(RenderError::SvgPrecision(opts.precision));
    }
    let control = source.control.clone();
    control.check_cancelled().map_err(fail)?;
    let opts = SvgOptions {
        precision: SvgOptions::MAX_PRECISION,
        ..opts.clone()
    };
    let admission = Arc::new(ExportSceneAdmission::with_retained_memory(
        control.clone(),
        XML_LIMIT,
    )?);
    let (page_ir, mut slots) = template::prepare(dl, &source, &admission, opts.outline_text)?;
    let boundary = Cell::new(0);
    let mut body = Body {
        parts: Vec::new(),
        boundary: &boundary,
        budget: ExportSceneAdmission::with_retained_memory(control.clone(), XML_LIMIT)?,
    };
    let mut inserts = Vec::with_capacity(slots.len());
    let header = write_svg_stream_header(
        &page_ir,
        page,
        background,
        &opts,
        SvgStream {
            body: &mut body,
            image: &mut |_| Err(fail("SVG image link refused. Choose embedded images.")),
            // open_group has flushed its start tag before this callback.
            terrain: &mut |group, _| {
                if let Some(id) = &group.id
                    && let Some(slot) = slots.remove(id)
                {
                    inserts.push((boundary.get(), slot));
                }
                Ok(())
            },
            check: &mut || control.check_cancelled().map_err(fail),
            admission: admission.clone(),
            control: control.clone(),
        },
    )?;
    if let Some(slot) = slots.values().next() {
        return Err(fail(format!(
            "Terrain frame {} was not painted. Remove its mask or knockout and proof again.",
            slot.ordinal
        )));
    }
    drop(page_ir);
    let mut out = Output {
        dest: out,
        control,
        limit: source.max_bytes.min(PAYLOAD_LIMIT),
        written: 0,
    };
    // Leave room for the closing tags. If a PNG exceeds the remaining
    // allowance, report the exact frame, not an unrelated object after it.
    let xml_bytes =
        header.len() + body.parts.iter().map(Vec::len).sum::<usize>() + b"</svg>\n".len();
    let mut remaining = out.limit.checked_sub(xml_bytes as u64).ok_or_else(|| fail(
        "SVG page artwork exceeds the file limit. Simplify the page or reduce its embedded artwork."
    ))?;
    let xml_error = |e: io::Error| fail(format!("SVG page artwork could not be written. {e}"));
    out.write_all(header.as_bytes()).map_err(xml_error)?;
    let mut from = 0;
    let mut write_parts = |out: &mut Output<'_>, until| -> Result<(), RenderError> {
        for part in &body.parts[from..until] {
            out.write_all(part).map_err(xml_error)?;
        }
        from = until;
        Ok(())
    };
    for (at, slot) in inserts {
        write_parts(&mut out, at)?;
        let limit = out.limit;
        out.limit = out.written + remaining;
        write_image(&mut out, &slot, source.read).map_err(|e| {
            fail(format!(
                "Terrain frame {} could not be embedded. {e}",
                slot.ordinal
            ))
        })?;
        remaining = out.limit - out.written;
        out.limit = limit;
    }
    write_parts(&mut out, body.parts.len())?;
    out.write_all(b"</svg>\n").map_err(xml_error)?;
    out.flush().map_err(xml_error)?;
    out.control.check_cancelled().map_err(fail)?;
    Ok(out.written)
}

fn write_image(
    out: &mut Output<'_>,
    slot: &Slot,
    read: &mut dyn FnMut(u64, u32, u32) -> Result<ImagePixels, RenderError>,
) -> Result<(), RenderError> {
    let [w, h] = slot.film;
    let row = 4 * w as usize;
    let rows = ((1 << 20) / row).min(64) as u32;
    let control = out.control.clone();
    // DEFLATE state, filter/previous rows, output chunk and base64 carry.
    // The reader owns its plane and releases it before the next request.
    let _hold = control
        .reserve_bytes((8 << 20) + 32 * row as u64)
        .map_err(fail)?;
    let [x, y, width, height] = slot
        .dest
        .map(|v| super::fmt_num(f64::from(v), SvgOptions::MAX_PRECISION));
    write!(out, r#"<image x="{x}" y="{y}" width="{width}" height="{height}" preserveAspectRatio="none" xlink:href="data:image/png;base64,"#).map_err(fail)?;
    let mut base64 =
        base64::write::EncoderWriter::new(&mut *out, &base64::engine::general_purpose::STANDARD);
    let mut encoder = png::Encoder::new(&mut base64, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut png = encoder.write_header().map_err(fail)?;
    let mut stream = png.stream_writer().map_err(fail)?;
    for y in (0..h).step_by(rows as usize) {
        control.check_cancelled().map_err(fail)?;
        let count = (h - y).min(rows);
        let rgba = read(slot.key, y, count)?;
        control.check_cancelled().map_err(fail)?;
        if rgba.len() != row * count as usize {
            return Err(fail("Incomplete terrain rows. Prepare the proof again."));
        }
        stream.write_all(&rgba).map_err(fail)?;
    }
    // No Drop-only finalization. Include the final IDAT, IEND and base64
    // padding in the checked byte budget and propagate late I/O failures.
    stream.finish().map_err(fail)?;
    png.finish().map_err(fail)?;
    base64.finish().map_err(fail)?;
    drop(base64);
    out.write_all(b"\"/>\n").map_err(fail)
}
