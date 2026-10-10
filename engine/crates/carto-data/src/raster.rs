use std::path::Path;

use gdal::raster::{Buffer, ColorInterpretation, RasterCreationOptions};
use gdal::{Dataset, DriverManager};

use crate::DataError;

#[derive(Debug, Clone, PartialEq)]
pub struct RasterInfo {
    pub driver: String,
    pub width: usize,
    pub height: usize,
    pub bands: u32,
    /// GDAL's name of the first band's data type (`Byte`, `UInt16`, …),
    /// as `gdalinfo` prints it as `Type=`; `None` without bands.
    pub band_type: Option<String>,
    /// GDAL affine geotransform `[x0, dx, rx, y0, ry, dy]`.
    pub geo_transform: Option<[f64; 6]>,
    pub crs_wkt: Option<String>,
}

pub fn raster_info(path: &Path) -> Result<RasterInfo, DataError> {
    let ds = Dataset::open(path)?;
    let (width, height) = ds.raster_size();
    let bands = ds.raster_count() as u32;
    let band_type = (bands > 0)
        .then(|| ds.rasterband(1).map(|b| b.band_type().name()))
        .transpose()?;
    let geo_transform = ds.geo_transform().ok();
    let crs_wkt = ds
        .spatial_ref()
        .ok()
        .and_then(|s| s.to_wkt().ok())
        .filter(|w| !w.is_empty());
    Ok(RasterInfo {
        driver: ds.driver().short_name(),
        width,
        height,
        bands,
        band_type,
        geo_transform,
        crs_wkt,
    })
}

/// Compression of a GeoTIFF written by [`GeoTiffWriter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TiffCompression {
    None,
    #[default]
    Lzw,
    Deflate,
}

impl TiffCompression {
    fn gdal_name(self) -> &'static str {
        match self {
            TiffCompression::None => "NONE",
            TiffCompression::Lzw => "LZW",
            TiffCompression::Deflate => "DEFLATE",
        }
    }
}

/// The WKT of a CRS definition (`EPSG:8857`, a PROJ string, WKT, …), parsed
/// without file or network access as [`validate_crs`](crate::validate_crs)
/// parses it: what a GeoTIFF or a `.prj` file carries.
pub fn crs_wkt(definition: &str) -> Result<String, DataError> {
    let srs = crate::vector::spatial_ref_without_io(definition)
        .ok_or_else(|| DataError::invalid_crs(definition, "PROJ does not recognise it"))?;
    Ok(srs.to_wkt()?)
}

/// The ESRI WKT (WKT1, ESRI names) of a CRS definition, parsed as by
/// [`crs_wkt`]: what a `.prj` next to a world file holds, as ArcGIS and
/// GDAL's own `.prj` files have it.
pub fn crs_esri_wkt(definition: &str) -> Result<String, DataError> {
    let srs = crate::vector::spatial_ref_without_io(definition)
        .ok_or_else(|| DataError::invalid_crs(definition, "PROJ does not recognise it"))?;
    srs.morph_to_esri()?;
    Ok(srs.to_wkt()?)
}

/// How a [`GeoTiffWriter`] lays its file out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeoTiffLayout {
    pub width: u32,
    pub height: u32,
    /// A fourth, alpha band; without it the strips' alpha is dropped.
    pub alpha: bool,
    /// Bits per sample: 8 (`Byte` bands) or 16 (`UInt16`).
    pub bits: u8,
    pub compression: TiffCompression,
}

/// An RGB(A) GeoTIFF of 8 or 16 bits a sample written strip by strip
/// through GDAL's GTiff driver: tiled, compressed as asked (LZW and DEFLATE
/// with `PREDICTOR=2`, horizontal differencing, which shrinks a map's flat
/// fills further), BigTIFF when it could pass 4 GB (`BIGTIFF=IF_SAFER`), and
/// with the geotransform and CRS set at creation, so every TIFF it writes
/// is a GeoTIFF. With `alpha` the fourth band is unassociated (straight)
/// alpha, as in the strips' unpremultiplied RGBA.
pub struct GeoTiffWriter {
    ds: Dataset,
    layout: GeoTiffLayout,
    band8: Vec<u8>,
    band16: Vec<u16>,
}

