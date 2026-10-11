use super::{Samples, Window};

#[derive(Clone, Copy, Debug)]
pub struct Tolerance {
    pub absolute: f64,
    pub relative: f64,
}

impl Tolerance {
    pub const EXACT: Self = Self {
        absolute: 0.0,
        relative: 0.0,
    };
}

/// Regions are disjoint: outer edges take precedence over seams. A radius of
/// one includes the pixel on each side of every internal tile boundary.
#[derive(Clone, Copy, Debug)]
pub struct Regions {
    pub tile_size: [usize; 2],
    pub seam_radius: usize,
    pub outer_radius: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ErrorStats {
    pub compared: usize,
    pub invalid_pairs: usize,
    pub validity_mismatches: usize,
    pub outside_tolerance: usize,
    pub max_absolute: f64,
    pub max_relative: f64,
    pub sum_squared_error: f64,
}

impl ErrorStats {
    pub fn rmse(&self) -> f64 {
        if self.compared == 0 {
            0.0
        } else {
            (self.sum_squared_error / self.compared as f64).sqrt()
        }
    }

    pub fn passes(&self) -> bool {
        self.validity_mismatches == 0 && self.outside_tolerance == 0
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    pub interior: ErrorStats,
    pub seams: ErrorStats,
    pub outer: ErrorStats,
}

impl Comparison {
    pub fn passes(&self) -> bool {
        self.interior.passes() && self.seams.passes() && self.outer.passes()
    }

