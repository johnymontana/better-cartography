//! Golden images: compare an RGBA rendering with a reference PNG by a
//! perceptual score, [`dssim`], under [`THRESHOLD`].

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::{diff_dir, remove_stale, update_requested, write_file};

/// Largest [`dssim`] score that still passes.
///
/// Pinned by the calibration tests in `carto-render/tests/golden.rs`. On
/// the 320×200 golden scenes, strokes one pixel wider score 0.07–0.13 and a
/// missing 6 px marker 0.08, all failing; the whole scene shifted by 0.3 px
/// (anti-aliasing jitter) scores up to 0.013 and the Metal backend's
/// anti-aliasing against the CPU raster up to 0.007, both passing.
pub const THRESHOLD: f64 = 0.02;

/// What a failing assertion leaves in the diff directory.
const DIFF_SUFFIXES: &[&str] = &[".actual.png", ".diff.png"];

const UPDATE_HINT: &str = "If the change is intended, rerun with UPDATE_GOLDEN=1, look at the \
     new reference and commit it.";

/// An unpremultiplied RGBA8 image, row-major, four bytes per pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Assert that `rgba` (unpremultiplied RGBA8, `width`×`height`) matches the
/// reference `<dir>/<name>.png` within [`THRESHOLD`].
///
/// A missing reference fails. On failure the rendering and an amplified
/// difference image are written to [`diff_dir`](crate::diff_dir) as
/// `<name>.actual.png` and `<name>.diff.png`. With `UPDATE_GOLDEN=1` the
/// rendering becomes the reference instead (when its pixels changed) and the
/// assertion passes.
#[track_caller]
pub fn assert_png(dir: &Path, name: &str, rgba: &[u8], width: u32, height: u32) {
    let result = check(
        dir,
        &diff_dir(),
        name,
        rgba,
        width,
        height,
        update_requested(),
    );
    if let Err(message) = result {
        panic!("{message}");
    }
}

/// [`assert_png`] with the diff directory and update mode passed in, so it
/// can be tested without the environment.
fn check(
    dir: &Path,
    diffs: &Path,
    name: &str,
    rgba: &[u8],
    width: u32,
    height: u32,
    update: bool,
) -> Result<(), String> {
    let expected_len = width as usize * height as usize * 4;
    if rgba.len() != expected_len {
        return Err(format!(
            "{name}: {} bytes is not a {width}×{height} RGBA image ({expected_len} bytes)",
            rgba.len()
        ));
    }
    let reference_path = dir.join(format!("{name}.png"));
    remove_stale(diffs, name, DIFF_SUFFIXES);

    if update {
        // An unreadable reference is replaced too.
        let unchanged = reference_path.exists()
            && read_png(&reference_path)
                .is_ok_and(|r| (r.width, r.height) == (width, height) && r.rgba == rgba);
        if !unchanged {
            write_png(&reference_path, rgba, width, height)?;
            eprintln!("{name}: wrote {}", reference_path.display());
        }
        return Ok(());
    }

    let actual_path = diffs.join(format!("{name}.actual.png"));
    let reference = if reference_path.exists() {
        Some(read_png(&reference_path)?)
    } else {
        None
    };
    let Some(reference) = reference else {
        write_png(&actual_path, rgba, width, height)?;
        return Err(format!(
            "{name}: no reference image at {}\n  actual: {}\n\
             Run with UPDATE_GOLDEN=1 to create it, look at it and commit it.",
            reference_path.display(),
            actual_path.display()
        ));
    };
    if (reference.width, reference.height) != (width, height) {
        write_png(&actual_path, rgba, width, height)?;
        return Err(format!(
            "{name}: the reference is {}×{} but the rendering is {width}×{height}\n  \
             reference: {}\n  actual:    {}\n{UPDATE_HINT}",
            reference.width,
            reference.height,
            reference_path.display(),
            actual_path.display()
        ));
    }

    let score = dssim(&reference.rgba, rgba, width, height);
    if score <= THRESHOLD {
        return Ok(());
    }
    let diff_path = diffs.join(format!("{name}.diff.png"));
    write_png(&actual_path, rgba, width, height)?;
    write_png(
        &diff_path,
        &diff_image(&reference.rgba, rgba),
        width,
        height,
    )?;
    Err(format!(
        "{name}: DSSIM {score:.5} exceeds the threshold {THRESHOLD}\n  \
         reference: {}\n  actual:    {}\n  diff:      {}\n{UPDATE_HINT}",
        reference_path.display(),
        actual_path.display(),
        diff_path.display()
    ))
}

