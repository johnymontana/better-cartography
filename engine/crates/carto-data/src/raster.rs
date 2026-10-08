use std::path::Path;

use gdal::Dataset;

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
