//! Validate original ordinates and OGC polygon topology before a metric receipt
//! is produced. GEOS checks shells, holes and collisions between components.
use super::{
    Geometry, Metric, Result, Ty, error, geometry_type_flatten, geometry_type_has_m,
    geometry_type_has_z,
};

pub(super) fn positions(shape: &Geometry) -> Result<()> {
    if shape.is_empty() {
        return Err(error(
            "empty_geometry",
            "remove the empty geometry or component before measuring",
        ));
    }
    let kind = shape.geometry_type();
    match geometry_type_flatten(kind) {
        Ty::wkbPolygon | Ty::wkbMultiLineString | Ty::wkbMultiPoint | Ty::wkbMultiPolygon => {
            for index in 0..shape.geometry_count() {
                positions(&shape.get_geometry(index))?;
            }
        }
        Ty::wkbPoint | Ty::wkbLineString | Ty::wkbLinearRing => {
            for index in 0..shape.point_count() {
                let (x, y, z, m) = shape.get_point_zm(index as i32);
                if !x.is_finite()
                    || !y.is_finite()
                    || (geometry_type_has_z(kind) && !z.is_finite())
                    || (geometry_type_has_m(kind) && !m.is_finite())
                {
                    return Err(error(
                        "nonfinite_coordinate",
                        format!(
                            "repair the nonfinite ordinate at position {} before measuring",
                            index + 1
                        ),
                    ));
                }
            }
        }
        _ => {
            return Err(error(
                "unsupported_geometry",
                "choose a point, line, polygon or homogeneous multipart geometry",
            ));
        }
    }
    Ok(())
}

pub(super) fn valid_polygon(shape: &Geometry) -> Result<()> {
    if !shape.is_valid() {
        return Err(error(
            "invalid_polygon",
            "repair polygon topology before measuring: rings must be simple and closed, holes must lie inside their shell, and polygon component interiors must not overlap",
        ));
    }
    Ok(())
}

type Ring = Vec<[f64; 2]>;

fn centre_x(ring: &Ring) -> f64 {
    let (lo, hi) = ring
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[0]), hi.max(p[0]))
        });
    lo + (hi - lo) * 0.5
}

fn rings(shape: &Geometry, metric: &Metric<'_>) -> Result<Vec<Ring>> {
    let geographic = metric.geoid.is_some();
    let mut rings = Vec::new();
    let mut shell_centre = 0.;
    for index in 0..shape.geometry_count() {
        let ring = shape.get_geometry(index);
        let mut points: Ring = Vec::with_capacity(ring.point_count());
        for vertex in 0..ring.point_count() {
            let (x, y, _) = ring.get_point(vertex as i32);
            let [mut x, y] = metric
                .transform
                .processing_to_source([x, y])
                .map_err(|e| error("coordinate_domain", e))?;
            if geographic {
                if x.abs() > 180. || y.abs() > 90. {
                    return Err(error(
                        "coordinate_domain",
                        "polygon is outside the longitude/latitude domain",
                    ));
                }
                // Use the same longitude branch as the preceding vertex. Add a
                // whole turn to the original ordinate, avoiding cumulative drift.
                if let Some([previous, _]) = points.last() {
                    x += 360. * ((previous - x) / 360.).round();
                    if (x - previous).abs() >= 180. {
                        return Err(error(
                            "ambiguous_polygon_wrap",
                            "split a ring edge spanning 180° of longitude at an intermediate vertex before measuring",
                        ));
                    }
                }
            }
            points.push([x, y]);
        }
        if points.len() < 4 || points.first() != points.last() {
            return Err(error(
                "invalid_ring",
                "close the polygon ring before measuring; split a ring winding around a pole into non-winding components",
            ));
        }
        if geographic {
            let centre = centre_x(&points);
            if points.iter().any(|p| (p[0] - centre).abs() >= 180.) {
                return Err(error(
                    "ambiguous_polygon_wrap",
                    "split a ring spanning a full turn of longitude before measuring",
                ));
            }
            // Normalize the shell midpoint to the canonical longitude interval,
            // then put each hole on the shell's branch regardless of ring start.
            if index == 0 {
                shell_centre = (centre + 180.).rem_euclid(360.) - 180.;
            }
            let shift = 360. * ((shell_centre - centre) / 360.).round();
            for p in &mut points {
                p[0] += shift;
            }
        }
        rings.push(points);
    }
    Ok(rings)
}

fn polygon(rings: &[Ring], offset: f64) -> Result<Geometry> {
    let failed = |e| error("topology_geometry", e);
    let mut polygon = Geometry::empty(Ty::wkbPolygon).map_err(failed)?;
    for points in rings {
        let mut ring = Geometry::empty(Ty::wkbLinearRing).map_err(failed)?;
        for [x, y] in points {
            ring.add_point_2d((x + offset, *y));
        }
        polygon.add_geometry(ring).map_err(failed)?;
    }
    Ok(polygon)
}

pub(super) fn measured_polygons(shape: &Geometry, metric: &Metric<'_>) -> Result<()> {
    let kind = geometry_type_flatten(shape.geometry_type());
    if kind == Ty::wkbPolygon {
        return valid_polygon(&polygon(&rings(shape, metric)?, 0.)?);
    }
    if kind != Ty::wkbMultiPolygon {
        return Ok(());
    }
    let mut multi =
        Geometry::empty(Ty::wkbMultiPolygon).map_err(|e| error("topology_geometry", e))?;
    // After normalizing each shell, neighbors may land one longitude turn
    // apart. Adjacent periodic copies expose seam-crossing overlaps to GEOS.
    let copies: &[f64] = if metric.geoid.is_some() {
        &[-360., 0., 360.]
    } else {
        &[0.]
    };
    for index in 0..shape.geometry_count() {
        let rings = rings(&shape.get_geometry(index), metric)?;
        for &offset in copies {
            multi
                .add_geometry(polygon(&rings, offset)?)
                .map_err(|e| error("topology_geometry", e))?;
        }
    }
    valid_polygon(&multi)
}
