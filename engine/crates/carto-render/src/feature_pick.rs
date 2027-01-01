//! Pick the semantic feature carried by a rendered path. Traverse from the
//! front, using the same filled markers, stroke caps/joins/dashes, transforms
//! and clips that the canvas paints. The probe is in display coordinates.
// Branch-only R04 measurement.
pub mod s7;

use carto_core::LayerId;
use carto_core::display_list::{DisplayList, FeatureRef, Group, Item, Paint, PathItem};
use skia_safe::{Matrix, Path, PathBuilder, PathOp, path_utils};

use crate::raster::{sk_matrix, sk_path, stroke_shape_paint};

/// A page-space clipping outline, evaluated with the same Skia fill rule and
/// Bézier geometry as the map marks. Prepared once per gesture.
pub struct ClipOutline(Path);
impl ClipOutline {
    pub fn new(path: &carto_core::display_list::Path, transform: [f64; 6]) -> Self {
        Self(sk_path(path).with_transform(&sk_matrix(&transform.map(|v| v as f32))))
    }
    pub fn contains(&self, p: [f64; 2]) -> bool {
        self.0.contains((p[0] as f32, p[1] as f32))
    }
}

pub fn feature_at(
    list: &DisplayList,
    frame: Option<&str>,
    layer: Option<LayerId>,
    point: [f64; 2],
    radius: f64,
) -> Option<FeatureRef> {
    let probe = Path::circle(
        (point[0] as f32, point[1] as f32),
        radius.max(0.001) as f32,
        None,
    );
    let frame = frame.map(|id| format!("frame-{id}"));
    visit(&list.root, &probe, frame.as_deref(), &|f| {
        layer.is_none_or(|id| id == f.layer)
    })
}

/// Whether any painted mark of this exact row is present within the current
/// viewport, after all group transforms, clips, visibility and scale rules.
pub fn contains_feature(
    list: &DisplayList,
    frame: Option<&str>,
    size: [f64; 2],
    feature: FeatureRef,
) -> bool {
    let probe = Path::rect(
        skia_safe::Rect::from_xywh(0., 0., size[0] as f32, size[1] as f32),
        None,
    );
    let frame = frame.map(|id| format!("frame-{id}"));
    visit(&list.root, &probe, frame.as_deref(), &|f| f == feature).is_some()
}

fn visit(
    group: &Group,
    probe: &Path,
    frame: Option<&str>,
    accepts: &impl Fn(FeatureRef) -> bool,
) -> Option<FeatureRef> {
    if group.opacity <= 0. {
        return None;
    }
    let mut local = probe.with_transform(&sk_matrix(&group.transform).invert()?);
    if let Some(clip) = &group.clip {
        local = local.op(&sk_path(clip), PathOp::Intersect)?;
        if local.is_empty() {
            return None;
        }
    }
    let frame = frame.filter(|id| group.id.as_deref() != Some(*id));
    for item in group.items.iter().rev() {
        match item {
            Item::Group(child) => {
                if let Some(hit) = visit(child, &local, frame, accepts) {
                    return Some(hit);
                }
            }
            Item::Path(path) if frame.is_none() => {
                if let Some(feature) = path.feature
                    && accepts(feature)
                    && hits(path, &local)
                {
                    return Some(feature);
                }
            }
            _ => {}
        }
    }
    None
}

fn hits(item: &PathItem, probe: &Path) -> bool {
    let Some([x0, y0, x1, y1]) = item.path.bounds() else {
        return false;
    };
    // Skia's default miter limit is four stroke widths. Reject disjoint
    // features before constructing their precise stroke or doing path ops.
    let reach = item.stroke.as_ref().map_or(0., |s| s.width * 4.);
    if !skia_safe::Rect::new(x0 - reach, y0 - reach, x1 + reach, y1 + reach)
        .intersects(probe.bounds())
    {
        return false;
    }
    let path = sk_path(&item.path);
    let overlaps = |p: &Path| {
        p.bounds().intersects(probe.bounds())
            && p.op(probe, PathOp::Intersect)
                .is_some_and(|p| !p.is_empty())
    };
    if item.fill.as_ref().is_some_and(visible_ink) && overlaps(&path) {
        return true;
    }
    let Some(s) = item
        .stroke
        .as_ref()
        .filter(|s| s.is_drawn() && visible_ink(&s.paint))
    else {
        return false;
    };
    let mut outline = PathBuilder::new();
    path_utils::fill_path_with_paint(
        &path,
        &stroke_shape_paint(s),
        &mut outline,
        None,
        None::<Matrix>,
    ) && overlaps(&outline.detach())
}

