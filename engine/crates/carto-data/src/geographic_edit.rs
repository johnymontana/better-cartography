//! Edit a private source-CRS geometry. Coordinates supplied here are never page or view units.
use crate::DataError;
use gdal::vector::{
    Geometry, OGRwkbGeometryType as ogr, geometry_type_flatten, geometry_type_has_m,
    geometry_type_has_z,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

type Result<T> = std::result::Result<T, DataError>;
type Position = (f64, f64, f64, f64);
const MAX_BYTES: usize = crate::geometry_validation::MAX_FEATURE_BYTES;
const MAX_POINTS: usize = 16_384;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VertexPath {
    /// Required for multi-geometries. Zero is the first component.
    pub part: Option<usize>,
    /// Required for polygons. Zero selects the exterior ring.
    pub ring: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum GeographicEdit {
    MoveVertex {
        path: VertexPath,
        vertex: usize,
        xy: [f64; 2],
    },
    /// Split a segment at the same fractional distance in every declared ordinate.
    InsertVertex {
        path: VertexPath,
        segment: usize,
        fraction: f64,
    },
    RemoveVertex {
        path: VertexPath,
        vertex: usize,
    },
    AddRing {
        part: Option<usize>,
        line_wkt: String,
    },
    RemoveRing {
        part: Option<usize>,
        ring: usize,
    },
    AddPart {
        part_wkt: String,
    },
    RemovePart {
        part: usize,
    },
    /// Both new line features inherit the shared endpoint and all ordinates.
    SplitLine {
        vertex: usize,
    },
}

fn problem(s: &str) -> DataError {
    DataError::Other(s.into())
}
fn flat(g: &Geometry) -> u32 {
    geometry_type_flatten(g.geometry_type())
}
fn dims(g: &Geometry) -> (bool, bool) {
    (
        geometry_type_has_z(g.geometry_type()),
        geometry_type_has_m(g.geometry_type()),
    )
}
fn multi(t: u32) -> Option<u32> {
    match t {
        ogr::wkbMultiPoint => Some(ogr::wkbPoint),
        ogr::wkbMultiLineString => Some(ogr::wkbLineString),
        ogr::wkbMultiPolygon => Some(ogr::wkbPolygon),
        _ => None,
    }
}

fn check_coordinates(g: &Geometry, remaining: &mut usize, ring: bool) -> Result<()> {
    let points = g.point_count();
    if g.is_empty() || points > *remaining {
        return Err(problem(
            "A local feature must be nonempty and have at most 16,384 vertices.",
        ));
    }
    *remaining -= points;
    if matches!(flat(g), ogr::wkbPoint | ogr::wkbLineString) {
        for i in 0..points {
            let (x, y, z, m) = g.get_point_zm(i as i32);
            if ![x, y, z, m].iter().all(|n| n.is_finite()) {
                return Err(problem(
                    "A geographic feature contains a non-finite coordinate.",
                ));
            }
        }
        if ring && (points < 4 || g.get_point_zm(0) != g.get_point_zm(points as i32 - 1)) {
            return Err(problem(
                "A geographic ring needs three corners and exact closure in all ordinates.",
            ));
        }
    } else if multi(flat(g)).is_some() || flat(g) == ogr::wkbPolygon {
        for i in 0..g.geometry_count() {
            let child = g.get_geometry(i);
            if dims(&child) != dims(g) {
                return Err(problem(
                    "Every component must have the same coordinate dimensions.",
                ));
            }
            check_coordinates(&child, remaining, flat(g) == ogr::wkbPolygon)?;
        }
    } else {
        return Err(problem(
            "Choose linear points, lines, polygons, or their multi-geometries.",
        ));
    }
    Ok(())
}
fn validate(g: &Geometry) -> Result<()> {
    let mut remaining = MAX_POINTS;
    check_coordinates(g, &mut remaining, false)?;
    if !g.is_valid() {
        return Err(problem(
            "The proposed geometry is invalid. Inspect its rings and intersections before applying.",
        ));
    }
    Ok(())
}
fn from_wkb(wkb: &[u8]) -> Result<Geometry> {
    if wkb.len() > MAX_BYTES {
        return Err(problem(
            "A local feature exceeds the 512 KiB geometry limit.",
        ));
    }
    let g = Geometry::from_wkb(wkb)?;
    validate(&g)?;
    Ok(g)
}
fn from_wkt(wkt: &str) -> Result<Geometry> {
    if wkt.len() > MAX_BYTES || wkt.contains('\0') {
        return Err(problem(
            "Geographic input must be bounded WKT without NUL bytes.",
        ));
    }
    let g = Geometry::from_wkt(wkt)?;
    validate(&g)?;
    Ok(g)
}
pub fn create_geometry(wkt: &str) -> Result<Vec<u8>> {
    Ok(from_wkt(wkt)?.iso_wkb()?)
}

fn sequence(kind: u32, dimensions: (bool, bool), coords: &[Position]) -> Result<Geometry> {
    let mut g = Geometry::empty(kind)?;
    for &(x, y, z, m) in coords {
        match dimensions {
            (true, true) => g.add_point_zm((x, y, z, m)),
            (true, false) => g.add_point((x, y, z)),
            (false, true) => g.add_point_m((x, y, m)),
            (false, false) => g.add_point_2d((x, y)),
        }
    }
    Ok(g)
}

/// OGR owns its children. Rebuilding just the enclosing collection preserves the unedited siblings.
fn replace_child(
    g: &Geometry,
    index: usize,
    apply: impl FnOnce(&Geometry) -> Result<Geometry>,
) -> Result<Geometry> {
    if index >= g.geometry_count() {
        return Err(problem("Selected component is outside the geometry."));
    }
    let updated = apply(&g.get_geometry(index))?;
    let mut out = Geometry::empty(g.geometry_type())?;
    for i in 0..g.geometry_count() {
        if i == index {
            out.add_geometry(updated.clone())?;
        } else {
            out.add_geometry((*g.get_geometry(i)).clone())?;
        }
    }
    Ok(out)
}
fn at_part(
    g: &Geometry,
    part: Option<usize>,
    apply: impl FnOnce(&Geometry) -> Result<Geometry>,
) -> Result<Geometry> {
    match (multi(flat(g)), part) {
        (Some(_), Some(i)) => replace_child(g, i, apply),
        (None, None) => apply(g),
        _ => Err(problem(
            "Select a component only when editing a multi-geometry.",
        )),
    }
}
fn remove_child(g: &Geometry, index: usize) -> Result<Geometry> {
    if index >= g.geometry_count() || g.geometry_count() <= 1 {
        return Err(problem(
            "Select an existing component while retaining at least one.",
        ));
    }
    let mut out = Geometry::empty(g.geometry_type())?;
    for i in 0..g.geometry_count() {
        if i != index {
            out.add_geometry((*g.get_geometry(i)).clone())?;
        }
    }
    Ok(out)
}
fn positions(g: &Geometry) -> Vec<Position> {
    let mut coords = Vec::with_capacity(g.point_count());
    g.get_points_zm(&mut coords);
    coords
}
fn edit_vertices(g: &Geometry, ring: bool, edit: &GeographicEdit) -> Result<Geometry> {
    if !matches!(flat(g), ogr::wkbPoint | ogr::wkbLineString) {
        return Err(problem("Select a point, line or polygon ring."));
    }
    let mut points = positions(g);
    let count = points.len() - usize::from(ring);
    match *edit {
        GeographicEdit::MoveVertex {
            vertex, xy: [x, y], ..
        } if vertex < count && x.is_finite() && y.is_finite() => {
            points[vertex].0 = x;
            points[vertex].1 = y;
        }
        GeographicEdit::InsertVertex {
            segment,
            fraction: t,
            ..
        } if segment < points.len().saturating_sub(1) && t > 0. && t < 1. => {
            let a = points[segment];
            let b = points[segment + 1];
            let mix = |a: f64, b: f64| a * (1. - t) + b * t;
            points.insert(
                segment + 1,
                (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2), mix(a.3, b.3)),
            );
        }
        GeographicEdit::RemoveVertex { vertex, .. }
            if vertex < count && count > if ring { 3 } else { 2 } =>
        {
            points.remove(vertex);
        }
        _ => {
            return Err(problem(
                "Select an editable vertex or an interior segment fraction; lines need two vertices and rings need three corners.",
            ));
        }
    }
    if ring {
        let first = points[0];
        *points.last_mut().expect("validated closed ring") = first;
    }
    sequence(
        if ring { ogr::wkbLinearRing } else { flat(g) },
        dims(g),
        &points,
    )
}

pub fn edit_geometry(original: &[u8], edit: &GeographicEdit) -> Result<Vec<Vec<u8>>> {
    let g = from_wkb(original)?;
    let outputs = match edit {
        GeographicEdit::MoveVertex { path, .. }
        | GeographicEdit::InsertVertex { path, .. }
        | GeographicEdit::RemoveVertex { path, .. } => {
            vec![at_part(&g, path.part, |single| {
                match (flat(single), path.ring) {
                    (ogr::wkbPolygon, Some(index)) => {
                        replace_child(single, index, |r| edit_vertices(r, true, edit))
                    }
                    (ogr::wkbLineString | ogr::wkbPoint, None) => {
                        edit_vertices(single, false, edit)
                    }
                    _ => Err(problem("Select a ring only when editing a polygon.")),
                }
            })?]
        }
        GeographicEdit::AddRing { part, line_wkt } => vec![at_part(&g, *part, |polygon| {
            let line = from_wkt(line_wkt)?;
            if flat(polygon) != ogr::wkbPolygon
                || flat(&line) != ogr::wkbLineString
                || dims(&line) != dims(polygon)
            {
                return Err(problem(
                    "Supply a closed LineString with the polygon's dimensions.",
                ));
            }
            let coords = positions(&line);
            if coords.len() < 4 || coords.first() != coords.last() {
                return Err(problem("The new interior ring must be exactly closed."));
            }
            let mut out = polygon.clone();
            out.add_geometry(sequence(ogr::wkbLinearRing, dims(polygon), &coords)?)?;
            Ok(out)
        })?],
        GeographicEdit::RemoveRing { part, ring } => vec![at_part(&g, *part, |p| {
            if flat(p) != ogr::wkbPolygon || *ring == 0 {
                return Err(problem("Select an interior polygon ring."));
            }
            remove_child(p, *ring)
        })?],
        GeographicEdit::AddPart { part_wkt } => {
            let p = from_wkt(part_wkt)?;
            if multi(flat(&g)) != Some(flat(&p)) || dims(&p) != dims(&g) {
                return Err(problem(
                    "The new part must match the multi-geometry family and dimensions.",
                ));
            }
            let mut out = g.clone();
            out.add_geometry(p)?;
            vec![out]
        }
        GeographicEdit::RemovePart { part } => {
            if multi(flat(&g)).is_none() {
                return Err(problem("Select a multi-geometry to remove a part."));
            }
            vec![remove_child(&g, *part)?]
        }
        GeographicEdit::SplitLine { vertex } => {
            let points = positions(&g);
            if flat(&g) != ogr::wkbLineString
                || *vertex == 0
                || *vertex >= points.len().saturating_sub(1)
            {
                return Err(problem(
                    "Split a single line at an existing interior vertex.",
                ));
            }
            vec![
                sequence(flat(&g), dims(&g), &points[..=*vertex])?,
                sequence(flat(&g), dims(&g), &points[*vertex..])?,
            ]
        }
    };
    outputs
        .iter()
        .map(|g| {
            validate(g)?;
            Ok(g.iso_wkb()?)
        })
        .collect()
}

pub fn merge_polygons(a: &[u8], b: &[u8]) -> Result<Vec<u8>> {
    let a = from_wkb(a)?;
    let b = from_wkb(b)?;
    let compatible = |g: &Geometry| {
        matches!(flat(g), ogr::wkbPolygon | ogr::wkbMultiPolygon) && dims(g) == (false, false)
    };
    if !compatible(&a) || !compatible(&b) {
        return Err(problem(
            "Polygon union supports XY polygons. Z/M surfaces require an explicitly reviewed conversion.",
        ));
    }
    // A binary overlay may introduce O(n²) intersections. Bound the possible pairs before GEOS.
    let vertices = |g: &Geometry| -> Result<usize> {
        let mut left = MAX_POINTS;
        check_coordinates(g, &mut left, false)?;
        Ok(MAX_POINTS - left)
    };
    if vertices(&a)? * vertices(&b)? > 65_536 {
        return Err(problem(
            "Polygon union exceeds the 65,536 segment-pair bound. Select smaller features.",
        ));
    }
    let merged = a
        .union(&b)
        .ok_or_else(|| problem("The polygon union failed."))?;
    if !compatible(&merged) {
        return Err(problem("The union did not produce a compatible polygon."));
    }
    validate(&merged)?;
    Ok(merged.iso_wkb()?)
}

#[cfg(test)]
mod tests;
