//! Bounded source-perimeter fitting for the authoring import sheet.
use super::{Result, TerrainSourceInfo, invalid};
use carto_core::{Crs, terrain::ProcessingGrid};
use carto_terrain::TerrainReadControl;
use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};

/// Fit sampled affine source perimeters, then snap outward to a metre grid.
/// This chooses a requested extent, not the pinned execution operation: #29
/// preparation still validates its entire AOI and every sampling footprint.
pub fn fit_processing_grid(
    infos: &[TerrainSourceInfo],
    crs: &Crs,
    resolution_m: f64,
    control: &TerrainReadControl,
) -> Result<ProcessingGrid> {
    control.check_cancelled()?;
    if infos.is_empty() || infos.len() > 256 || !resolution_m.is_finite() || resolution_m <= 0. {
        return Err(invalid(
            "choose 1–256 sources and a positive finite metre resolution",
        ));
    }
    let _scratch = control.reserve_bytes(64 * 1024)?;
    let mut target = SpatialRef::from_definition(&crs.to_auth_string())
        .map_err(|_| invalid("invalid processing CRS"))?;
    if !target.is_projected() || (target.linear_units() - 1.).abs() > 1e-12 {
        return Err(invalid(
            "processing CRS must be projected with metre horizontal units",
        ));
    }
    target.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let mut extent = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for info in infos {
        let source = &info.source;
        let definition = source.horizontal_crs.as_ref().ok_or_else(|| {
            invalid("source CRS is unknown; approve it before choosing its extent")
        })?;
        let affine = source
            .geo_transform
            .ok_or_else(|| invalid("source has no affine georeferencing"))?;
        let [width, height] = source
            .size
            .ok_or_else(|| invalid("source has no dimensions"))?;
        let mut from = SpatialRef::from_definition(&definition.to_auth_string())
            .map_err(|_| invalid("source CRS is invalid"))?;
        from.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        let transform = CoordTransform::new(&from, &target)
            .map_err(|_| invalid("cannot transform source extent into processing CRS"))?;
        for step in 0..=64 {
            control.check_cancelled()?;
            let t = f64::from(step) / 64.;
            for [col, row] in [
                [t * width as f64, 0.],
                [width as f64, t * height as f64],
                [(1. - t) * width as f64, height as f64],
                [0., (1. - t) * height as f64],
            ] {
                let mut x = [affine[0] + col * affine[1] + row * affine[2]];
                let mut y = [affine[3] + col * affine[4] + row * affine[5]];
                transform.transform_coords(&mut x,&mut y,&mut []).map_err(|_|invalid("source extent crosses the processing projection domain; choose an explicit smaller grid"))?;
                if !x[0].is_finite() || !y[0].is_finite() {
                    return Err(invalid(
                        "source extent transforms outside finite coordinates; choose an explicit smaller grid",
                    ));
                }
                extent[0] = extent[0].min(x[0]);
                extent[1] = extent[1].min(y[0]);
                extent[2] = extent[2].max(x[0]);
                extent[3] = extent[3].max(y[0]);
            }
        }
    }
    let left = (extent[0] / resolution_m).floor() * resolution_m;
    let bottom = (extent[1] / resolution_m).floor() * resolution_m;
    let right = (extent[2] / resolution_m).ceil() * resolution_m;
    let top = (extent[3] / resolution_m).ceil() * resolution_m;
    let width = ((right - left) / resolution_m).round();
    let height = ((top - bottom) / resolution_m).round();
    if ![left, bottom, right, top, width, height]
        .iter()
        .all(|n| n.is_finite())
        || width < 1.
        || height < 1.
        || width > i32::MAX as f64
        || height > i32::MAX as f64
    {
        return Err(invalid(
            "source extent is not a bounded addressable grid; choose a smaller extent or coarser resolution",
        ));
    }
    let grid = ProcessingGrid {
        crs: crs.clone(),
        origin: [left, top],
        resolution_m,
        width: width as u64,
        height: height as u64,
    };
    grid.validate().map_err(|e| invalid(e.to_string()))?;
    Ok(grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{
        RasterSource,
        terrain::{LegacyTerrainPipeline, TerrainDocument},
    };

    fn source(affine: [f64; 6], size: [u64; 2]) -> TerrainSourceInfo {
        let mut document = TerrainDocument::from_legacy(
            RasterSource::File {
                path: "dem.tif".into(),
                managed: None,
            },
            LegacyTerrainPipeline { nodes: vec![] },
        );
        let mut source = document.sources.remove(0);
        source.horizontal_crs = Some(Crs::Epsg { code: 2056 });
        source.geo_transform = Some(affine);
        source.size = Some(size);
        TerrainSourceInfo {
            source,
            driver: "GTiff".into(),
            raw_unit: "m".into(),
            statistics: None,
            warnings: vec![],
        }
    }
    #[test]
    fn outward_snapping_contains_rotated_perimeters_and_ordered_mosaic() {
        let control = TerrainReadControl::new(128 * 1024).unwrap();
        // Independent affine corner bounds: [2599995,1199989,2600033,1200020].
        let a = source([2_600_003., 10., -4., 1_200_005., 5., -8.], [3, 2]);
        let b = source([2_599_987., 10., 0., 1_199_991., 0., -10.], [1, 1]);
        let grid = fit_processing_grid(
            &[a.clone(), b.clone()],
            &Crs::Epsg { code: 2056 },
            10.,
            &control,
        )
        .unwrap();
        assert_eq!(grid.origin, [2_599_980., 1_200_020.]);
        assert_eq!([grid.width, grid.height], [6, 4]);
        assert_eq!(
            fit_processing_grid(&[b, a], &Crs::Epsg { code: 2056 }, 10., &control).unwrap(),
            grid
        );
        assert_eq!(control.used_bytes(), 0);
    }
    #[test]
    fn fitting_refuses_unknown_units_unbounded_extents_and_cancelled_work() {
        let control = TerrainReadControl::new(128 * 1024).unwrap();
        let good = source([2_600_000., 10., 0., 1_200_000., 0., -10.], [10, 10]);
        for crs in [Crs::Epsg { code: 4326 }, Crs::Epsg { code: 2263 }] {
            assert!(fit_processing_grid(std::slice::from_ref(&good), &crs, 10., &control).is_err());
        }
        for resolution in [f64::NAN, f64::INFINITY, 0., -1., 1e-15] {
            assert!(
                fit_processing_grid(
                    std::slice::from_ref(&good),
                    &Crs::Epsg { code: 2056 },
                    resolution,
                    &control
                )
                .is_err()
            );
        }
        let mut missing = good.clone();
        missing.source.horizontal_crs = None;
        assert!(fit_processing_grid(&[missing], &Crs::Epsg { code: 2056 }, 10., &control).is_err());
        control.cancel();
        assert!(matches!(
            fit_processing_grid(&[good], &Crs::Epsg { code: 2056 }, 10., &control),
            Err(carto_terrain::TerrainReadError::Cancelled)
        ));
        assert_eq!(control.used_bytes(), 0);
    }
}
