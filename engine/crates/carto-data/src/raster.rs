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
    /// GDAL affine geotransform `[x0, dx, rx, y0, ry, dy]`.
    pub geo_transform: Option<[f64; 6]>,
    pub crs_wkt: Option<String>,
}

pub fn raster_info(path: &Path) -> Result<RasterInfo, DataError> {
    let ds = Dataset::open(path)?;
    let (width, height) = ds.raster_size();
    let bands = ds.raster_count() as u32;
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

/// An 8-bit RGB(A) GeoTIFF written strip by strip through GDAL's GTiff
/// driver: tiled, compressed as asked, BigTIFF when it could pass 4 GB, and
/// with the geotransform and CRS set at creation, so every TIFF it writes
/// is a GeoTIFF. With `alpha` the fourth band is unassociated (straight)
/// alpha, as in the strips' unpremultiplied RGBA; without, the strips'
/// alpha is dropped.
pub struct GeoTiffWriter {
    ds: Dataset,
    width: usize,
    alpha: bool,
    band: Vec<u8>,
}

impl GeoTiffWriter {
    /// Create `path`, replacing a file there. `geo_transform` is GDAL's
    /// `[x0, dx, 0, y0, 0, dy]`, from the top-left corner of the top-left
    /// pixel; `crs_wkt` is the map CRS as WKT ([`crs_wkt`]).
    pub fn create(
        path: &Path,
        width: u32,
        height: u32,
        alpha: bool,
        compression: TiffCompression,
        geo_transform: [f64; 6],
        crs_wkt: &str,
    ) -> Result<Self, DataError> {
        let driver = DriverManager::get_driver_by_name("GTiff")?;
        let mut options = vec![
            format!("COMPRESS={}", compression.gdal_name()),
            "TILED=YES".to_string(),
            "BIGTIFF=IF_SAFER".to_string(),
            "PHOTOMETRIC=RGB".to_string(),
        ];
        if alpha {
            options.push("ALPHA=UNASSOCIATED".to_string());
        }
        let options = RasterCreationOptions::from_iter(options);
        let bands = if alpha { 4 } else { 3 };
        let mut ds = driver.create_with_band_type_with_options::<u8, _>(
            path,
            width as usize,
            height as usize,
            bands,
            &options,
        )?;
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
            width: width as usize,
            alpha,
            band: Vec::new(),
        })
    }

    /// Write `height` rows of unpremultiplied RGBA8 (`width × height × 4`
    /// bytes, row-major) starting at row `y`.
    pub fn write_strip(&mut self, y: u32, height: u32, rgba: &[u8]) -> Result<(), DataError> {
        let height = height as usize;
        let bands = if self.alpha { 4 } else { 3 };
        for b in 0..bands {
            let mut data = std::mem::take(&mut self.band);
            data.clear();
            data.extend(rgba.chunks_exact(4).map(|p| p[b]));
            let mut buffer = Buffer::new((self.width, height), data);
            self.ds
                .rasterband(b + 1)?
                .write((0, y as isize), (self.width, height), &mut buffer)?;
            self.band = buffer.into_shape_and_vec().1;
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

    /// A 40×30 TIFF of a red square with a transparent border, written in
    /// two strips.
    fn write(path: &Path, alpha: bool, compression: TiffCompression) {
        let (w, h) = (40u32, 30u32);
        let gt = [1000.0, 5.0, 0.0, 2000.0, 0.0, -5.0];
        let wkt = crs_wkt("EPSG:8857").unwrap();
        let mut tiff = GeoTiffWriter::create(path, w, h, alpha, compression, gt, &wkt).unwrap();
        let pixel = |x: u32, y: u32| {
            if (5..35).contains(&x) && (5..25).contains(&y) {
                [255, 0, 0, 255]
            } else {
                [0, 0, 0, 0]
            }
        };
        for (y0, rows) in [(0, 16), (16, 14)] {
            let rgba: Vec<u8> = (y0..y0 + rows)
                .flat_map(|y| (0..w).flat_map(move |x| pixel(x, y)))
                .collect();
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
                write(&path, alpha, compression);
                let info = raster_info(&path).unwrap();
                assert_eq!(info.driver, "GTiff");
                assert_eq!((info.width, info.height), (40, 30));
                assert_eq!(info.bands, if alpha { 4 } else { 3 });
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
                if alpha {
                    let a = ds.rasterband(4).unwrap();
                    assert_eq!(a.color_interpretation(), ColorInterpretation::AlphaBand);
                }
                if alpha {
                    sizes.push((compression, std::fs::metadata(&path).unwrap().len()));
                }
            }
        }
        let size = |c| sizes.iter().find(|(k, _)| *k == c).unwrap().1;
        assert!(size(TiffCompression::Lzw) < size(TiffCompression::None));
        assert!(size(TiffCompression::Deflate) < size(TiffCompression::None));
    }
}
