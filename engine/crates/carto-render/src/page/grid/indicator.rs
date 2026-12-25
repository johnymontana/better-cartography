//! A locator traces the visible box of the source map in source-local
//! points. Each subdivision is sampled *before* the change of CRS, so a
//! rotated view traces four curves rather than its query bounding box.
use super::*;
use carto_core::art::{Appearance, ArtId, ArtKind, Stroke};
use std::{cell::RefCell, collections::VecDeque, sync::Arc};

type Point = [f64; 2];

/// Full geometric inputs as well as the document revision. A temporary
/// contents-mode pan can change either view without advancing history.
#[derive(PartialEq)]
struct ViewKey {
    id: ArtId,
    size: Point,
    center: Point,
    rotation: f64,
    scale: f64,
    fit: Option<[f64; 4]>,
    crs: String,
}

impl ViewKey {
    fn new(id: ArtId, g: &FrameGeometry<'_>) -> Self {
        Self {
            id,
            size: [g.w, g.h],
            center: g.view.center,
            rotation: g.view.rotation_deg,
            scale: g.view.scale_denominator,
            fit: g.view.fit_extent,
            crs: g.crs.clone(),
        }
    }
}
#[derive(PartialEq)]
struct Key {
    revision: u64,
    source: ViewKey,
    target: ViewKey,
}

#[derive(Default)]
struct Trace {
    parts: Vec<Vec<Point>>,
    invalid: usize,
}

thread_local! {
    static CACHE: RefCell<VecDeque<(Key,Arc<Trace>)>> = const { RefCell::new(VecDeque::new()) };
}

pub(super) fn project_boundary(
    points: &[Point],
    src: &FrameGeometry<'_>,
    dst: &FrameGeometry<'_>,
) -> Vec<Option<Point>> {
    let mut coordinates = Vec::with_capacity(points.len());
    let mut valid = Vec::with_capacity(points.len());
    for &uv in points {
        let mut xy = frame::from_local(src.view, src.w, src.h, src.degrees, uv);
        let mut ok = true;
        if let Some(unit) = src.degrees {
            let turn = 360.0 / unit;
            ok = (xy[1] * unit).abs() <= 90.0;
            xy[0] = (xy[0] + turn * 0.5).rem_euclid(turn) - turn * 0.5;
        }
        valid.push(ok);
        coordinates.push(if ok { xy } else { [0., 0.] });
    }
    let center = (dst.extent[0] + dst.extent[2]) * 0.5;
    carto_data::transform_points(&coordinates, &src.crs, &dst.crs)
        .into_iter()
        .zip(valid)
        .map(|(p, ok)| {
            let mut xy = p.filter(|_| ok)?;
            if let Some(unit) = dst.degrees {
                let turn = 360.0 / unit;
                xy[0] += ((center - xy[0]) / turn).round() * turn;
            }
            let local = dst.local(xy);
            local.iter().all(|n| n.is_finite()).then_some(local)
        })
        .collect()
}

fn trace(src: &FrameGeometry<'_>, dst: &FrameGeometry<'_>) -> Trace {
    let edge = |axis, value, to| Curve {
        axis,
        value,
        from: 0.0,
        to,
    };
    let edges = [
        edge(GridAxis::Northing, 0., src.w),
        edge(GridAxis::Easting, src.w, src.h),
        edge(GridAxis::Northing, src.h, src.w),
        edge(GridAxis::Easting, 0., src.h),
    ];
    let mut outline = Trace::default();
    let mut current = Vec::new();
    let step = src.w.max(src.h) / 64.;
    let sides = densify(&edges, &src.crs, dst, step, Some(src));
    for (i, (mut samples, mut gaps)) in sides.into_iter().enumerate() {
        if i >= 2 {
            samples.reverse();
            gaps.reverse();
        }
        for (j, sample) in samples.iter().enumerate() {
            if let Some(point) = sample.p {
                if current.last() != Some(&point) {
                    current.push(point);
                }
            } else {
                outline.invalid += 1;
            }
            if sample.p.is_none() || gaps.get(j) == Some(&Gap::Split) {
                if current.len() >= 2 {
                    outline.parts.push(std::mem::take(&mut current));
                }
                current.clear();
            }
        }
    }
    if current.len() >= 2 {
        // Join the first and last pieces only at the shared corner.
        if let Some(first) = outline.parts.first_mut()
            && first.first() == current.last()
        {
            current.extend_from_slice(&first[1..]);
            *first = current;
        } else {
            outline.parts.push(current);
        }
    }
    outline.parts = clip_parts(outline.parts, dst.outer);
    outline
}