/// Read a PNG of any 8- or 16-bit colour type as RGBA8.
pub fn read_png(path: &Path) -> Result<Image, String> {
    read_png_bounded(path, usize::MAX)
}

/// Read a golden/eval PNG while bounding its decoded dimensions before allocating
/// the output image. IPC and fixture failures cannot create an unbounded buffer.
pub fn read_png_bounded(path: &Path, max_pixels: usize) -> Result<Image, String> {
    let err = |e: &dyn std::fmt::Display| format!("reading {}: {e}", path.display());
    let file = File::open(path).map_err(|e| err(&e))?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| err(&e))?;
    let pixels = usize::try_from(reader.info().width)
        .ok()
        .and_then(|width| {
            usize::try_from(reader.info().height)
                .ok()?
                .checked_mul(width)
        })
        .filter(|pixels| *pixels <= max_pixels)
        .ok_or_else(|| err(&"image exceeds the decoded pixel limit"))?;
    pixels
        .checked_mul(4)
        .ok_or_else(|| err(&"RGBA image too large"))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| err(&"image too large"))?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(|e| err(&e))?;
    let bytes = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => bytes
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => bytes
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => bytes.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err(err(&"palette was not expanded")),
    };
    Ok(Image {
        width: info.width,
        height: info.height,
        rgba,
    })
}

/// Write unpremultiplied RGBA8 pixels as a PNG, creating parent directories.
pub fn write_png(path: &Path, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    let err = |e: png::EncodingError| format!("encoding {}: {e}", path.display());
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    // References are committed: spend time on size.
    encoder.set_compression(png::Compression::High);
    encoder.set_filter(png::Filter::Adaptive);
    let mut writer = encoder.write_header().map_err(err)?;
    writer.write_image_data(rgba).map_err(err)?;
    writer.finish().map_err(err)?;
    write_file(path, &bytes)
}

/// Perceptual difference between two unpremultiplied RGBA8 images of the
/// same size: `0` when identical, growing without bound.
///
/// The images are cut into tiles of about 64×64 pixels and the score is
/// the worst tile's, so a change confined to a few pixels (a missing marker
/// or label) counts as much in a large image as in a small one, instead of
/// being averaged away by unchanged paper.
///
/// Each tile is scored by multi-scale SSIM (Wang, Simoncelli and Bovik
/// 2003) on CIELAB. At each of five scales, halving the size each time in
/// linear light, both tiles are composited over white and over black, and
/// SSIM (11×11 Gaussian window, σ = 1.5, K₁ = 0.01, K₂ = 0.03, edges
/// clamped) is averaged over L\*, a\* and b\* over white and L\* over black
/// (which is what makes transparency count), weighted 2 : 1 : 1 : 2 so that
/// lightness dominates as it does in perception. The scales are combined
/// with the MS-SSIM weights (0.0448, 0.2856, 0.3001, 0.2363, 0.1333), which
/// keeps sub-pixel shifts of edges cheap and changes of line weight or shape
/// expensive. A tile's score is `1 / SSIM − 1`.
pub fn dssim(reference: &[u8], actual: &[u8], width: u32, height: u32) -> f64 {
    let (w, h) = (width as usize, height as usize);
    assert_eq!(reference.len(), w * h * 4, "reference is not {w}×{h} RGBA");
    assert_eq!(actual.len(), w * h * 4, "actual is not {w}×{h} RGBA");
    if reference == actual {
        return 0.0;
    }
    let (a, b) = (
        premultiplied_linear(reference),
        premultiplied_linear(actual),
    );
    let mut worst = 0.0f64;
    for (y0, y1) in spans(h) {
        for (x0, x1) in spans(w) {
            let crop = |px: &[[f32; 4]]| {
                (y0..y1)
                    .flat_map(|y| px[y * w + x0..y * w + x1].iter().copied())
                    .collect::<Vec<_>>()
            };
            let (ta, tb) = (crop(&a), crop(&b));
            if ta != tb {
                worst = worst.max(tile_dssim(ta, tb, x1 - x0, y1 - y0));
            }
        }
    }
    worst
}

