//! A placed image (#874): a PNG, JPEG or TIFF a person puts on a page,
//! probed and decoded to straight RGBA in memory through GDAL's `/vsimem/`
//! with only the PNG, JPEG and GTiff drivers, so the bytes are never handed
//! to another driver (a VRT or a WMS document would otherwise be followed).
//!
//! Accepted: 8-bit samples, 1 to 4 bands (grey, grey and alpha, RGB, RGBA,
//! or one palette band), at most [`MAX_IMAGE_SIDE_PX`] pixels a side and
//! [`MAX_IMAGE_PIXELS`] pixels in all (100 megapixels, about six times the
//! 4096 × 4096 of a map service image: an A0 sheet at 300 ppi is about 139
//! Mpx, A1 about 70). Anything else is a [`PlacedImageError`] that says what
//! was found, and nothing is decoded.
//!
//! The probe also reads what the file says of itself without decoding its
//! pixels: its resolution (a PNG's `pHYs` chunk, a JPEG's JFIF density, a
//! TIFF's resolution tags as GDAL reports them) and the name of the ICC
//! profile it carries, when it carries one. The profile is recorded
//! only: colour-managed drawing is M5-24's.

use std::sync::atomic::{AtomicU64, Ordering};

use carto_core::art::{MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE_PX};
use gdal::raster::{ColorInterpretation, GdalDataType};
use gdal::{Dataset, DatasetOptions, GdalOpenFlags, Metadata};

/// Numbers the `/vsimem/` files of this module, unique in the process.
static ID: AtomicU64 = AtomicU64::new(0);

/// What [`probe_placed_image`] read of an image.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedImageInfo {
    /// `"png"`, `"jpeg"` or `"tiff"`, by the file's first bytes.
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
    pub bands: usize,
    /// `[x, y]` pixels per inch the file declares, when it declares them.
    pub ppi: Option<[f64; 2]>,
    /// The name of the embedded ICC profile (its description), or
    /// `"embedded ICC profile"` when it has none we can read; `None`
    /// without a profile.
    pub profile: Option<String>,
}

/// A decoded image: `width × height × 4` straight RGBA bytes, row-major.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedImagePixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Why bytes are not a placeable image.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PlacedImageError {
    /// The first bytes are not a PNG's, a JPEG's or a TIFF's.
    #[error("not a PNG, JPEG or TIFF image")]
    NotAnImage,
    /// The bytes start as an image but GDAL cannot read them.
    #[error("the {format} image does not decode: {message}")]
    Undecodable {
        format: &'static str,
        message: String,
    },
    /// Readable, but not 8-bit grey, grey and alpha, RGB, RGBA or palette.
    #[error(
        "the {format} image is {found}; only 8-bit grey, RGB, RGBA or palette images can be placed"
    )]
    Unsupported { format: &'static str, found: String },
    /// More pixels than a placed image may have.
    #[error(
        "the image is {width}×{height} pixels; a placed image is at most {MAX_IMAGE_SIDE_PX} \
         pixels a side and {MAX_IMAGE_PIXELS} pixels in all"
    )]
    TooLarge { width: usize, height: usize },
}

impl PlacedImageError {
    /// `"unsupported"` for what is not an image of a kind we place,
    /// `"range"` for one that is too large.
    pub fn code(&self) -> &'static str {
        match self {
            PlacedImageError::TooLarge { .. } => "range",
            _ => "unsupported",
        }
    }
}

/// Which format the bytes are, by their first bytes: `"png"`
/// (`89 50 4E 47`), `"jpeg"` (`FF D8 FF`), `"tiff"` (`II*\0`, `MM\0*`, or
/// BigTIFF's `II+\0`, `MM\0+`), or `None`.
pub fn sniff_placed_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpeg")
    } else if [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"]
        .iter()
        .any(|m| bytes.starts_with(*m))
    {
        Some("tiff")
    } else {
        None
    }
}

