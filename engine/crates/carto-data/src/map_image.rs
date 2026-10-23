//! A PNG or JPEG map image (a WMS GetMap answer, a WMTS tile) decoded to
//! straight RGBA (#348), in memory through GDAL's `/vsimem/` and only with
//! the PNG and JPEG drivers: an answer is never handed to another driver
//! (a VRT or WMS document in a 200 would otherwise be followed).

use std::sync::atomic::{AtomicU64, Ordering};

use gdal::{Dataset, DatasetOptions, GdalOpenFlags};

use crate::DataError;

/// The most pixels one image may decode to (4096 × 4096).
pub const MAX_IMAGE_PIXELS: usize = 4096 * 4096;

/// A decoded image: `width × height × 4` straight RGBA bytes, row-major.
#[derive(Debug, Clone, PartialEq)]
pub struct MapImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Which format the bytes are, by their first bytes: `image/png`
/// (`89 50 4E 47`), `image/jpeg` (`FF D8 FF`), or `None`.
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// Decode `bytes` (PNG or JPEG, per [`sniff_image`]) to RGBA. Grey and
/// grey-alpha images are spread to RGB; a palette is expanded with its
/// alpha; an image without alpha is opaque.
pub fn decode_map_image(mut bytes: Vec<u8>) -> Result<MapImage, DataError> {
    let driver = match sniff_image(&bytes) {
        Some("image/png") => "PNG",
        Some(_) => "JPEG",
        None => return Err(DataError::Other("not a PNG or JPEG image".into())),
    };
    static ID: AtomicU64 = AtomicU64::new(0);
    let path = format!(
        "/vsimem/carto-map-image-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    );
    let _file = gdal::vsi::create_mem_file_from_ref(&path, &mut bytes)?;
    let options = DatasetOptions {
        open_flags: GdalOpenFlags::GDAL_OF_RASTER | GdalOpenFlags::GDAL_OF_READONLY,
        allowed_drivers: Some(&[driver]),
        ..Default::default()
    };
    // SAFETY: a valid handler, popped on this thread right after the call.
    unsafe { gdal_sys::CPLPushErrorHandler(Some(gdal_sys::CPLQuietErrorHandler)) };
    let ds = Dataset::open_ex(&path, options);
    unsafe { gdal_sys::CPLPopErrorHandler() };
    let ds = ds.map_err(|e| DataError::Other(format!("the image does not decode: {e}")))?;
    let (w, h) = ds.raster_size();
    let count = ds.raster_count();
    if w == 0 || h == 0 || w.saturating_mul(h) > MAX_IMAGE_PIXELS || !(1..=4).contains(&count) {
        return Err(DataError::Other(format!(
            "the image is {w}×{h} with {count} bands; at most 4096×4096 with 1 to 4"
        )));
    }
    let n = w * h;
    let mut rgba = vec![255u8; n * 4];
    let first = ds.rasterband(1)?;
    if let Some(palette) = first.color_table() {
        let indices = first.read_band_as::<u8>()?;
        for (i, index) in indices.data().iter().enumerate() {
            let c = palette
                .entry_as_rgb(*index as usize)
                .ok_or_else(|| DataError::Other("an index outside the image's palette".into()))?;
            for (k, v) in [c.r, c.g, c.b, c.a].into_iter().enumerate() {
                rgba[i * 4 + k] = v.clamp(0, 255) as u8;
            }
        }
    } else {
        let read = |b: usize| -> Result<Vec<u8>, DataError> {
            Ok(ds
                .rasterband(b)?
                .read_band_as::<u8>()?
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
    Ok(MapImage {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_images_decode_by_magic_and_refuse_others() {
        let png = carto_testkit::tiles::png(1, 0, 0, 8);
        assert_eq!(sniff_image(&png), Some("image/png"));
        let image = decode_map_image(png).unwrap();
        assert_eq!((image.width, image.height), (8, 8));
        assert_eq!(image.rgba.len(), 8 * 8 * 4);
        assert!(image.rgba.chunks(4).all(|p| p[3] == 255));
        assert_eq!(sniff_image(b"<?xml version"), None);
        assert!(decode_map_image(b"<GDAL_WMS/>".to_vec()).is_err());
        // PNG magic with a broken body is refused, not followed.
        assert!(decode_map_image(b"\x89PNG\r\n\x1a\nbroken".to_vec()).is_err());
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
    }
}
