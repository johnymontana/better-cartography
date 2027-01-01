// Branch-only S10 fixtures, using the versions in the engine lockfile.
use flate2::{Compression, write::DeflateEncoder};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::{
    fs,
    io::{BufReader, Write},
    path::Path,
};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn plane(dir: &Path, name: &str, raw: &[u8]) -> Result<()> {
    let mut stream = DeflateEncoder::new(Vec::new(), Compression::default());
    stream.write_all(raw)?;
    fs::write(dir.join(name), raw)?;
    fs::write(dir.join(format!("{name}.deflate")), stream.finish()?)?;
    Ok(())
}

fn tile(root: &Path, name: &str, w: usize, h: usize, rgb: &[u8]) -> Result<()> {
    assert_eq!(w * h * 3, rgb.len());
    let dir = root.join(name);
    fs::create_dir(&dir)?;
    for q in 80..=100 {
        let mut jpeg = Vec::new();
        let mut encoder = Encoder::new(&mut jpeg, q);
        encoder.set_sampling_factor(SamplingFactor::F_1_1);
        encoder.encode(rgb, w as u16, h as u16, ColorType::Rgb)?;
        // Verify the actual SOF0 rather than trusting the sampling default.
        let sof = jpeg
            .windows(2)
            .position(|x| x == [0xff, 0xc0])
            .ok_or("baseline frame missing")?;
        assert_eq!(jpeg[sof + 9], 3);
        for i in 0..3 {
            assert_eq!(jpeg[sof + 11 + 3 * i], 0x11);
        }
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
        let decoded = JpegDecoder::new_with_options(ZCursor::new(&jpeg), options).decode()?;
        assert_eq!(decoded.len(), rgb.len());
        fs::write(dir.join(format!("{q}.jpeg")), jpeg)?;
        fs::write(dir.join(format!("{q}.rgb")), decoded)?;
    }

    // Exact planes vary independently of opacity in the source PNG. Exercise
    // all 256 alpha/coverage values, including zero and full coverage.
    let mut rgba = Vec::with_capacity(w * h * 4);
    let mut mask = Vec::with_capacity(w * h);
    let mut base = Vec::with_capacity(w * h * 4);
    for (i, c) in rgb.chunks_exact(3).enumerate() {
        let x = i % w;
        let y = i / w;
        let a = (x + 13 * y) as u8;
        mask.push((17 * x + 19 * y) as u8);
        rgba.extend(
            c.iter()
                .map(|&v| ((u16::from(a) * u16::from(v) + 127) / 255) as u8),
        );
        rgba.push(a);
        base.extend([c[2], 255 - c[0], c[1], 255]);
    }
    fs::write(dir.join("base"), base)?;
    plane(&dir, "rgba8p", &rgba)?;
    plane(&dir, "a8", &mask)
}

fn golden(root: &Path, name: &str) -> Result<()> {
    let input = fs::File::open(format!(
        "../../../engine/crates/carto-render/tests/golden/{name}.png"
    ))?;
    let mut reader = png::Decoder::new(BufReader::new(input)).read_info()?;
    let mut bytes = vec![0; reader.output_buffer_size().ok_or("PNG is too large")?];
    let info = reader.next_frame(&mut bytes)?;
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    let (w, h) = (info.width as usize, info.height as usize);
    for y in (0..h).step_by(512) {
        for x in (0..w).step_by(512) {
            let tw = (w - x).min(512);
            let th = (h - y).min(512);
            let mut rgb = Vec::with_capacity(tw * th * 3);
            for j in y..y + th {
                let start = (w * j + x) * 4;
                for pixel in bytes[start..start + tw * 4].chunks_exact(4) {
                    // PNG is straight-alpha. Flatten over white before JPEG.
                    let a = u16::from(pixel[3]);
                    rgb.extend(
                        pixel[..3]
                            .iter()
                            .map(|&v| (255 - a + (a * u16::from(v) + 127) / 255) as u8),
                    );
                }
            }
            tile(root, &format!("{name}-{x}-{y}"), tw, th, &rgb)?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let arg = std::env::args().nth(1).ok_or("missing output directory")?;
    let root = Path::new(&arg);
    for name in [
        "tetons-relief",
        "all-8857",
        "raster-rgb-8857",
        "labels-8857",
    ] {
        golden(root, name)?;
    }
    let mut noise = 0x5eed_u32;
    let samples: Vec<u8> = (0..512 * 512 * 3)
        .map(|_| {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            noise as u8
        })
        .collect();
    tile(root, "noise", 512, 512, &samples)?;
    let edges: Vec<u8> = (0..257 * 193)
        .flat_map(|i| {
            let (x, y) = (i % 257, i / 257);
            [
                if x % 2 == 0 { 255 } else { 0 },
                if y % 2 == 0 { 255 } else { 0 },
                (x + y) as u8,
            ]
        })
        .collect();
    tile(root, "odd-edges", 257, 193, &edges)
}