/// Tile size: large enough for every scale of MS-SSIM, small enough that a
/// marker or a short label is a sizeable part of its tile.
const TILE: usize = 64;

/// `0..n` cut into spans of at least [`TILE`] (unless `n` is smaller).
fn spans(n: usize) -> Vec<(usize, usize)> {
    let count = (n / TILE).max(1);
    (0..count)
        .map(|i| (i * n / count, (i + 1) * n / count))
        .collect()
}

/// Multi-scale `1 / SSIM − 1` of one tile.
fn tile_dssim(mut a: Vec<[f32; 4]>, mut b: Vec<[f32; 4]>, mut w: usize, mut h: usize) -> f64 {
    const SCALE_WEIGHTS: [f64; 5] = [0.0448, 0.2856, 0.3001, 0.2363, 0.1333];
    const CHANNEL_WEIGHTS: [f64; 4] = [2.0, 1.0, 1.0, 2.0];
    let (mut ssim, mut total) = (0.0, 0.0);
    for (scale, scale_weight) in SCALE_WEIGHTS.into_iter().enumerate() {
        if scale > 0 {
            if w < 2 || h < 2 {
                break;
            }
            (a, b) = (downsample(&a, w, h), downsample(&b, w, h));
            (w, h) = (w / 2, h / 2);
        }
        let (pa, pb) = (planes(&a), planes(&b));
        let mut at_scale = 0.0;
        for ((x, y), weight) in pa.iter().zip(&pb).zip(CHANNEL_WEIGHTS) {
            at_scale += weight * mean_ssim(x, y, w, h);
        }
        ssim += scale_weight * at_scale / CHANNEL_WEIGHTS.iter().sum::<f64>();
        total += scale_weight;
    }
    1.0 / (ssim / total).max(1e-9) - 1.0
}

/// Linear-light RGB premultiplied by alpha, and alpha.
fn premultiplied_linear(rgba: &[u8]) -> Vec<[f32; 4]> {
    let linear: Vec<f32> = (0..=255u8)
        .map(|v| srgb_to_linear(v as f32 / 255.0))
        .collect();
    rgba.chunks_exact(4)
        .map(|px| {
            let alpha = px[3] as f32 / 255.0;
            [
                linear[px[0] as usize] * alpha,
                linear[px[1] as usize] * alpha,
                linear[px[2] as usize] * alpha,
                alpha,
            ]
        })
        .collect()
}

/// Half the size by averaging 2×2 blocks (an odd last row or column is
/// dropped).
fn downsample(px: &[[f32; 4]], w: usize, h: usize) -> Vec<[f32; 4]> {
    let (hw, hh) = (w / 2, h / 2);
    let mut out = Vec::with_capacity(hw * hh);
    for y in 0..hh {
        for x in 0..hw {
            let i = 2 * y * w + 2 * x;
            let block = [px[i], px[i + 1], px[i + w], px[i + w + 1]];
            out.push(std::array::from_fn(|c| {
                block.iter().map(|p| p[c]).sum::<f32>() / 4.0
            }));
        }
    }
    out
}

