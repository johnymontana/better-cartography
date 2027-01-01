use super::{Film, PdfError, PdfPlateSource, Ref, Writer, fail, limit, stop};
use miniz_oxide::{
    MZFlush, MZStatus,
    deflate::{CompressorOxide, stream::deflate},
};

// Treat this as a hard refusal point, not a promise about the compressor.
// A little slack over raw samples covers incompressible input and headers.
pub(super) fn compressed_limit(samples: u64) -> u64 {
    samples + samples.div_ceil(32) + (64 << 10)
}

struct Plane {
    encoder: Box<CompressorOxide>,
    block: Vec<u8>,
    encoded: Vec<u8>,
    allowance: usize,
}

impl Plane {
    fn new(samples: u64) -> Result<Self, PdfError> {
        let allowance = compressed_limit(samples) as usize;
        let mut encoded = Vec::new();
        encoded.try_reserve_exact(allowance).map_err(fail)?;
        Ok(Self {
            encoder: Box::default(),
            block: vec![0; 64 << 10],
            encoded,
            allowance,
        })
    }

    fn feed(&mut self, mut bytes: &[u8], flush: MZFlush) -> Result<(), PdfError> {
        loop {
            let result = deflate(&mut self.encoder, bytes, &mut self.block, flush);
            let status = result
                .status
                .map_err(|_| fail("Failed to compress terrain samples."))?;
            if result.bytes_written > self.allowance - self.encoded.len() {
                return Err(limit());
            }
            self.encoded
                .extend_from_slice(&self.block[..result.bytes_written]);
            bytes = &bytes[result.bytes_consumed..];
            match status {
                MZStatus::StreamEnd if flush == MZFlush::Finish && bytes.is_empty() => {
                    return Ok(());
                }
                MZStatus::Ok if flush == MZFlush::None && bytes.is_empty() => return Ok(()),
                MZStatus::Ok if result.bytes_written + result.bytes_consumed > 0 => {}
                _ => return Err(fail("Incomplete terrain compression stream.")),
            }
        }
    }

    fn finish(mut self) -> Result<Vec<u8>, PdfError> {
        self.feed(&[], MZFlush::Finish)?;
        Ok(self.encoded)
    }
}

pub(super) fn image(
    source: &mut PdfPlateSource<'_>,
    film: Film,
    image: Ref,
    writer: &mut Writer<'_>,
) -> Result<(), PdfError> {
    let [w, h] = film.size;
    let area = u64::from(w) * u64::from(h);
    let step = ((1 << 20) / (w as usize * 4)).min(64);
    stop(&source.control)?;
    let mut rgb = Plane::new(area * 3)?;
    let mut alpha = Plane::new(area)?;
    let mut color = Vec::with_capacity(w as usize * step * 3);
    let mut opacity = Vec::with_capacity(w as usize * step);
    let mut has_alpha = false;
    for y in (0..h).step_by(step) {
        stop(&source.control)?;
        let count = (h - y).min(step as u32);
        let samples = (source.read)(film.id, y, count).map_err(fail)?;
        stop(&source.control)?;
        if samples.len() != w as usize * count as usize * 4 {
            return Err(fail("Incomplete scanlines. Prepare the proof again."));
        }
        color.clear();
        opacity.clear();
        for sample in samples.chunks_exact(4) {
            color.extend_from_slice(&sample[..3]);
            opacity.push(sample[3]);
            has_alpha |= sample[3] != 255;
        }
        rgb.feed(&color, MZFlush::None)?;
        alpha.feed(&opacity, MZFlush::None)?;
    }
    let rgb = rgb.finish()?;
    let alpha = alpha.finish()?;
    stop(&source.control)?;
    let size = film.size.map(|v| v as i32);
    let mask = has_alpha.then(|| writer.alloc());
    let interpolate = writer.write_rgb(image, size, &rgb, mask, true);
    stop(&source.control)?;
    if let Some(mask) = mask {
        writer.write_alpha(mask, size, &alpha, interpolate);
    }
    Ok(())
}

#[test]
fn one_stream_across_partial_and_multiple_compression_blocks() {
    let mut state = 41u32;
    let data: Vec<u8> = (0..(1 << 20) + 17)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        })
        .collect();
    let mut stream = Plane::new(data.len() as u64).unwrap();
    for part in data.chunks(237_623) {
        stream.feed(part, MZFlush::None).unwrap();
    }
    let deflated = stream.finish().unwrap();
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&deflated).unwrap();
    assert!(data == raw);
}
