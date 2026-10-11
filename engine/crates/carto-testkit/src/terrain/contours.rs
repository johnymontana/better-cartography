//! Small independent geometric/topological oracles. These do not generate
//! contours, simplify output or repair a feature before checking it.

#[derive(Clone, Debug, PartialEq)]
pub struct Contour {
    pub elevation: f64,
    pub points: Vec<[f64; 2]>,
}

/// Require finite nondegenerate line segments and ensure every vertex lies on
/// the requested analytical level set within vertical tolerance (metres).
pub fn contours_on_surface(
    contours: &[Contour],
    surface: impl Fn(f64, f64) -> f64,
    tolerance_m: f64,
) -> Result<(), String> {
    if !tolerance_m.is_finite() || tolerance_m < 0.0 {
        return Err("invalid contour tolerance".into());
    }
    for (index, contour) in contours.iter().enumerate() {
        if !contour.elevation.is_finite() || contour.points.len() < 2 {
            return Err(format!("invalid contour {index}"));
        }
        for (i, &[x, y]) in contour.points.iter().enumerate() {
            let height = surface(x, y);
            if !x.is_finite()
                || !y.is_finite()
                || !height.is_finite()
                || (height - contour.elevation).abs() > tolerance_m
            {
                return Err(format!("contour {index} vertex {i} is off its level set"));
            }
            if i > 0 && contour.points[i - 1] == [x, y] {
                return Err(format!("contour {index} has a zero-length segment"));
            }
        }
    }
    Ok(())
}

/// Check fragments crossing a vertical tile seam. Every seam endpoint must
/// have exactly one same-elevation partner; gaps, duplicates and branch points
/// fail. Expected pair count prevents absent/moved seam crossings from passing.
/// Partners must depart toward opposite sides of the seam. Tangent/ambiguous
/// adjacent segments fail explicitly. Closed rings wholly within a tile do not
/// need a seam partner; use another oracle for rings crossing the seam.
pub fn paired_seam_endpoints(
    contours: &[Contour],
    seam_x: f64,
    xy_tolerance: f64,
    elevation_tolerance: f64,
    expected_pairs: usize,
) -> Result<(), String> {
    if !seam_x.is_finite()
        || !xy_tolerance.is_finite()
        || !elevation_tolerance.is_finite()
        || xy_tolerance < 0.0
        || elevation_tolerance < 0.0
    {
        return Err("invalid seam tolerance".into());
    }
    let mut endpoints = Vec::new();
    for contour in contours {
        if contour.points.len() < 2
            || !contour.elevation.is_finite()
            || contour.points.iter().flatten().any(|v| !v.is_finite())
        {
            return Err("invalid contour for seam comparison".into());
        }
        if contour.points.first() == contour.points.last() {
            continue;
        }
        let last = contour.points.len() - 1;
        for (point, adjacent) in [
            (contour.points[0], contour.points[1]),
            (contour.points[last], contour.points[last - 1]),
        ] {
            if (point[0] - seam_x).abs() <= xy_tolerance {
                let departure = adjacent[0] - seam_x;
                if departure.abs() <= xy_tolerance {
                    return Err("seam endpoint has tangent or ambiguous departure".into());
                }
                endpoints.push((contour.elevation, point, departure.signum()));
            }
        }
    }
    if expected_pairs.checked_mul(2) != Some(endpoints.len()) {
        return Err(format!(
            "expected {expected_pairs} seam pairs, got {} endpoints",
            endpoints.len()
        ));
    }
    for (i, (elevation, point, side)) in endpoints.iter().enumerate() {
        let partners = endpoints
            .iter()
            .enumerate()
            .filter(|(j, (other_elevation, other, other_side))| {
                *j != i
                    && side != other_side
                    && (elevation - other_elevation).abs() <= elevation_tolerance
                    && (point[0] - other[0]).hypot(point[1] - other[1]) <= xy_tolerance
            })
            .count();
        if partners != 1 {
            return Err(format!(
                "seam endpoint {i} has {partners} partners; expected one"
            ));
        }
    }
    Ok(())
}

/// Assert an expected number of closed contour rings, without silently closing
/// open fragments. A ring needs three distinct vertices plus repeated start.
/// This checks closure/count only, not simplicity, winding or self-intersection.
pub fn closed_rings(contours: &[Contour], expected: usize) -> Result<(), String> {
    if contours.len() != expected {
        return Err(format!("expected {expected} rings, got {}", contours.len()));
    }
    for contour in contours {
        if !contour.elevation.is_finite()
            || contour.points.len() < 4
            || contour.points.first() != contour.points.last()
            || contour.points.iter().flatten().any(|v| !v.is_finite())
        {
            return Err("expected finite closed contour ring".into());
        }
        let distinct = contour.points[..contour.points.len() - 1]
            .iter()
            .enumerate()
            .filter(|(i, p)| !contour.points[..*i].contains(p))
            .count();
        if distinct < 3 {
            return Err("contour ring has fewer than three distinct vertices".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_shifted_contour_and_broken_or_duplicated_seam() {
        let left = Contour {
            elevation: 10.0,
            points: vec![[0.0, 10.0], [5.0, 5.0]],
        };
        let right = Contour {
            elevation: 10.0,
            points: vec![[5.0, 5.0], [10.0, 0.0]],
        };
        let good = vec![left.clone(), right.clone()];
        contours_on_surface(&good, |x, y| x + y, 1e-9).unwrap();
        paired_seam_endpoints(&good, 5.0, 1e-9, 1e-9, 1).unwrap();
        assert!(paired_seam_endpoints(&[], 5.0, 1e-9, 1e-9, 1).is_err());
        assert!(paired_seam_endpoints(&[left.clone(), left.clone()], 5.0, 1e-9, 1e-9, 1).is_err());
        let tangent = Contour {
            elevation: 10.0,
            points: vec![[5.0, 5.0], [5.0, 6.0], [10.0, 0.0]],
        };
        assert!(paired_seam_endpoints(&[left.clone(), tangent], 5.0, 1e-9, 1e-9, 1).is_err());
        let mut shifted = right.clone();
        shifted.points[0][1] += 0.1;
        assert!(contours_on_surface(&[shifted.clone()], |x, y| x + y, 1e-9).is_err());
        assert!(paired_seam_endpoints(&[left.clone(), shifted], 5.0, 1e-9, 1e-9, 1).is_err());
        assert!(paired_seam_endpoints(&[left, right.clone(), right], 5.0, 1e-9, 1e-9, 1).is_err());
    }

    #[test]
    fn checks_ring_count_and_does_not_repair_open_lines() {
        let ring = Contour {
            elevation: 1.0,
            points: vec![[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0], [1.0, 0.0]],
        };
        closed_rings(std::slice::from_ref(&ring), 1).unwrap();
        contours_on_surface(std::slice::from_ref(&ring), |x, y| x * x + y * y, 1e-9).unwrap();
        let mut open = ring.clone();
        open.points.pop();
        assert!(closed_rings(&[open], 1).is_err());
        assert!(closed_rings(&[ring], 2).is_err());
    }
}
