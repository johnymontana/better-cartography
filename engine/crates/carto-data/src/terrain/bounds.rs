//! Metadata-only fitting of the stored terrain processing footprint.
use super::{Result, projection};
use carto_core::{Bbox, terrain::ProcessingGrid};
use carto_terrain::TerrainReadError;
use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};

fn refused(message: &str) -> TerrainReadError {
    TerrainReadError::InvalidTransform(format!(
        "cannot fit terrain processing grid: {message}; choose a display CRS that contains the complete grid"
    ))
}

fn reference(definition: &str) -> Result<SpatialRef> {
    if definition.len() > 65_536 {
        return Err(refused("CRS definition exceeds 64 KiB"));
    }
    let mut srs = crate::vector::spatial_ref_without_io(definition)
        .ok_or_else(|| refused("invalid or unsupported CRS definition"))?;
    projection::reject_dynamic(&srs)?;
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    Ok(srs)
}

/// Whether two horizontal CRS definitions name the same CRS (GDAL's
/// `OSRIsSame`, traditional axis order), so `EPSG:2056` and its WKT agree.
/// An unreadable definition is never the same as anything (#318's source
/// conflict listing).
pub fn same_horizontal_crs(a: &carto_core::Crs, b: &carto_core::Crs) -> bool {
    if a == b {
        return true;
    }
    match (
        reference(&a.to_auth_string()),
        reference(&b.to_auth_string()),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// A short name for a horizontal CRS: `EPSG:2056` for a definition GDAL
/// identifies, else the definition as recorded.
pub fn horizontal_crs_label(crs: &carto_core::Crs) -> String {
    if let carto_core::Crs::Epsg { .. } = crs {
        return crs.to_auth_string();
    }
    if let Ok(mut srs) = reference(&crs.to_auth_string())
        && srs.auto_identify_epsg().is_ok()
        && let (Some(name), Ok(code)) = (srs.auth_name(), srs.auth_code())
    {
        return format!("{name}:{code}");
    }
    crs.to_auth_string()
}

/// Fit the durable processing rectangle without opening any elevation source,
/// dependency manifest, mask, or worker cache. This is a sampled navigation fit,
/// not a coverage proof or a replacement for the pinned display operation.
///
/// Transform 64 intervals on each edge plus the centre. Every sample must be
/// valid: failed points are never silently dropped. Geographic wrapping and a
/// known target's cuts, caps and excluded latitudes are explicit refusals, not
/// clipping. Identity fitting preserves exact corners after domain admission.
pub fn processing_grid_extent(grid: &ProcessingGrid, target_crs: &str) -> Result<Bbox> {
    let extent = grid
        .extent()
        .map_err(|e| TerrainReadError::InvalidConfiguration(e.to_string()))?;
    let source = reference(&grid.crs.to_auth_string())?;
    if !source.is_projected() || (source.linear_units() - 1.).abs() > 1e-12 {
        return Err(refused(
            "processing CRS must use projected metre XY coordinates",
        ));
    }
    let target = reference(target_crs)?;
    if !target.is_projected() && !target.is_geographic() {
        return Err(refused("display CRS is not a horizontal map CRS"));
    }
    const EDGE: usize = 64;
    const PERIMETER: usize = EDGE * 4 + 1;
    const SAMPLES: usize = PERIMETER + 1;
    let (mut x, mut y) = ([0.; SAMPLES], [0.; SAMPLES]);
    let corners = [
        [extent.min_x, extent.max_y],
        [extent.max_x, extent.max_y],
        [extent.max_x, extent.min_y],
        [extent.min_x, extent.min_y],
    ];
    for (edge, &a) in corners.iter().enumerate() {
        let b = corners[(edge + 1) % 4];
        for step in 0..EDGE {
            let t = step as f64 / EDGE as f64;
            x[edge * EDGE + step] = a[0] + (b[0] - a[0]) * t;
            y[edge * EDGE + step] = a[1] + (b[1] - a[1]) * t;
        }
    }
    (x[PERIMETER - 1], y[PERIMETER - 1]) = (x[0], y[0]);
    [x[PERIMETER], y[PERIMETER]] = extent.center();

    // Test the target's own geographic datum and prime meridian: a WGS84
    // surrogate can place shifted-datum samples on the wrong side of a cut.
    // Even identity fitting must reject finite values beyond known map domains
    // (for example a Web Mercator grid above the application's polar limit).
    let mut geographic = target
        .geog_cs()
        .map_err(|_| refused("display CRS has no geographic basis"))?;
    geographic.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let degrees_per_unit = geographic.angular_units().to_degrees();
    let prime_meridian = crate::domain::prime_meridian_of(&geographic)
        .ok_or_else(|| refused("display CRS has an unsupported prime meridian"))?;
    if !degrees_per_unit.is_finite() || degrees_per_unit <= 0. {
        return Err(refused("display CRS has invalid angular units"));
    }
    if let Some(domain) =
        crate::domain::ProjectionDomain::for_crs(target_crs, prime_meridian, 1., 0.)
    {
        let (mut lon, mut lat) = (x, y);
        transform(&source, &geographic, &mut lon, &mut lat)?;
        for v in lon.iter_mut().chain(lat.iter_mut()) {
            *v *= degrees_per_unit;
        }
        if !domain.admits_sampled_footprint(&lon, &lat, PERIMETER) {
            return Err(refused(
                "grid crosses the display projection's domain or cut",
            ));
        }
    }
    if source == target {
        return Ok(extent);
    }
    transform(&source, &target, &mut x, &mut y)?;
    let bounds = Bbox::new(
        x.into_iter().fold(f64::INFINITY, f64::min),
        y.into_iter().fold(f64::INFINITY, f64::min),
        x.into_iter().fold(f64::NEG_INFINITY, f64::max),
        y.into_iter().fold(f64::NEG_INFINITY, f64::max),
    );
    if target.is_geographic() {
        let half_period = std::f64::consts::PI / target.angular_units();
        if !half_period.is_finite()
            || half_period <= 0.
            || bounds.max_x - bounds.min_x > half_period
            || x[..PERIMETER]
                .windows(2)
                .any(|p| (p[1] - p[0]).abs() > half_period)
        {
            return Err(refused(
                "geographic footprint wraps or spans more than half the globe",
            ));
        }
    }
    if !bounds.is_valid() {
        return Err(refused("transformed footprint is degenerate"));
    }
    Ok(bounds)
}

fn transform<const N: usize>(
    source: &SpatialRef,
    target: &SpatialRef,
    x: &mut [f64; N],
    y: &mut [f64; N],
) -> Result<()> {
    CoordTransform::new(source, target)
        .and_then(|transform| transform.transform_coords(x, y, &mut []))
        .map_err(|_| refused("grid crosses an unsupported projection domain"))?;
    if x.iter().chain(y.iter()).any(|v| !v.is_finite()) {
        return Err(refused("grid transforms outside finite coordinates"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Crs;

    fn swiss() -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [2_600_000., 1_200_000.],
            resolution_m: 30.,
            width: 10,
            height: 20,
        }
    }

    #[test]
    fn same_crs_is_exact_and_bad_grid_or_crs_never_becomes_identity() {
        let mut grid = swiss();
        assert_eq!(
            processing_grid_extent(&grid, "EPSG:2056").unwrap(),
            grid.extent().unwrap()
        );
        assert!(processing_grid_extent(&grid, "/tmp/missing-terrain-crs.prj").is_err());
        assert!(processing_grid_extent(&grid, "EPSG:99999999").is_err());
        grid.resolution_m = f64::NAN;
        assert!(processing_grid_extent(&grid, "EPSG:2056").is_err());
        grid = swiss();
        grid.crs = Crs::WGS84;
        assert!(processing_grid_extent(&grid, "EPSG:4326").is_err());
    }

    #[test]
    fn seam_and_pole_are_refusals_instead_of_partial_or_wrapped_fits() {
        let seam = ProcessingGrid {
            crs: Crs::Epsg { code: 3857 },
            origin: [20_020_000., 100_000.],
            resolution_m: 10_000.,
            width: 20,
            height: 20,
        };
        for target in ["EPSG:4326", "EPSG:8857"] {
            assert!(processing_grid_extent(&seam, target).is_err(), "{target}");
        }
        let pole = ProcessingGrid {
            crs: Crs::Epsg { code: 3413 },
            origin: [-1_000., 1_000.],
            resolution_m: 1_000.,
            width: 2,
            height: 2,
        };
        assert!(processing_grid_extent(&pole, "EPSG:3857").is_err());
    }

    #[test]
    fn non_greenwich_sheet_cut_is_refused_and_identity_keeps_domain_limits() {
        let seam = ProcessingGrid {
            crs: Crs::Epsg { code: 32631 },
            origin: [499_000., 1_000.],
            resolution_m: 10.,
            width: 200,
            height: 200,
        };
        assert!(processing_grid_extent(&seam, "EPSG:8857").is_ok());
        let cut = "+proj=eqearth +lon_0=-177 +datum=WGS84 +units=m +type=crs";
        assert!(processing_grid_extent(&seam, cut).is_err());
        let beyond_pole = ProcessingGrid {
            crs: Crs::Epsg { code: 3857 },
            origin: [0., 30_000_000.],
            resolution_m: 10.,
            width: 10,
            height: 10,
        };
        assert!(processing_grid_extent(&beyond_pole, "EPSG:3857").is_err());
    }
}
