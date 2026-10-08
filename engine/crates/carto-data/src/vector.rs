use std::path::Path;

use carto_core::Crs;
use gdal::Dataset;
use gdal::vector::LayerAccess;

use crate::DataError;

#[derive(Debug, Clone, PartialEq)]
pub struct VectorLayerInfo {
    pub name: String,
    pub feature_count: u64,
    pub crs: Option<Crs>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorInfo {
    pub driver: String,
    pub layers: Vec<VectorLayerInfo>,
}

pub fn vector_info(path: &Path) -> Result<VectorInfo, DataError> {
    let ds = Dataset::open(path)?;
    let mut layers = Vec::new();
    for layer in ds.layers() {
        let crs = layer.spatial_ref().and_then(|srs| crs_from_srs(&srs));
        layers.push(VectorLayerInfo {
            name: layer.name(),
            feature_count: layer.feature_count(),
            crs,
        });
    }
    Ok(VectorInfo {
        driver: ds.driver().short_name(),
        layers,
    })
}

/// CRS of the first layer, if GDAL can identify it.
pub fn vector_crs(path: &Path) -> Option<Crs> {
    vector_info(path).ok()?.layers.into_iter().next()?.crs
}

fn crs_from_srs(srs: &gdal::spatial_ref::SpatialRef) -> Option<Crs> {
    match (srs.auth_name(), srs.auth_code().ok()) {
        (Some(name), Some(code)) if name.eq_ignore_ascii_case("EPSG") && code > 0 => {
            Some(Crs::Epsg { code: code as u32 })
        }
        _ => srs
            .to_wkt()
            .ok()
            .filter(|w| !w.is_empty())
            .map(|definition| Crs::Proj { definition }),
    }
}