/// L\*, a\*, b\* over white and L\* over black, each scaled to about 0..1.
fn planes(px: &[[f32; 4]]) -> [Vec<f32>; 4] {
    let mut planes: [Vec<f32>; 4] = std::array::from_fn(|_| Vec::with_capacity(px.len()));
    for &[r, g, b, alpha] in px {
        let premultiplied = [r, g, b];
        let [l, a, b] = lab(premultiplied.map(|c| c + (1.0 - alpha)));
        let [l_black, _, _] = lab(premultiplied);
        planes[0].push(l / 100.0);
        planes[1].push(a / 200.0 + 0.5);
        planes[2].push(b / 200.0 + 0.5);
        planes[3].push(l_black / 100.0);
    }
    planes
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear sRGB → CIELAB (D65).
fn lab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b;
    let z = (0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83;
    let f = |t: f32| {
        if t > 216.0 / 24389.0 {
            t.cbrt()
        } else {
            (24389.0 / 27.0 * t + 16.0) / 116.0
        }
    };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

const RADIUS: usize = 5;

fn gaussian_kernel() -> [f32; 2 * RADIUS + 1] {
    const SIGMA: f32 = 1.5;
    let mut k = [0.0; 2 * RADIUS + 1];
    for (i, v) in k.iter_mut().enumerate() {
        let d = i as f32 - RADIUS as f32;
        *v = (-d * d / (2.0 * SIGMA * SIGMA)).exp();
    }
    let sum: f32 = k.iter().sum();
    k.map(|v| v / sum)
}

/// Separable Gaussian blur with edges clamped.
fn blur(src: &[f32], w: usize, h: usize, kernel: &[f32; 2 * RADIUS + 1]) -> Vec<f32> {
    let clamp = |i: usize, n: usize| i.saturating_sub(RADIUS).min(n - 1);
    let mut rows = vec![0.0; src.len()];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        for x in 0..w {
            rows[y * w + x] = kernel
                .iter()
                .enumerate()
                .map(|(k, kv)| kv * row[clamp(x + k, w)])
                .sum();
        }
    }
    let mut out = vec![0.0; src.len()];
    for y in 0..h {
        for x in 0..w {
            out[y * w + x] = kernel
                .iter()
                .enumerate()
                .map(|(k, kv)| kv * rows[clamp(y + k, h) * w + x])
                .sum();
        }
    }
    out
}

/// Mean of the SSIM map of two planes with a dynamic range of 1.
fn mean_ssim(x: &[f32], y: &[f32], w: usize, h: usize) -> f64 {
    const C1: f32 = 0.01 * 0.01;
    const C2: f32 = 0.03 * 0.03;
    let kernel = gaussian_kernel();
    let product = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(p, q)| p * q).collect::<Vec<_>>();
    let mu_x = blur(x, w, h, &kernel);
    let mu_y = blur(y, w, h, &kernel);
    let xx = blur(&product(x, x), w, h, &kernel);
    let yy = blur(&product(y, y), w, h, &kernel);
    let xy = blur(&product(x, y), w, h, &kernel);
    let mut sum = 0.0f64;
    for i in 0..x.len() {
        let (mx, my) = (mu_x[i], mu_y[i]);
        let var_x = xx[i] - mx * mx;
        let var_y = yy[i] - my * my;
        let cov = xy[i] - mx * my;
        let ssim = ((2.0 * mx * my + C1) * (2.0 * cov + C2))
            / ((mx * mx + my * my + C1) * (var_x + var_y + C2));
        sum += ssim as f64;
    }
    sum / x.len() as f64
}