/// The usual file extension of a [`sniff_placed_image`] format.
pub fn extension(format: &str) -> &'static str {
    match format {
        "png" => "png",
        "jpeg" => "jpg",
        _ => "tif",
    }
}

/// `bytes` open in GDAL through `/vsimem/`, with only the driver of their
/// format; the in-memory file is removed when `read` returns.
fn with_dataset<T>(
    bytes: &[u8],
    read: impl FnOnce(&'static str, &Dataset) -> Result<T, PlacedImageError>,
) -> Result<T, PlacedImageError> {
    let format = sniff_placed_image(bytes).ok_or(PlacedImageError::NotAnImage)?;
    let driver = match format {
        "png" => "PNG",
        "jpeg" => "JPEG",
        _ => "GTiff",
    };
    let path = format!(
        "/vsimem/carto-placed-image-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    );
    let mut owned = bytes.to_vec();
    let undecodable = |message: String| PlacedImageError::Undecodable { format, message };
    let _file = gdal::vsi::create_mem_file_from_ref(&path, &mut owned)
        .map_err(|e| undecodable(e.to_string()))?;
    let options = DatasetOptions {
        open_flags: GdalOpenFlags::GDAL_OF_RASTER | GdalOpenFlags::GDAL_OF_READONLY,
        allowed_drivers: Some(&[driver]),
        ..Default::default()
    };
    // SAFETY: a valid handler, popped on this thread right after the call.
    unsafe { gdal_sys::CPLPushErrorHandler(Some(gdal_sys::CPLQuietErrorHandler)) };
    let ds = Dataset::open_ex(&path, options);
    unsafe { gdal_sys::CPLPopErrorHandler() };
    let ds = ds.map_err(|e| undecodable(e.to_string()))?;
    read(format, &ds)
}

/// The image's size and bands, checked as the module says.
fn check(format: &'static str, ds: &Dataset) -> Result<(usize, usize, usize), PlacedImageError> {
    let (w, h) = ds.raster_size();
    let count = ds.raster_count();
    let side = MAX_IMAGE_SIDE_PX as usize;
    if w == 0 || h == 0 {
        return Err(PlacedImageError::Undecodable {
            format,
            message: "it has no pixels".into(),
        });
    }
    if w > side || h > side || (w as u64).saturating_mul(h as u64) > MAX_IMAGE_PIXELS {
        return Err(PlacedImageError::TooLarge {
            width: w,
            height: h,
        });
    }
    let unsupported = |found: String| PlacedImageError::Unsupported { format, found };
    if !(1..=4).contains(&count) {
        return Err(unsupported(format!("{count} bands")));
    }
    for b in 1..=count {
        let band = ds
            .rasterband(b)
            .map_err(|e| unsupported(format!("unreadable band {b}: {e}")))?;
        let kind = band.band_type();
        if kind != GdalDataType::UInt8 {
            return Err(unsupported(format!("{kind:?} band {b}")));
        }
        if matches!(
            band.color_interpretation(),
            ColorInterpretation::CyanBand
                | ColorInterpretation::MagentaBand
                | ColorInterpretation::YellowBand
                | ColorInterpretation::BlackBand
        ) {
            return Err(unsupported("CMYK".into()));
        }
        if b > 1 && band.color_table().is_some() {
            return Err(unsupported(format!("a palette on band {b}")));
        }
    }
    if count > 1 && ds.rasterband(1).is_ok_and(|b| b.color_table().is_some()) {
        return Err(unsupported(format!(
            "a palette band and {} more",
            count - 1
        )));
    }
    Ok((w, h, count))
}

/// `[x, y]` pixels per inch the file declares (see [`png_ppi`],
/// [`jfif_ppi`] and [`tiff_ppi`]).
fn resolution(format: &str, bytes: &[u8], ds: &Dataset) -> Option<[f64; 2]> {
    let ppi = match format {
        "png" => png_ppi(bytes),
        "jpeg" => jfif_ppi(bytes),
        _ => tiff_ppi(ds),
    }?;
    ppi.iter().all(|v| v.is_finite() && *v > 0.0).then_some(ppi)
}

/// A PNG's `pHYs` chunk in pixels per metre (unit 1), as pixels per inch;
/// `None` without one or with unit 0 (an aspect ratio only). Chunks are
/// read up to the first `IDAT`, where `pHYs` must come.
fn png_ppi(bytes: &[u8]) -> Option<[f64; 2]> {
    let mut at = 8;
    while let Some(head) = bytes.get(at..at + 8) {
        let len = u32::from_be_bytes(head[0..4].try_into().ok()?) as usize;
        let data = bytes.get(at + 8..(at + 8).checked_add(len)?)?;
        match &head[4..8] {
            b"pHYs" if len == 9 && data[8] == 1 => {
                let x = u32::from_be_bytes(data[0..4].try_into().ok()?);
                let y = u32::from_be_bytes(data[4..8].try_into().ok()?);
                return Some([f64::from(x) * 0.0254, f64::from(y) * 0.0254]);
            }
            b"IDAT" | b"IEND" => return None,
            _ => {}
        }
        at = at.checked_add(12 + len)?;
    }
    None
}

/// A JPEG's JFIF `APP0` density (units 1: per inch, 2: per centimetre), as
/// pixels per inch; `None` without one or with units 0 (an aspect ratio).
fn jfif_ppi(bytes: &[u8]) -> Option<[f64; 2]> {
    let app0 = bytes.get(2..20)?;
    if app0[0..2] != [0xFF, 0xE0] || &app0[4..9] != b"JFIF\0" {
        return None;
    }
    let per_inch = match app0[11] {
        1 => 1.0,
        2 => 2.54,
        _ => return None,
    };
    let x = f64::from(u16::from_be_bytes([app0[12], app0[13]]));
    let y = f64::from(u16::from_be_bytes([app0[14], app0[15]]));
    Some([x * per_inch, y * per_inch])
}

/// A TIFF's resolution from GDAL's `TIFFTAG_*RESOLUTION` (unit 2 is
/// inches, 3 centimetres; 1, no unit, is an aspect ratio only).
fn tiff_ppi(ds: &Dataset) -> Option<[f64; 2]> {
    let number = |key: &str| {
        ds.metadata_item(key, "")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
    };
    let per_inch = match ds.metadata_item("TIFFTAG_RESOLUTIONUNIT", "")?.trim() {
        u if u.starts_with('2') => 1.0,
        u if u.starts_with('3') => 2.54,
        _ => return None,
    };
    let x = number("TIFFTAG_XRESOLUTION")?;
    let y = number("TIFFTAG_YRESOLUTION").unwrap_or(x);
    Some([x * per_inch, y * per_inch])
}

/// The embedded ICC profile's name: GDAL's `SOURCE_ICC_PROFILE_NAME` (a
/// PNG's `iCCP` name), else the profile's own description (`desc`), else
/// a generic name; `None` without a profile.
fn profile(ds: &Dataset) -> Option<String> {
    if let Some(name) = ds.metadata_item("SOURCE_ICC_PROFILE_NAME", "COLOR_PROFILE") {
        let name = name.trim();
        if !name.is_empty() {
            return Some(clean(name));
        }
    }
    let encoded = ds.metadata_item("SOURCE_ICC_PROFILE", "COLOR_PROFILE")?;
    Some(
        base64_decode(&encoded)
            .as_deref()
            .and_then(icc_description)
            .map_or_else(|| "embedded ICC profile".into(), |d| clean(&d)),
    )
}

/// `name` without control characters, at most 255 bytes, as an image node
/// records it.
fn clean(name: &str) -> String {
    let mut out: String = name.chars().filter(|c| !c.is_control()).collect();
    while out.len() > carto_core::art::image::MAX_IMAGE_TEXT_BYTES {
        out.pop();
    }
    if out.trim().is_empty() {
        "embedded ICC profile".into()
    } else {
        out.trim().to_string()
    }
}

/// Standard base64 (as GDAL encodes `SOURCE_ICC_PROFILE`), padding and
/// whitespace ignored; `None` on any other character.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// An ICC profile's description: its `desc` tag, a version 2
/// `textDescriptionType` (ASCII) or a version 4 `multiLocalizedUnicodeType`
/// (its first record, UTF-16BE).
fn icc_description(icc: &[u8]) -> Option<String> {
    let u32_at = |at: usize| -> Option<u32> {
        icc.get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let count = u32_at(128)? as usize;
    for i in 0..count.min(256) {
        let entry = 132 + i * 12;
        if icc.get(entry..entry + 4)? != b"desc" {
            continue;
        }
        let offset = u32_at(entry + 4)? as usize;
        let size = u32_at(entry + 8)? as usize;
        let tag = icc.get(offset..offset.checked_add(size)?)?;
        return match tag.get(0..4)? {
            b"desc" => {
                let len = u32::from_be_bytes(tag.get(8..12)?.try_into().ok()?) as usize;
                let text = tag.get(12..12usize.checked_add(len)?)?;
                let text = text.split(|b| *b == 0).next()?;
                Some(String::from_utf8_lossy(text).into_owned())
            }
            b"mluc" => {
                let records = u32::from_be_bytes(tag.get(8..12)?.try_into().ok()?);
                if records == 0 {
                    return None;
                }
                let len = u32::from_be_bytes(tag.get(20..24)?.try_into().ok()?) as usize;
                let at = u32::from_be_bytes(tag.get(24..28)?.try_into().ok()?) as usize;
                let units: Vec<u16> = tag
                    .get(at..at.checked_add(len)?)?
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                Some(String::from_utf16_lossy(&units))
            }
            _ => None,
        };
    }
    None
}

/// What the image is, without decoding its pixels; refused as the module
/// says.
pub fn probe_placed_image(bytes: &[u8]) -> Result<PlacedImageInfo, PlacedImageError> {
    with_dataset(bytes, |format, ds| {
        let (w, h, bands) = check(format, ds)?;
        Ok(PlacedImageInfo {
            format,
            width: w as u32,
            height: h as u32,
            bands,
            ppi: resolution(format, bytes, ds),
            profile: profile(ds),
        })
    })
}

/// Decode `bytes` to straight RGBA, refused as the module says. Grey and
/// grey-alpha are spread to RGB; a palette is expanded with its alpha; an
/// image without alpha is opaque.
pub fn decode_placed_image(bytes: &[u8]) -> Result<PlacedImagePixels, PlacedImageError> {
    with_dataset(bytes, |format, ds| {
        let (w, h, count) = check(format, ds)?;
        let failed = |e: gdal::errors::GdalError| PlacedImageError::Undecodable {
            format,
            message: e.to_string(),
        };
        let n = w * h;
        let mut rgba = vec![255u8; n * 4];
        let first = ds.rasterband(1).map_err(failed)?;
        if let Some(palette) = first.color_table() {
            let indices = first.read_band_as::<u8>().map_err(failed)?;
            for (i, index) in indices.data().iter().enumerate() {
                let c = palette.entry_as_rgb(*index as usize).ok_or_else(|| {
                    PlacedImageError::Undecodable {
                        format,
                        message: "an index outside the image's palette".into(),
                    }
                })?;
                for (k, v) in [c.r, c.g, c.b, c.a].into_iter().enumerate() {
                    rgba[i * 4 + k] = v.clamp(0, 255) as u8;
                }
            }
        } else {
            let read = |b: usize| -> Result<Vec<u8>, PlacedImageError> {
                Ok(ds
                    .rasterband(b)
                    .map_err(failed)?
                    .read_band_as::<u8>()
                    .map_err(failed)?
                    .into_shape_and_vec()
                    .1)
            };
            let grey = count <= 2;
            for k in 0..3 {
                let band = read(if grey { 1 } else { k + 1 })?;
                for (i, v) in band.into_iter().enumerate() {
                    rgba[i * 4 + k] = v;
                }
            }
            if count == 2 || count == 4 {
                for (i, v) in read(count)?.into_iter().enumerate() {
                    rgba[i * 4 + 3] = v;
                }
            }
        }
        Ok(PlacedImagePixels {
            width: w as u32,
            height: h as u32,
            rgba,
        })
    })
}

/// Synthetic PNG, JPEG and TIFF files written with GDAL, for tests here and
/// in the crates above (owner decision D-3: no binary fixtures are
/// committed).
#[doc(hidden)]
pub mod test_images {
    use gdal::raster::{Buffer, RasterCreationOptions};
    use gdal::{DriverManager, Metadata};

    /// An image `w` × `h` with `bands` 8-bit bands of `pixel(x, y)` (one
    /// value per band), written by GDAL's `driver` (`"PNG"`, `"JPEG"` or
    /// `"GTiff"`) with `options` (`"QUALITY=95"`) and the metadata `tags`
    /// (`TIFFTAG_XRESOLUTION=300`, which the GTiff driver writes and the
    /// PNG and JPEG drivers do not), and returned as the file's bytes.
    pub fn encode(
        driver: &str,
        w: usize,
        h: usize,
        bands: usize,
        options: &[&str],
        tags: &[(&str, &str)],
        pixel: impl Fn(usize, usize) -> Vec<u8>,
    ) -> Vec<u8> {
        let mut source = DriverManager::get_driver_by_name("MEM")
            .unwrap()
            .create_with_band_type::<u8, _>("", w, h, bands)
            .unwrap();
        for b in 0..bands {
            let data: Vec<u8> = (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .map(|(x, y)| pixel(x, y)[b])
                .collect();
            let mut buffer = Buffer::new((w, h), data);
            source
                .rasterband(b + 1)
                .unwrap()
                .write((0, 0), (w, h), &mut buffer)
                .unwrap();
        }
        for (k, v) in tags {
            source.set_metadata_item(k, v, "").unwrap();
        }
        let path = format!(
            "/vsimem/carto-test-image-{}-{}",
            std::process::id(),
            super::ID.fetch_add(1, super::Ordering::Relaxed)
        );
        let options = RasterCreationOptions::from_iter(options.iter().copied());
        source
            .create_copy(
                &DriverManager::get_driver_by_name(driver).unwrap(),
                &path,
                &options,
            )
            .unwrap()
            .close()
            .unwrap();
        let bytes = gdal::vsi::get_vsi_mem_file_bytes_owned(&path).unwrap();
        let _ = gdal::vsi::unlink_mem_file(&path);
        bytes
    }

    /// An RGB PNG `w` × `h` of `pixel(x, y)` declaring `ppi` pixels per
    /// inch in its `pHYs` chunk.
    pub fn png_with_ppi(w: u32, h: u32, ppi: f64, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let per_metre = (ppi / 0.0254).round() as u32;
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: per_metre,
            yppu: per_metre,
            unit: png::Unit::Meter,
        }));
        let data: Vec<u8> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| pixel(x, y))
            .collect();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    /// A 4 × 4 single-band 16-bit GeoTIFF: readable, but not placeable.
    pub fn sixteen_bit_tiff() -> Vec<u8> {
        let source = DriverManager::get_driver_by_name("MEM")
            .unwrap()
            .create_with_band_type::<u16, _>("", 4, 4, 1)
            .unwrap();
        let path = format!(
            "/vsimem/carto-test-image-u16-{}-{}.tif",
            std::process::id(),
            super::ID.fetch_add(1, super::Ordering::Relaxed)
        );
        source
            .create_copy(
                &DriverManager::get_driver_by_name("GTiff").unwrap(),
                &path,
                &RasterCreationOptions::default(),
            )
            .unwrap()
            .close()
            .unwrap();
        let bytes = gdal::vsi::get_vsi_mem_file_bytes_owned(&path).unwrap();
        let _ = gdal::vsi::unlink_mem_file(&path);
        bytes
    }

    /// An RGB image of four solid quadrants, red top-left, green top-right,
    /// blue bottom-left and white bottom-right.
    pub fn quadrants(driver: &str, w: usize, h: usize, options: &[&str]) -> Vec<u8> {
        encode(driver, w, h, 3, options, &[], |x, y| {
            match (x < w / 2, y < h / 2) {
                (true, true) => vec![255, 0, 0],
                (false, true) => vec![0, 255, 0],
                (true, false) => vec![0, 0, 255],
                (false, false) => vec![255, 255, 255],
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::test_images::{encode, quadrants};
    use super::*;

    #[test]
    fn png_jpeg_and_tiff_probe_and_decode_with_their_resolution() {
        let halves = |x: usize, _| {
            if x < 20 {
                vec![255, 0, 0]
            } else {
                vec![0, 0, 255]
            }
        };
        let png = super::test_images::png_with_ppi(40, 20, 300.0, |x, y| {
            halves(x as usize, y as usize).try_into().unwrap()
        });
        let jpeg = encode("JPEG", 40, 20, 3, &["QUALITY=95"], &[], halves);
        let tiff = encode(
            "GTiff",
            40,
            20,
            3,
            &[],
            &[
                ("TIFFTAG_XRESOLUTION", "118.11"),
                ("TIFFTAG_YRESOLUTION", "118.11"),
                ("TIFFTAG_RESOLUTIONUNIT", "3"),
            ],
            halves,
        );
        for (driver, format, bytes, ppi) in [
            ("PNG", "png", png, Some(300.0)),
            ("JPEG", "jpeg", jpeg, None),
            ("GTiff", "tiff", tiff, Some(300.0)),
        ] {
            assert_eq!(sniff_placed_image(&bytes), Some(format), "{driver}");
            let info = probe_placed_image(&bytes).unwrap();
            assert_eq!(
                (info.format, info.width, info.height, info.bands),
                (format, 40, 20, 3)
            );
            assert_eq!(info.profile, None);
            if driver == "JPEG" {
                // GDAL writes JFIF density units 1:1, no unit.
                assert_eq!(jfif_ppi(&bytes), None);
            }
            match (ppi, info.ppi) {
                (Some(want), Some([x, y])) => {
                    assert!(
                        (x - want).abs() < 0.1 && (y - want).abs() < 0.1,
                        "{driver}: {x}"
                    )
                }
                // GDAL's JPEG writer declares a 1:1 aspect, no density.
                (None, None) => {}
                (want, got) => panic!("{driver}: {want:?} {got:?}"),
            }
            let image = decode_placed_image(&bytes).unwrap();
            assert_eq!((image.width, image.height), (40, 20));
            let at = |x: usize, y: usize| &image.rgba[(y * 40 + x) * 4..][..4];
            // JPEG is lossy: near the colour, not on it.
            let near = |p: &[u8], c: [u8; 4]| p.iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 24);
            assert!(
                near(at(5, 10), [255, 0, 0, 255]),
                "{driver}: {:?}",
                at(5, 10)
            );
            assert!(
                near(at(35, 10), [0, 0, 255, 255]),
                "{driver}: {:?}",
                at(35, 10)
            );
        }
    }

    #[test]
    fn grey_alpha_and_palette_images_spread_to_rgba() {
        let grey = encode("PNG", 4, 4, 2, &[], &[], |_, _| vec![100, 50]);
        let image = decode_placed_image(&grey).unwrap();
        assert_eq!(&image.rgba[..4], &[100, 100, 100, 50]);
        let rgba = encode("GTiff", 4, 4, 4, &[], &[], |_, _| vec![1, 2, 3, 4]);
        assert_eq!(
            &decode_placed_image(&rgba).unwrap().rgba[..4],
            &[1, 2, 3, 4]
        );
        let quads = quadrants("PNG", 8, 8, &[]);
        let image = decode_placed_image(&quads).unwrap();
        assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&image.rgba[(7 * 8 + 7) * 4..][..4], &[255, 255, 255, 255]);
    }

    #[test]
    fn other_files_are_refused_with_what_was_found() {
        assert_eq!(
            probe_placed_image(b"<svg/>"),
            Err(PlacedImageError::NotAnImage)
        );
        assert_eq!(PlacedImageError::NotAnImage.code(), "unsupported");
        assert!(matches!(
            probe_placed_image(b"\x89PNG\r\n\x1a\nbroken"),
            Err(PlacedImageError::Undecodable { format: "png", .. })
        ));
        // A 16-bit TIFF is read but not placed.
        let bytes = super::test_images::sixteen_bit_tiff();
        let refused = probe_placed_image(&bytes).unwrap_err();
        assert!(
            matches!(&refused, PlacedImageError::Unsupported { format: "tiff", found } if found.contains("UInt16")),
            "{refused}"
        );
        // Larger than a side may be: refused from the header alone.
        let wide = encode("GTiff", 16_385, 1, 1, &["COMPRESS=DEFLATE"], &[], |_, _| {
            vec![0]
        });
        let refused = probe_placed_image(&wide).unwrap_err();
        assert_eq!(
            refused,
            PlacedImageError::TooLarge {
                width: 16_385,
                height: 1
            }
        );
        assert_eq!(refused.code(), "range");
        assert!(decode_placed_image(&wide).is_err());
    }

    #[test]
    fn jfif_density_reads_per_inch_and_per_centimetre() {
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16];
        jpeg.extend(b"JFIF\0\x01\x01");
        jpeg.extend([1, 0x01, 0x2C, 0x00, 0x96, 0, 0]);
        assert_eq!(jfif_ppi(&jpeg), Some([300.0, 150.0]));
        jpeg[13] = 2;
        assert_eq!(jfif_ppi(&jpeg), Some([300.0 * 2.54, 150.0 * 2.54]));
        jpeg[13] = 0;
        assert_eq!(jfif_ppi(&jpeg), None);
        assert_eq!(png_ppi(b"\x89PNG\r\n\x1a\n"), None);
    }

    #[test]
    fn icc_profile_names_are_read_from_v2_and_v4_desc_tags() {
        // A v2 header with one `desc` textDescriptionType tag.
        let mut icc = vec![0u8; 128];
        let text = b"Display P3\0";
        let mut tag = b"desc\0\0\0\0".to_vec();
        tag.extend((text.len() as u32).to_be_bytes());
        tag.extend(text);
        icc.extend(1u32.to_be_bytes());
        icc.extend(b"desc");
        icc.extend(144u32.to_be_bytes());
        icc.extend((tag.len() as u32).to_be_bytes());
        icc.extend(&tag);
        assert_eq!(icc_description(&icc).as_deref(), Some("Display P3"));
        // v4: mluc, one UTF-16BE record.
        let name: Vec<u8> = "sRGB".encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut mluc = b"mluc\0\0\0\0".to_vec();
        mluc.extend(1u32.to_be_bytes());
        mluc.extend(12u32.to_be_bytes());
        mluc.extend(b"enUS");
        mluc.extend((name.len() as u32).to_be_bytes());
        mluc.extend(28u32.to_be_bytes());
        mluc.extend(&name);
        let mut icc4 = vec![0u8; 128];
        icc4.extend(1u32.to_be_bytes());
        icc4.extend(b"desc");
        icc4.extend(144u32.to_be_bytes());
        icc4.extend((mluc.len() as u32).to_be_bytes());
        icc4.extend(&mluc);
        assert_eq!(icc_description(&icc4).as_deref(), Some("sRGB"));
        assert_eq!(icc_description(&[0; 10]), None);
        assert_eq!(base64_decode("aGk=").unwrap(), b"hi");
        assert_eq!(base64_decode("a*"), None);
        assert_eq!(clean("a\u{7}b"), "ab");
    }
}