impl GeoTiffWriter {
    /// Create `path`, replacing a file there. `geo_transform` is GDAL's
    /// `[x0, dx, 0, y0, 0, dy]`, from the top-left corner of the top-left
    /// pixel; `crs_wkt` is the map CRS as WKT ([`crs_wkt`]). Bits other
    /// than 8 and 16 are refused.
    pub fn create(
        path: &Path,
        layout: GeoTiffLayout,
        geo_transform: [f64; 6],
        crs_wkt: &str,
    ) -> Result<Self, DataError> {
        let driver = DriverManager::get_driver_by_name("GTiff")?;
        let mut options = vec![
            format!("COMPRESS={}", layout.compression.gdal_name()),
            "TILED=YES".to_string(),
            "BIGTIFF=IF_SAFER".to_string(),
            "PHOTOMETRIC=RGB".to_string(),
        ];
        if layout.compression != TiffCompression::None {
            options.push("PREDICTOR=2".to_string());
        }
        if layout.alpha {
            // Unassociated alpha, the strips' straight RGBA.
            options.push("ALPHA=NON-PREMULTIPLIED".to_string());
        }
        let options = RasterCreationOptions::from_iter(options);
        let bands = if layout.alpha { 4 } else { 3 };
        let (width, height) = (layout.width as usize, layout.height as usize);
        let mut ds = match layout.bits {
            8 => driver.create_with_band_type_with_options::<u8, _>(
                path, width, height, bands, &options,
            )?,
            16 => driver.create_with_band_type_with_options::<u16, _>(
                path, width, height, bands, &options,
            )?,
            bits => {
                return Err(DataError::Other(format!(
                    "a GeoTIFF export has 8 or 16 bits a sample, not {bits}"
                )));
            }
        };
        let colours = [
            ColorInterpretation::RedBand,
            ColorInterpretation::GreenBand,
            ColorInterpretation::BlueBand,
            ColorInterpretation::AlphaBand,
        ];
        for (i, colour) in colours.into_iter().take(bands).enumerate() {
            ds.rasterband(i + 1)?.set_color_interpretation(colour)?;
        }
        ds.set_geo_transform(&geo_transform)?;
        ds.set_projection(crs_wkt)?;
        Ok(GeoTiffWriter {
            ds,
            layout,
            band8: Vec::new(),
            band16: Vec::new(),
        })
    }

    /// Write `height` rows of unpremultiplied RGBA (row-major, `width ×
    /// height × 4` samples) starting at row `y`: bytes at 8 bits, at 16
    /// native-endian `u16`s, two bytes each.
    pub fn write_strip(&mut self, y: u32, height: u32, rgba: &[u8]) -> Result<(), DataError> {
        let size = (self.layout.width as usize, height as usize);
        let at = (0, y as isize);
        let bands = if self.layout.alpha { 4 } else { 3 };
        for b in 0..bands {
            let mut band = self.ds.rasterband(b + 1)?;
            if self.layout.bits == 16 {
                let mut data = std::mem::take(&mut self.band16);
                data.clear();
                data.extend(
                    rgba.chunks_exact(8)
                        .map(|p| u16::from_ne_bytes([p[2 * b], p[2 * b + 1]])),
                );
                let mut buffer = Buffer::new(size, data);
                band.write(at, size, &mut buffer)?;
                self.band16 = buffer.into_shape_and_vec().1;
            } else {
                let mut data = std::mem::take(&mut self.band8);
                data.clear();
                data.extend(rgba.chunks_exact(4).map(|p| p[b]));
                let mut buffer = Buffer::new(size, data);
                band.write(at, size, &mut buffer)?;
                self.band8 = buffer.into_shape_and_vec().1;
            }
        }
        // Write the strip's blocks out and drop them from GDAL's block
        // cache, which would otherwise hold the image up to GDAL_CACHEMAX
        // (5 % of RAM by default, 3 GB on a 64 GB Mac).
        self.ds.flush_cache()?;
        Ok(())
    }

