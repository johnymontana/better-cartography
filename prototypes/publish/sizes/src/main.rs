// S1. Size the composite image plane of one CLI export at a time.
// Deliberately no manifest, picks or lattice. This is not a .bcmap.
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use rusqlite::{Connection, params};
use std::{env, fs::File, io::BufReader, time::Instant};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const TILE: usize = 512;

fn encode(rgb: &[u8], w: usize, h: usize) -> Result<(usize, Vec<u8>, usize)> {
    if rgb.chunks_exact(3).all(|c| c == &rgb[..3]) {
        return Ok((3, vec![rgb[0], rgb[1], rgb[2], 255], 4));
    }
    let mut lossless = Vec::new();
    let mut png = png::Encoder::new(&mut lossless, w as u32, h as u32);
    png.set_color(png::ColorType::Rgb);
    png.set_depth(png::BitDepth::Eight);
    png.write_header()?.write_image_data(rgb)?;
    let mut jpeg = Vec::new();
    let mut encoder = Encoder::new(&mut jpeg, 90);
    encoder.set_sampling_factor(SamplingFactor::F_1_1);
    encoder.encode(rgb, w as u16, h as u16, ColorType::Rgb)?;
    Ok(if jpeg.len() < lossless.len() {
        (0, jpeg, lossless.len())
    } else {
        {
            let n = lossless.len();
            (1, lossless, n)
        }
    })
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    let [_, input, output, level] = &args[..] else {
        return Err("usage: tile-size-probe level.png sheet.sqlite level".into());
    };
    let mut decoder = png::Decoder::new(BufReader::new(File::open(input)?));
    decoder.set_limits(png::Limits { bytes: 2 << 30 });
    let mut reader = decoder.read_info()?;
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("oversize")?];
    let info = reader.next_frame(&mut pixels)?;
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    let stride = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return Err("expected RGB or RGBA".into()),
    };
    let (w, h) = (info.width as usize, info.height as usize);
    let mut db = Connection::open(output)?;
    db.execute_batch("PRAGMA page_size=4096; PRAGMA journal_mode=DELETE;
      CREATE TABLE IF NOT EXISTS tiles(plane,level,col,row,codec,data,UNIQUE(plane,level,col,row));")?;
    let level: i32 = level.parse()?;
    let mut bytes = [0; 4];
    let mut lossless_bytes = 0;
    let mut squared_error = 0_u64;
    let mut counts = [0; 4];
    let mut duration = std::time::Duration::ZERO;
    let tx = db.transaction()?;
    {
        let mut insert = tx.prepare("INSERT INTO tiles VALUES (0,?1,?2,?3,?4,?5)")?;
        for y in (0..h).step_by(TILE) {
            for x in (0..w).step_by(TILE) {
                let (tw, th) = (TILE.min(w - x), TILE.min(h - y));
                let mut rgb = Vec::with_capacity(tw * th * 3);
                for row in y..y + th {
                    let pos = (row * w + x) * stride;
                    let line = &pixels[pos..pos + tw * stride];
                    if stride == 3 {
                        rgb.extend_from_slice(line);
                    } else {
                        for c in line.chunks_exact(4) {
                            // Use a white opaque background for page transparency.
                            let a = c[3] as u32;
                            for &v in &c[..3] {
                                rgb.push(255 - (((255 - v as u32) * a + 127) / 255) as u8);
                            }
                        }
                    }
                }
                let start = Instant::now();
                let (codec, data, original_size) = encode(&rgb, tw, th)?;
                duration += start.elapsed();
                lossless_bytes += original_size;
                if codec == 0 {
                    let options =
                        DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
                    let decoded =
                        JpegDecoder::new_with_options(ZCursor::new(&data), options).decode()?;
                    assert_eq!(decoded.len(), rgb.len());
                    squared_error += decoded
                        .iter()
                        .zip(&rgb)
                        .map(|(a, b)| u64::from(a.abs_diff(*b)).pow(2))
                        .sum::<u64>();
                }
                counts[codec] += 1;
                bytes[codec] += data.len();
                insert.execute(params![
                    level,
                    (x / TILE) as i64,
                    (y / TILE) as i64,
                    codec as i64,
                    data
                ])?;
            }
        }
    }
    tx.commit()?;
    db.execute_batch("VACUUM")?;
    let size: i64 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    let file = std::fs::metadata(output)?.len();
    let psnr = 10.0 * (255.0_f64.powi(2) * (w * h * 3) as f64 / squared_error as f64).log10();
    println!(
        "level={level} {w}x{h} jpeg={} png={} solid={} tiles={} encode_ms={} page={size} cumulative={file} lossless_bytes={lossless_bytes} PSNR_dB={psnr:.3}",
        bytes[0],
        bytes[1],
        bytes[3],
        counts.iter().sum::<usize>(),
        duration.as_millis()
    );
    Ok(())
}
