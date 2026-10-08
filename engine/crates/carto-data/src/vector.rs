use std::path::Path;

use carto_core::Crs;
use gdal::Dataset;
use gdal::spatial_ref::SpatialRef;
use gdal::vector::LayerAccess;

use crate::DataError;

/// Check that `definition` is a geographic or projected CRS that PROJ
/// understands: an authority code (`EPSG:8857`, `ESRI:54030`), a PROJ string,
/// WKT or PROJJSON. Run this before a CRS reaches the project, because DuckDB's
/// `ST_Transform` only fails at render time, with an opaque error.
///
/// File paths and URLs are refused: GDAL would read or fetch them, but DuckDB
/// cannot use them, and the agent must not be able to make the engine do so.
pub fn validate_crs(definition: &str) -> Result<(), DataError> {
    let d = definition.trim();
    let invalid = |reason: &str| {
        const MAX: usize = 60;
        let shown = if d.chars().count() > MAX {
            format!("{}…", d.chars().take(MAX - 1).collect::<String>())
        } else {
            d.to_string()
        };
        DataError::InvalidCrs {
            definition: shown,
            reason: reason.to_string(),
        }
    };
    if d.is_empty() {
        return Err(invalid("it is empty"));
    }
    let is_path = d.starts_with(['/', '~', '.']) || d.to_ascii_lowercase().starts_with("dict:");
    let is_url = d.split_once("://").is_some_and(|(scheme, _)| {
        !scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_alphabetic())
    });
    if is_path || is_url {
        return Err(invalid("file paths and URLs are not accepted"));
    }
    let srs = SpatialRef::from_definition(d).map_err(|_| invalid("PROJ does not recognise it"))?;
    if !(srs.is_geographic() || srs.is_projected()) {
        return Err(invalid("it is not a geographic or projected CRS"));
    }
    Ok(())
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_map_projections() {
        let wkt = SpatialRef::from_epsg(3857).unwrap().to_wkt().unwrap();
        for ok in [
            "EPSG:3857",
            "EPSG:8857",
            "EPSG:4326",
            "ESRI:54030",
            "+proj=robin +datum=WGS84",
            " EPSG:2056 ",
            wkt.as_str(),
        ] {
            validate_crs(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
    }

    #[test]
    fn rejects_unusable_definitions() {
        for (bad, reason) in [
            ("", "empty"),
            ("EPSG:999999", "recognise"),
            ("not a projection", "recognise"),
            ("EPSG:5703", "geographic or projected"), // vertical (NAVD88 height)
            ("EPSG:4978", "geographic or projected"), // geocentric
            ("/etc/hosts", "file paths"),
            ("./crs.prj", "file paths"),
            ("https://example.com/crs.prj", "URLs"),
        ] {
            match validate_crs(bad) {
                Err(DataError::InvalidCrs { reason: r, .. }) => {
                    assert!(r.contains(reason), "{bad}: {r}")
                }
                other => panic!("{bad}: expected InvalidCrs, got {other:?}"),
            }
        }
        let long = format!("+proj=nonsense {}", "x".repeat(200));
        let msg = validate_crs(&long).unwrap_err().to_string();
        assert!(msg.chars().count() < 140, "{msg}");
    }
}
