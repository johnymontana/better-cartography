use super::*;
use rstar::{PointDistance, RTree, primitives::Line};
type XY = [f64; 2];
fn runs(p: &SourcePath) -> Vec<&[XY]> {
    match p {
        SourcePath::Point(v) => vec![std::slice::from_ref(v)],
        SourcePath::MultiPoint(v) | SourcePath::LineString(v) => vec![v],
        SourcePath::MultiLineString(v) | SourcePath::Polygon(v) => {
            v.iter().map(Vec::as_slice).collect()
        }
        SourcePath::MultiPolygon(v) => v.iter().flatten().map(Vec::as_slice).collect(),
    }
}
fn runs_mut(p: &mut SourcePath) -> Vec<&mut [XY]> {
    match p {
        SourcePath::Point(v) => vec![std::slice::from_mut(v)],
        SourcePath::MultiPoint(v) | SourcePath::LineString(v) => vec![v],
        SourcePath::MultiLineString(v) | SourcePath::Polygon(v) => {
            v.iter_mut().map(Vec::as_mut_slice).collect()
        }
        SourcePath::MultiPolygon(v) => v.iter_mut().flatten().map(Vec::as_mut_slice).collect(),
    }
}
pub(super) fn project(
    p: &SourcePath,
    from: &str,
    to: &str,
    place: impl Fn(XY) -> XY,
) -> Result<SourcePath, SessionError> {
    let points = runs(p).into_iter().flatten().copied().collect::<Vec<_>>();
    let transformed = carto_data::transform_points(&points, from, to);
    let mut out = p.clone();
    for (v, xy) in runs_mut(&mut out).into_iter().flatten().zip(transformed) {
        *v = xy
            .map(&place)
            .filter(|v| v.iter().all(|n| n.is_finite()))
            .ok_or_else(|| {
                problem(
                    "/surface",
                    "a source vertex cannot be projected onto this surface",
                )
            })?;
    }
    Ok(out)
}
pub(super) fn snap(
    shown: &SourcePath,
    source: &SourcePath,
    point: XY,
    radius: f64,
    visible: impl Fn(XY) -> bool,
) -> Option<(XY, XY)> {
    runs(shown)
        .into_iter()
        .flatten()
        .zip(runs(source).into_iter().flatten())
        .filter(|(a, _)| visible(**a))
        .map(|(a, b)| ((a[0] - point[0]).hypot(a[1] - point[1]), (*a, *b)))
        .filter(|(d, _)| *d <= radius)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, p)| p)
}
fn vertex_location(path: &SourcePath, index: u32) -> Result<(usize, usize, bool), SessionError> {
    let closed = matches!(path, SourcePath::Polygon(_) | SourcePath::MultiPolygon(_));
    let mut index = index as usize;
    for (run_ix, run) in runs(path).iter().enumerate() {
        let count = run.len() - usize::from(closed);
        if index < count {
            return Ok((run_ix, index, closed));
        }
        index -= count;
    }
    Err(problem(
        "/vertex",
        "select an existing anchor of this representation",
    ))
}

pub(super) fn vertex(path: &SourcePath, index: u32) -> Result<XY, SessionError> {
    let (run, index, _) = vertex_location(path, index)?;
    Ok(runs(path)[run][index])
}

pub(super) fn move_vertex(
    path: &mut SourcePath,
    index: u32,
    value: XY,
) -> Result<(), SessionError> {
    let (run, index, closed) = vertex_location(path, index)?;
    let mut parts = runs_mut(path);
    let part = &mut parts[run];
    part[index] = value;
    if closed && index == 0 {
        *part.last_mut().expect("validated polygon ring") = value;
    }
    Ok(())
}

/// Point-to-segment distances in a named metric plane. Sample each edited
/// straight edge as well as its ends to notice a shortcut across a source
/// bend. The source-segment index avoids a quadratic scan of long roads.
pub(super) fn deviation(
    source: &SourcePath,
    drawn: &SourcePath,
    src: &str,
    display: &str,
) -> (Option<f64>, String) {
    if source == drawn {
        return (
            Some(0.),
            "The representation matches the source coordinates.".into(),
        );
    }
    let unavailable = || {
        (
            None,
            "Deviation unavailable because the paths do not share a usable metric projection."
                .to_string(),
        )
    };
    let (crs, metres) = if let Some(m) = carto_data::generalization::linear_metres_per_unit(display)
    {
        (display.to_owned(), m)
    } else {
        let p = runs(source)[0][0];
        let Some([lon, lat]) = carto_data::transform_points(&[p], src, "EPSG:4326")[0] else {
            return unavailable();
        };
        (
            format!("+proj=aeqd +lon_0={lon} +lat_0={lat} +datum=WGS84 +units=m +type=crs"),
            1.,
        )
    };
    let (Ok(a), Ok(b)) = (
        project(source, src, &crs, |p| p),
        project(drawn, src, &crs, |p| p),
    ) else {
        return unavailable();
    };
    let points = matches!(a, SourcePath::Point(_) | SourcePath::MultiPoint(_));
    let b_parts = runs(&b);
    let max_distance = if points {
        let tree = RTree::bulk_load(runs(&a).into_iter().flatten().copied().collect());
        b_parts
            .into_iter()
            .flatten()
            .filter_map(|p| tree.nearest_neighbor(p).map(|q| q.distance_2(p)))
            .fold(0., f64::max)
    } else {
        let tree = RTree::bulk_load(
            runs(&a)
                .into_iter()
                .flat_map(|v| v.windows(2).map(|w| Line::new(w[0], w[1])))
                .collect(),
        );
        b_parts
            .into_iter()
            .flat_map(|v| v.windows(2))
            .flat_map(|w| {
                (0..=16).map(move |n| {
                    let t = f64::from(n) / 16.;
                    [
                        w[0][0] * (1. - t) + w[1][0] * t,
                        w[0][1] * (1. - t) + w[1][1] * t,
                    ]
                })
            })
            .filter_map(|p| {
                tree.nearest_neighbor(&p)
                    .map(|segment| segment.distance_2(&p))
            })
            .fold(0., f64::max)
    }
    .sqrt()
        * metres;
    if !max_distance.is_finite() {
        return unavailable();
    }
    let projection = if crs == display {
        display
    } else {
        "a local azimuthal equidistant projection"
    };
    (
        Some(max_distance),
        format!(
            "Maximum sampled distance to the source in {projection}, in metres. Lines and polygon boundaries are sampled at sixteenths of each edited segment."
        ),
    )
}