/// The reference dimmed to grey for context, with every pixel that differs
/// in red: brighter for larger differences (8 × the largest channel
/// difference, over a floor that makes a one-level change visible).
fn diff_image(reference: &[u8], actual: &[u8]) -> Vec<u8> {
    reference
        .chunks_exact(4)
        .zip(actual.chunks_exact(4))
        .flat_map(|(r, a)| {
            let diff = r.iter().zip(a).map(|(p, q)| p.abs_diff(*q)).max();
            let alpha = r[3] as u32;
            let luma = (54 * r[0] as u32 + 183 * r[1] as u32 + 19 * r[2] as u32) / 256;
            let over_white = (luma * alpha + 255 * (255 - alpha)) / 255;
            let grey = (over_white * 3 / 10) as u8;
            match diff {
                Some(d) if d > 0 => {
                    let red = (96 + 8 * d as u32).min(255) as u8;
                    [red.max(grey), grey / 2, grey / 2, 255]
                }
                _ => [grey, grey, grey, 255],
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_png_limit_is_checked_before_image_allocation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bounded.png");
        write_png(&path, &[255; 4 * 4 * 4], 4, 4).unwrap();
        assert!(
            read_png_bounded(&path, 15)
                .unwrap_err()
                .contains("pixel limit")
        );
        assert_eq!(
            read_png_bounded(&path, 16).unwrap().rgba,
            vec![255; 4 * 4 * 4]
        );
    }

    const W: u32 = 64;
    const H: u32 = 48;

    /// White with a dark horizontal band `thickness` pixels high and a grey
    /// square, to have both edges and flat areas.
    fn scene(thickness: u32) -> Vec<u8> {
        let mut px = vec![255u8; (W * H * 4) as usize];
        for y in 0..H {
            for x in 0..W {
                let i = ((y * W + x) * 4) as usize;
                if (20..20 + thickness).contains(&y) {
                    px[i..i + 3].copy_from_slice(&[40, 50, 60]);
                } else if (30..44).contains(&y) && (8..24).contains(&x) {
                    px[i..i + 3].copy_from_slice(&[200, 210, 220]);
                }
            }
        }
        px
    }

    #[test]
    fn identical_images_score_zero() {
        let a = scene(1);
        assert_eq!(dssim(&a, &a, W, H), 0.0);
        assert_eq!(dssim(&a, &a.clone(), W, H), 0.0);
    }

    #[test]
    fn score_grows_with_the_difference() {
        let base = scene(1);
        let noise: Vec<u8> = base
            .iter()
            .enumerate()
            .map(|(i, v)| {
                if i % 4 == 3 || i % 7 != 0 {
                    *v
                } else {
                    v.saturating_sub(1)
                }
            })
            .collect();
        let thicker = scene(2);
        let much_thicker = scene(6);
        let (n, t, m) = (
            dssim(&base, &noise, W, H),
            dssim(&base, &thicker, W, H),
            dssim(&base, &much_thicker, W, H),
        );
        assert!(0.0 < n && n < THRESHOLD, "one-level noise: {n}");
        assert!(n < t && t < m, "noise {n} < 1 px {t} < 5 px {m}");
        assert!(t > THRESHOLD, "a band one pixel thicker: {t}");
        let symmetric = dssim(&thicker, &base, W, H);
        assert!((symmetric - t).abs() < 1e-9, "{symmetric} vs {t}");
    }

    #[test]
    fn a_local_change_is_not_averaged_away() {
        let (w, h) = (320u32, 200u32);
        let paper = vec![255u8; (w * h * 4) as usize];
        let mut dot = paper.clone();
        for y in 150..156 {
            for x in 280..286 {
                let i = ((y * w + x) * 4) as usize;
                dot[i..i + 3].copy_from_slice(&[200, 40, 40]);
            }
        }
        let score = dssim(&paper, &dot, w, h);
        assert!(score > THRESHOLD, "a 6 px dot in 320×200: {score}");
    }

    #[test]
    fn tiles_cover_the_image() {
        assert_eq!(spans(10), [(0, 10)]);
        assert_eq!(spans(127), [(0, 127)]);
        assert_eq!(spans(200), [(0, 66), (66, 133), (133, 200)]);
        assert_eq!(spans(320).len(), 5);
        assert!(spans(320).iter().all(|(a, b)| b - a == 64));
    }

    #[test]
    fn transparency_counts() {
        let opaque_white = vec![255u8; (W * H * 4) as usize];
        let mut half_clear = opaque_white.clone();
        for px in half_clear.chunks_exact_mut(4).take((W * H / 2) as usize) {
            px[3] = 0;
        }
        assert!(dssim(&opaque_white, &half_clear, W, H) > THRESHOLD);
    }

    #[test]
    fn png_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/scene.png");
        let mut px = scene(3);
        px[3] = 17;
        write_png(&path, &px, W, H).unwrap();
        let image = read_png(&path).unwrap();
        assert_eq!((image.width, image.height), (W, H));
        assert_eq!(image.rgba, px);
    }

    #[test]
    fn missing_reference_fails_with_the_update_hint() {
        let (refs, diffs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let err = check(refs.path(), diffs.path(), "s", &scene(1), W, H, false).unwrap_err();
        assert!(err.contains("UPDATE_GOLDEN=1"), "{err}");
        assert!(diffs.path().join("s.actual.png").exists());
    }

    #[test]
    fn update_writes_the_reference_and_later_runs_compare_against_it() {
        let (refs, diffs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (r, d) = (refs.path(), diffs.path());
        check(r, d, "s", &scene(1), W, H, true).unwrap();
        assert_eq!(read_png(&r.join("s.png")).unwrap().rgba, scene(1));

        let err = check(r, d, "s", &scene(4), W, H, false).unwrap_err();
        assert!(err.contains("DSSIM") && err.contains("exceeds"), "{err}");
        assert!(err.contains("s.diff.png"), "{err}");
        let diff = read_png(&d.join("s.diff.png")).unwrap();
        let actual = read_png(&d.join("s.actual.png")).unwrap();
        assert_eq!(actual.rgba, scene(4));
        let red = |x: u32, y: u32| diff.rgba[((y * W + x) * 4) as usize];
        assert!(red(5, 22) > 150, "changed rows are marked red");
        assert!(red(5, 5) < 100, "unchanged pixels are dimmed");

        // Passing again clears what the failure left behind.
        check(r, d, "s", &scene(1), W, H, false).unwrap();
        assert!(!d.join("s.diff.png").exists() && !d.join("s.actual.png").exists());

        check(r, d, "s", &scene(4), W, H, true).unwrap();
        check(r, d, "s", &scene(4), W, H, false).unwrap();
    }

    #[test]
    fn a_corrupt_reference_fails_and_update_replaces_it() {
        let (refs, diffs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (r, d) = (refs.path(), diffs.path());
        std::fs::write(r.join("s.png"), b"not a png").unwrap();
        let err = check(r, d, "s", &scene(1), W, H, false).unwrap_err();
        assert!(err.contains("reading"), "{err}");
        check(r, d, "s", &scene(1), W, H, true).unwrap();
        check(r, d, "s", &scene(1), W, H, false).unwrap();
    }

    #[test]
    fn size_mismatch_and_bad_buffers_fail() {
        let (refs, diffs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (r, d) = (refs.path(), diffs.path());
        check(r, d, "s", &scene(1), W, H, true).unwrap();
        let err = check(r, d, "s", &scene(1)[..(W * 4 * 10) as usize], W, 10, false).unwrap_err();
        assert!(err.contains("64×48") && err.contains("64×10"), "{err}");
        let err = check(r, d, "s", &[0; 7], W, H, false).unwrap_err();
        assert!(err.contains("not a 64×48 RGBA image"), "{err}");
    }

    #[test]
    fn assert_png_panics_on_failure() {
        if update_requested() {
            return; // it would write the reference and pass
        }
        let refs = tempfile::tempdir().unwrap();
        let name = "carto-testkit-self-test";
        let result = std::panic::catch_unwind(|| assert_png(refs.path(), name, &scene(1), W, H));
        remove_stale(&diff_dir(), name, DIFF_SUFFIXES);
        let message = *result.unwrap_err().downcast::<String>().unwrap();
        assert!(message.contains("no reference image"), "{message}");
    }
}