    /// Flush and close the file.
    pub fn finish(self) -> Result<(), DataError> {
        let mut ds = self.ds;
        ds.flush_cache()?;
        Ok(ds.close()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdal::Metadata;

    /// The level a pixel's channel `c` has: a red square with a
    /// transparent border, in `bits` (255 or 65 535 at full).
    fn sample(x: u32, y: u32, c: usize, bits: u8) -> u16 {
        let full = if bits == 16 { u16::MAX } else { 255 };
        let inside = (5..35).contains(&x) && (5..25).contains(&y);
        match c {
            0 | 3 if inside => full,
            // A ramp in green, to tell the 16-bit levels apart.
            1 if inside && bits == 16 => (x * 1000 + y) as u16,
            _ => 0,
        }
    }

    /// A 40×30 TIFF of [`sample`]'s picture, written in two strips.
    fn write(path: &Path, alpha: bool, bits: u8, compression: TiffCompression) {
        let (width, height) = (40u32, 30u32);
        let gt = [1000.0, 5.0, 0.0, 2000.0, 0.0, -5.0];
        let wkt = crs_wkt("EPSG:8857").unwrap();
        let layout = GeoTiffLayout {
            width,
            height,
            alpha,
            bits,
            compression,
        };
        let mut tiff = GeoTiffWriter::create(path, layout, gt, &wkt).unwrap();
        for (y0, rows) in [(0, 16), (16, 14)] {
            let mut rgba = Vec::new();
            for y in y0..y0 + rows {
                for x in 0..width {
                    for c in 0..4 {
                        let v = sample(x, y, c, bits);
                        if bits == 16 {
                            rgba.extend(v.to_ne_bytes());
                        } else {
                            rgba.push(v as u8);
                        }
                    }
                }
            }
            tiff.write_strip(y0, rows, &rgba).unwrap();
        }
        tiff.finish().unwrap();
    }

    #[test]
    fn geotiffs_carry_size_bands_geotransform_and_crs() {
        let dir = tempfile::tempdir().unwrap();
        let mut sizes = Vec::new();
        for compression in [
            TiffCompression::None,
            TiffCompression::Lzw,
            TiffCompression::Deflate,
        ] {
            for alpha in [true, false] {
                let path = dir.path().join(format!("{compression:?}-{alpha}.tif"));
                write(&path, alpha, 8, compression);
                let info = raster_info(&path).unwrap();
                assert_eq!(info.driver, "GTiff");
                assert_eq!((info.width, info.height), (40, 30));
                assert_eq!(info.bands, if alpha { 4 } else { 3 });
                assert_eq!(info.band_type.as_deref(), Some("Byte"));
                assert_eq!(
                    info.geo_transform,
                    Some([1000.0, 5.0, 0.0, 2000.0, 0.0, -5.0])
                );
                let wkt = info.crs_wkt.unwrap();
                assert!(wkt.contains("Equal Earth"), "{wkt}");
                let ds = Dataset::open(&path).unwrap();
                let red = ds.rasterband(1).unwrap();
                let row = red.read_as::<u8>((0, 10), (40, 1), (40, 1), None).unwrap();
                assert_eq!(row.data()[2..7], [0, 0, 0, 255, 255]);
                // Horizontal differencing with either compression.
                let predictor = ds.metadata_item("PREDICTOR", "IMAGE_STRUCTURE");
                let expected = (compression != TiffCompression::None).then(|| "2".to_string());
                assert_eq!(predictor, expected, "{compression:?}");
                if alpha {
                    let a = ds.rasterband(4).unwrap();
                    assert_eq!(a.color_interpretation(), ColorInterpretation::AlphaBand);
                    sizes.push((compression, std::fs::metadata(&path).unwrap().len()));
                }
            }
        }
        let size = |c| sizes.iter().find(|(k, _)| *k == c).unwrap().1;
        assert!(size(TiffCompression::Lzw) < size(TiffCompression::None));
        assert!(size(TiffCompression::Deflate) < size(TiffCompression::None));
    }

    /// 16 bits: `UInt16` bands holding every level written, compressed or
    /// not; other depths are refused.
    #[test]
    fn sixteen_bit_geotiffs_keep_every_level() {
        let dir = tempfile::tempdir().unwrap();
        for compression in [TiffCompression::None, TiffCompression::Deflate] {
            let path = dir.path().join(format!("{compression:?}-16.tif"));
            write(&path, true, 16, compression);
            let info = raster_info(&path).unwrap();
            assert_eq!(info.bands, 4);
            assert_eq!(info.band_type.as_deref(), Some("UInt16"));
            let ds = Dataset::open(&path).unwrap();
            for (b, c) in [(1, 0), (2, 1), (4, 3)] {
                let band = ds.rasterband(b).unwrap();
                let all = band
                    .read_as::<u16>((0, 0), (40, 30), (40, 30), None)
                    .unwrap();
                let expected: Vec<u16> = (0..30)
                    .flat_map(|y| (0..40).map(move |x| sample(x, y, c, 16)))
                    .collect();
                assert!(all.data() == expected.as_slice(), "band {b}");
            }
        }
        let layout = GeoTiffLayout {
            width: 4,
            height: 4,
            alpha: false,
            bits: 12,
            compression: TiffCompression::Lzw,
        };
        let wkt = crs_wkt("EPSG:3857").unwrap();
        let err = GeoTiffWriter::create(&dir.path().join("12.tif"), layout, [0.0; 6], &wkt)
            .err()
            .unwrap();
        assert!(err.to_string().contains("8 or 16 bits"), "{err}");
    }
}