fn cached(key: Key, src: &FrameGeometry<'_>, dst: &FrameGeometry<'_>) -> Arc<Trace> {
    if let Some(value) = CACHE.with(|c| {
        c.borrow()
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| Arc::clone(v))
    }) {
        return value;
    }
    let result = Arc::new(trace(src, dst));
    if result.parts.iter().map(Vec::len).sum::<usize>() <= 8192 {
        CACHE.with(|c| {
            let mut q = c.borrow_mut();
            if q.len() == 16 {
                q.pop_front();
            }
            q.push_back((key, Arc::clone(&result)));
        });
    }
    result
}

pub(in crate::page) fn items(
    f: &FrameNode<'_>,
    project: &Project,
    warnings: &mut Vec<String>,
) -> Vec<Item> {
    if f.view.extent_indicators.is_empty() {
        return vec![];
    }
    let dst = FrameGeometry::new(f.view, f.w, f.h, &project.crs, 0.);
    let mut items = Vec::new();
    for i in &f.view.extent_indicators {
        let Some(ArtKind::Frame { w, h, view, .. }) = project.art(i.of).map(|n| &n.kind) else {
            warnings.push(format!(
                "Map frame “{}” is missing extent source {}.",
                f.node.name, i.of
            ));
            continue;
        };
        let src = FrameGeometry::new(view, *w, *h, &project.crs, 0.);
        let key = Key {
            revision: project.revision,
            source: ViewKey::new(i.of, &src),
            target: ViewKey::new(f.node.id, &dst),
        };
        let trace = cached(key, &src, &dst);
        if trace.invalid != 0 {
            warnings.push(format!("Map frame “{}” omitted {} extent samples from {} that could not project from {} to {}.",f.node.name,trace.invalid,i.of,src.crs,dst.crs));
        }
        let mut path = Path::new();
        for part in &trace.parts {
            let points: Vec<_> = part.iter().map(|p| p.map(|x| x as f32)).collect();
            path.add_polyline(&points);
        }
        let style =
            Appearance::none().with_stroke(Some(Stroke::solid(i.style.color, i.style.width_pt)));
        items.extend(frame_grid::style_items(&style, &path));
    }
    if items.is_empty() {
        return items;
    }
    vec![Item::Group(Group {
        name: Some("extent indicators".into()),
        clip: Some(box_path(f.w, f.h)),
        items,
        ..Group::default()
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dateline_splits_the_perimeter_without_a_chord_across_the_world() {
        let mut src = FrameView::fixed([180., 15.], 1e7);
        src.crs = Some(Crs::WGS84);
        let dst = FrameView::fixed([0., 0.], 2.0e8);
        let s = FrameGeometry::new(&src, 300., 200., &Crs::WEB_MERCATOR, 0.);
        let d = FrameGeometry::new(&dst, 620., 450., &Crs::WEB_MERCATOR, 0.);
        let result = trace(&s, &d);
        assert_eq!(result.parts.len(), 2);
        assert_eq!(result.invalid, 0);
        for part in result.parts {
            assert!(part.iter().all(|p| p[0] < 60.) || part.iter().all(|p| p[0] > 560.));
        }
    }

    #[test]
    fn rotated_edges_curve_in_mercator_and_both_frames_invalidate_a_draft() {
        let mut src = FrameView::fixed([-110., 65.], 2.0e7);
        src.crs = Some(Crs::WGS84);
        src.rotation_deg = 30.;
        let mut dst = FrameView::fixed([-12_245_144., 9_608_371.], 4e7);
        dst.rotation_deg = -17.;
        let source = ArtId::new();
        let target = ArtId::new();
        let compute = |a: &FrameView, b: &FrameView| {
            let s = FrameGeometry::new(a, 260., 200., &Crs::WEB_MERCATOR, 0.);
            let d = FrameGeometry::new(b, 450., 350., &Crs::WEB_MERCATOR, 0.);
            cached(
                Key {
                    revision: 3,
                    source: ViewKey::new(source, &s),
                    target: ViewKey::new(target, &d),
                },
                &s,
                &d,
            )
        };
        let first = compute(&src, &dst);
        assert!(Arc::ptr_eq(&first, &compute(&src, &dst)));
        assert!(
            first
                .parts
                .iter()
                .any(|p| p.windows(3).any(|w| to_segment(w[1], w[0], w[2]) > 0.0001))
        );
        src.center[0] += 1.;
        let second = compute(&src, &dst);
        assert_ne!(first.parts, second.parts);
        dst.center[1] += 500_000.;
        let clipped = compute(&src, &dst);
        assert_ne!(second.parts, clipped.parts);
        assert!(
            clipped
                .parts
                .iter()
                .flatten()
                .all(|p| (-1e-8..=450.000001).contains(&p[0])
                    && (-1e-8..=350.000001).contains(&p[1]))
        );
        src.center[1] = 89.;
        assert!(compute(&src, &dst).invalid > 0);
    }
}