    pub fn assert_passes(&self) {
        assert!(self.passes(), "terrain comparison failed: {self:#?}");
    }
}

/// Compare CPU/GPU, full/tiled or analytical/actual fields. Never subtract
/// invalid NaNs, average validity errors away, or infer validity from colour.
pub fn compare(
    reference: &Samples,
    actual: &Samples,
    regions: Regions,
    tolerance: Tolerance,
) -> Result<Comparison, String> {
    reference.validate()?;
    actual.validate()?;
    if [reference.width, reference.height] != [actual.width, actual.height] {
        return Err("comparison dimensions differ".into());
    }
    if regions.tile_size.contains(&0)
        || !tolerance.absolute.is_finite()
        || !tolerance.relative.is_finite()
        || tolerance.absolute < 0.0
        || tolerance.relative < 0.0
    {
        return Err("invalid tile size or numerical tolerance".into());
    }
    let mut result = Comparison::default();
    for y in 0..reference.height {
        for x in 0..reference.width {
            let outer = x < regions.outer_radius
                || y < regions.outer_radius
                || reference.width - 1 - x < regions.outer_radius
                || reference.height - 1 - y < regions.outer_radius;
            let seam = at_seam(
                x,
                reference.width,
                regions.tile_size[0],
                regions.seam_radius,
            ) || at_seam(
                y,
                reference.height,
                regions.tile_size[1],
                regions.seam_radius,
            );
            let stats = if outer {
                &mut result.outer
            } else if seam {
                &mut result.seams
            } else {
                &mut result.interior
            };
            let i = y * reference.width + x;
            if reference.valid[i] != actual.valid[i] {
                stats.validity_mismatches += 1;
            } else if !reference.valid[i] {
                stats.invalid_pairs += 1;
            } else {
                let (a, b) = (f64::from(reference.values[i]), f64::from(actual.values[i]));
                let absolute = (a - b).abs();
                let scale = a.abs().max(b.abs());
                let relative = if scale == 0.0 { 0.0 } else { absolute / scale };
                stats.compared += 1;
                stats.max_absolute = stats.max_absolute.max(absolute);
                stats.max_relative = stats.max_relative.max(relative);
                stats.sum_squared_error += absolute * absolute;
                stats.outside_tolerance +=
                    usize::from(absolute > tolerance.absolute + tolerance.relative * scale);
            }
        }
    }
    Ok(result)
}

fn at_seam(position: usize, length: usize, tile: usize, radius: usize) -> bool {
    let within = position % tile;
    (position >= tile && within < radius)
        || (tile - within < length - position && tile - within - 1 < radius)
}

/// Check georeferencing separately from pixels, so a numerically identical
/// image shifted by half a pixel cannot pass a tiled/full-image comparison.
pub fn same_grid(
    expected_crs: &str,
    expected: [f64; 6],
    actual_crs: &str,
    actual: [f64; 6],
    absolute_tolerance: f64,
) -> Result<(), String> {
    if expected_crs != actual_crs {
        return Err("CRS differs".into());
    }
    if !absolute_tolerance.is_finite() || absolute_tolerance < 0.0 {
        return Err("invalid affine tolerance".into());
    }
    for (i, (a, b)) in expected.into_iter().zip(actual).enumerate() {
        if !a.is_finite() || !b.is_finite() || (a - b).abs() > absolute_tolerance {
            return Err(format!("affine coefficient {i} differs: {a} vs {b}"));
        }
    }
    Ok(())
}

/// Stitch tile interiors with complete, exactly-once coverage. Call [`super::window`]
/// to crop algorithm output halos before supplying these nonoverlapping interiors.
pub fn stitch(width: usize, height: usize, tiles: &[(Window, Samples)]) -> Result<Samples, String> {
    let count = width.checked_mul(height).ok_or("stitched size overflow")?;
    if count == 0 || count > 16 * 1024 * 1024 {
        return Err("invalid test stitch size".into());
    }
    let mut result = Samples {
        width,
        height,
        values: vec![f32::NAN; count],
        valid: vec![false; count],
    };
    let mut covered = vec![false; count];
    for (region, tile) in tiles {
        tile.validate()?;
        if region.x < 0
            || region.y < 0
            || tile.width != region.width
            || tile.height != region.height
        {
            return Err("tile interior shape or origin is invalid".into());
        }
        let (x0, y0) = (region.x as usize, region.y as usize);
        if x0.checked_add(tile.width).is_none_or(|v| v > width)
            || y0.checked_add(tile.height).is_none_or(|v| v > height)
        {
            return Err("tile interior is outside stitched grid".into());
        }
        for y in 0..tile.height {
            for x in 0..tile.width {
                let to = (y0 + y) * width + x0 + x;
                if covered[to] {
                    return Err(format!("overlapping tile interiors at cell {to}"));
                }
                covered[to] = true;
                let from = y * tile.width + x;
                result.values[to] = tile.values[from];
                result.valid[to] = tile.valid[from];
            }
        }
    }
    if covered.iter().any(|v| !v) {
        return Err("tile interiors leave uncovered cells".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{FixtureId, adjacent_mosaic, fixture, window};

    const REGIONS: Regions = Regions {
        tile_size: [8, 7],
        seam_radius: 1,
        outer_radius: 1,
    };

    #[test]
    fn detects_injected_seam_outer_edge_and_interior_defects_separately() {
        let source = fixture(FixtureId::Flat).metres;
        let mut broken = source.clone();
        broken.values[3 * 17 + 7] += 1.0;
        broken.values[0] += 2.0;
        broken.values[3 * 17 + 3] += 3.0;
        let report = compare(&source, &broken, REGIONS, Tolerance::EXACT).unwrap();
        assert!(!report.passes());
        assert_eq!(report.seams.max_absolute, 1.0);
        assert_eq!(report.outer.max_absolute, 2.0);
        assert_eq!(report.interior.max_absolute, 3.0);
        assert_eq!(report.seams.outside_tolerance, 1);
        assert_eq!(report.interior.outside_tolerance, 1);
    }

    #[test]
    fn detects_nodata_and_units_bugs_without_subtracting_invalid_nan() {
        let expected = fixture(FixtureId::NodataHole).metres;
        let mut actual = expected.clone();
        actual.values[4 * 17 + 6] = 0.0;
        compare(&expected, &actual, REGIONS, Tolerance::EXACT)
            .unwrap()
            .assert_passes();
        actual.valid[4 * 17 + 6] = true;
        assert!(
            !compare(&expected, &actual, REGIONS, Tolerance::EXACT)
                .unwrap()
                .passes()
        );
        let feet = fixture(FixtureId::Feet);
        assert!(
            !compare(&feet.metres, &feet.raw, REGIONS, Tolerance::EXACT)
                .unwrap()
                .passes()
        );
        let scaled = fixture(FixtureId::ScaleOffset);
        assert!(
            !compare(&scaled.metres, &scaled.raw, REGIONS, Tolerance::EXACT)
                .unwrap()
                .passes()
        );
        actual.values[0] = f32::NAN;
        assert!(compare(&expected, &actual, REGIONS, Tolerance::EXACT).is_err());
    }

    #[test]
    fn detects_half_pixel_shift_even_with_identical_values() {
        let fixture = fixture(FixtureId::RotatedPixels);
        let mut shifted = fixture.metadata.affine;
        shifted[0] += shifted[1] * 0.5;
        assert!(
            same_grid(
                "EPSG:2056",
                fixture.metadata.affine,
                "EPSG:2056",
                shifted,
                1e-9
            )
            .is_err()
        );
        assert!(
            same_grid(
                "EPSG:2056",
                fixture.metadata.affine,
                "EPSG:4326",
                fixture.metadata.affine,
                1e-9
            )
            .is_err()
        );
    }

    #[test]
    fn full_tiled_roundtrip_and_halos_preserve_validity() {
        let (left, right, full) = adjacent_mosaic();
        let tiles = vec![
            (
                Window {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 7,
                },
                left.metres,
            ),
            (
                Window {
                    x: 8,
                    y: 0,
                    width: 8,
                    height: 7,
                },
                right.metres,
            ),
        ];
        let combined = stitch(16, 7, &tiles).unwrap();
        compare(&full.metres, &combined, REGIONS, Tolerance::EXACT)
            .unwrap()
            .assert_passes();
        let halo = window(
            &combined,
            Window {
                x: -1,
                y: -1,
                width: 10,
                height: 9,
            },
        )
        .unwrap();
        assert!(!halo.valid[0]);
        assert_eq!(halo.values[11], combined.values[0]);
        assert!(stitch(16, 7, &tiles[..1]).is_err());
        assert!(
            stitch(
                16,
                7,
                &[tiles[0].clone(), tiles[0].clone(), tiles[1].clone()]
            )
            .is_err()
        );
    }

    #[test]
    fn absolute_relative_tolerances_and_all_invalid_are_explicit() {
        let expected = Samples {
            width: 2,
            height: 1,
            values: vec![0.0, 1000.0],
            valid: vec![true; 2],
        };
        let actual = Samples {
            values: vec![0.0001, 1000.1],
            ..expected.clone()
        };
        let tolerance = Tolerance {
            absolute: 0.001,
            relative: 0.001,
        };
        compare(&expected, &actual, REGIONS, tolerance)
            .unwrap()
            .assert_passes();
        assert!(
            !compare(&expected, &actual, REGIONS, Tolerance::EXACT)
                .unwrap()
                .passes()
        );
        let empty = fixture(FixtureId::AllNodata).metres;
        let report = compare(&empty, &empty, REGIONS, Tolerance::EXACT).unwrap();
        report.assert_passes();
        assert_eq!(
            report.interior.compared + report.seams.compared + report.outer.compared,
            0
        );
        assert_eq!(
            report.interior.invalid_pairs + report.seams.invalid_pairs + report.outer.invalid_pairs,
            17 * 13
        );
    }
}
