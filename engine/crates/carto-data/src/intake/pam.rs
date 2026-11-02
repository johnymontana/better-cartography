//! Permit only the self-contained georeferencing and scalar band controls
//! of a GDAL persistent auxiliary metadata file. PAM supports external
//! datasets in other elements, so validate prior to GDAL opening the TIFF.
use super::problem;
use crate::DataError;
use std::path::Path;

pub(super) fn qualify(path: &Path, bytes: u64) -> Result<(), DataError> {
    if bytes > 256 * 1024 {
        return Err(problem("Raster auxiliary metadata exceeds 256 KiB"));
    }
    let xml = std::fs::read_to_string(path).map_err(problem)?;
    let doc = roxmltree::Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
        },
    )
    .map_err(problem)?;
    let root = doc.root_element();
    if !root.has_tag_name("PAMDataset") || root.attributes().len() != 0 {
        return Err(problem("Unsupported auxiliary raster root"));
    }
    for node in root.descendants().skip(1).filter(|n| n.is_element()) {
        let key = node.tag_name().name();
        let parent = node.parent_element().map(|p| p.tag_name().name());
        let attrs = match (parent, key) {
            (Some("PAMDataset"), "SRS") => {
                if node
                    .attributes()
                    .any(|a| a.name() != "dataAxisToSRSAxisMapping")
                    || node.attribute("dataAxisToSRSAxisMapping").is_some_and(|s| {
                        s.len() > 20 || s.split(',').any(|v| v.parse::<i8>().is_err())
                    })
                {
                    false
                } else {
                    crate::vector::spatial_ref_without_io(node.text().unwrap_or("")).is_some()
                }
            }
            (Some("PAMDataset"), "GeoTransform") => {
                node.attributes().len() == 0
                    && node.text().is_some_and(|s| {
                        let values = s
                            .split(',')
                            .map(|n| n.trim().parse::<f64>())
                            .collect::<Result<Vec<_>, _>>();
                        values.is_ok_and(|v| v.len() == 6 && v.iter().all(|n| n.is_finite()))
                    })
            }
            (Some("PAMDataset"), "PAMRasterBand") => {
                node.attributes().len() == 1
                    && node
                        .attribute("band")
                        .and_then(|n| n.parse::<u16>().ok())
                        .is_some_and(|n| (1..=2048).contains(&n))
            }
            (Some("PAMRasterBand"), "UnitType" | "Description") => {
                node.attributes().len() == 0 && node.text().is_none_or(|s| s.len() <= 256)
            }
            (Some("PAMRasterBand"), "Scale" | "Offset" | "NoDataValue") => {
                node.attributes().len() == 0
                    && node
                        .text()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .is_some()
            }
            _ => false,
        };
        if !attrs {
            return Err(problem(format!(
                "Unqualified raster auxiliary metadata {key:?}. Export a self-contained GeoTIFF before importing."
            )));
        }
    }
    Ok(())
}