/// Bounding box of the painted parts of a selection, in display points.
/// Visit the same feature-tagged paths as the picker. A source envelope
/// would include suppressed marks and miss representation displacements.
pub fn painted_bounds(
    list: &DisplayList,
    size: [u32; 2],
    selected: impl Fn(FeatureRef) -> bool,
) -> Option<[f64; 4]> {
    fn collect(
        group: &Group,
        parent: &Matrix,
        clip: &Path,
        selected: &impl Fn(FeatureRef) -> bool,
        bounds: &mut skia_safe::Rect,
    ) {
        if group.opacity <= 0. {
            return;
        }
        let matrix = Matrix::concat(parent, &sk_matrix(&group.transform));
        let clipped;
        let clip = if let Some(mask) = &group.clip {
            let Some(region) = clip.op(&sk_path(mask).with_transform(&matrix), PathOp::Intersect)
            else {
                return;
            };
            if region.is_empty() {
                return;
            }
            clipped = region;
            &clipped
        } else {
            clip
        };
        for item in &group.items {
            match item {
                Item::Group(child) => collect(child, &matrix, clip, selected, bounds),
                Item::Path(item) if item.feature.is_some_and(selected) => {
                    let mut include = |ink: &Path| {
                        let ink = ink.with_transform(&matrix);
                        if ink.bounds().intersects(clip.bounds())
                            && let Some(part) = ink.op(clip, PathOp::Intersect)
                        {
                            bounds.join(part.bounds());
                        }
                    };
                    let path = sk_path(&item.path);
                    if item.fill.as_ref().is_some_and(visible_ink) {
                        include(&path);
                    }
                    if let Some(stroke) = item
                        .stroke
                        .as_ref()
                        .filter(|s| s.is_drawn() && visible_ink(&s.paint))
                    {
                        let mut outline = PathBuilder::new();
                        if path_utils::fill_path_with_paint(
                            &path,
                            &stroke_shape_paint(stroke),
                            &mut outline,
                            None,
                            None::<Matrix>,
                        ) {
                            include(&outline.detach());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let clip = Path::rect(
        skia_safe::Rect::from_xywh(0., 0., size[0] as f32, size[1] as f32),
        None,
    );
    let mut bounds = skia_safe::Rect::default();
    collect(
        &list.root,
        &Matrix::default(),
        &clip,
        &selected,
        &mut bounds,
    );
    (!bounds.is_empty())
        .then(|| [bounds.left, bounds.top, bounds.right, bounds.bottom].map(f64::from))
}

fn visible_ink(paint: &Paint) -> bool {
    paint.gradient.as_ref().map_or_else(
        || paint.color.a != 0,
        |g| g.stops.iter().any(|s| s.color.a != 0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Color;
    use carto_core::display_list::{Path as IrPath, Stroke};

    fn rectangle(left: f32, top: f32, right: f32, bottom: f32) -> IrPath {
        let mut path = IrPath::new();
        path.move_to([left, top])
            .line_to([right, top])
            .line_to([right, bottom])
            .line_to([left, bottom])
            .close();
        path
    }

    #[test]
    fn anchor_hits_obey_painted_order_frame_clip_dash_and_transparency() {
        let layer = LayerId::new();
        let feature = |id| FeatureRef {
            layer,
            feature_id: id,
        };
        let shape = |id, color: Color| {
            Item::Path(PathItem {
                path: rectangle(0., 0., 100., 100.),
                fill: Some(color.into()),
                stroke: None,
                feature: Some(feature(id)),
            })
        };
        let mut line = IrPath::new();
        line.move_to([0., 10.]).line_to([100., 10.]);
        let mut stroke = Stroke::new(Color::rgb(100, 10, 10), 4.);
        stroke.dash = Some(vec![10., 10.]);
        let dashed = Item::Path(PathItem {
            path: line,
            fill: None,
            stroke: Some(stroke),
            feature: Some(feature(2)),
        });
        let front = Group {
            id: Some("frame-front".into()),
            transform: [1., 0., 0., 1., 20., 5.],
            clip: Some(rectangle(0., 0., 60., 40.)),
            items: vec![
                shape(1, Color::rgb(0, 0, 0)),
                dashed,
                shape(3, Color::TRANSPARENT),
            ],
            ..Group::default()
        };
        let mut scene = DisplayList::default();
        scene.root.items = vec![shape(0, Color::rgb(50, 50, 50)), Item::Group(front)];
        let pick = |frame, point| feature_at(&scene, frame, None, point, 0.2).map(|r| r.feature_id);
        assert_eq!(pick(None, [25., 15.]), Some(2));
        assert_eq!(pick(None, [35., 15.]), Some(1)); // dash gap
        assert_eq!(pick(None, [81., 15.]), Some(0)); // outside translated clip
        assert_eq!(pick(Some("front"), [81., 15.]), None);
        assert_eq!(pick(Some("different"), [25., 15.]), None);
        let bounds = |id| painted_bounds(&scene, [78, 98], |f| f == feature(id));
        assert_eq!(bounds(1), Some([20., 5., 78., 45.]));
        // The final dash ends at local x=50. Its round cap contributes
        // half the stroke width before the 20-point group translation.
        assert_eq!(bounds(2), Some([20., 13., 72., 17.]));
        assert_eq!(bounds(3), None);
        assert_eq!(bounds(99), None);
    }
}
