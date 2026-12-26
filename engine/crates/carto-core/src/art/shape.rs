//! Parametric artwork (#871). The node stores only its parameters. Drawing,
//! hit testing and Expand to Path share this double-precision construction.
//! Ellipse handles use the four-quarter cubic approximation of Path::circle.
//! Bounds use the extrema of the actual transformed cubics, including under
//! rotation or shear. A polygon or star starts at twelve o'clock, clockwise,
//! and is fitted to its box. A line runs from the origin to a signed delta.
use super::{ArtError, ArtField, ArtKind, MAX_ART_EXTENT_PT, NodeMode, PathNode, Subpath};

/// Maximum polygon sides or star points, before doubling for the inner vertices.
pub const MAX_SIDES: u16 = 256;

impl ArtKind {
    pub fn is_parametric_shape(&self) -> bool {
        matches!(
            self,
            Self::Rect { .. }
                | Self::Ellipse { .. }
                | Self::Polygon { .. }
                | Self::Star { .. }
                | Self::Line { .. }
        )
    }

    /// Only parametric primitives can be expanded. Keep the root artwork
    /// identity, transform and appearance on the owning node.
    pub fn expanded_shape(&self) -> Result<Self, ArtError> {
        if !self.is_parametric_shape() {
            return Err(ArtError::new(
                ArtField::Items,
                "Select a rectangle, ellipse, polygon, star or line.",
            ));
        }
        self.validate()?;
        Ok(Self::Path {
            subpaths: vec![outline(self)],
            fill_rule: super::FillRule::Nonzero,
        })
    }
}

pub(super) fn validate(kind: &ArtKind) -> Result<(), ArtError> {
    let check_count = |count, field| {
        if (3..=MAX_SIDES).contains(&count) {
            Ok(())
        } else {
            Err(ArtError::new(
                field,
                format!("Choose 3 to {MAX_SIDES} {}.", field.name()),
            ))
        }
    };
    let (w, h) = match *kind {
        ArtKind::Ellipse { w, h } => (w, h),
        ArtKind::Polygon { w, h, sides } => {
            check_count(sides, ArtField::Sides)?;
            (w, h)
        }
        ArtKind::Star {
            w,
            h,
            points,
            inner,
        } => {
            check_count(points, ArtField::Points)?;
            if !(0.0 < inner && inner < 1.0) {
                return Err(ArtError::new(
                    ArtField::Inner,
                    "The inner radius must be a fraction greater than 0 and less than 1.",
                ));
            }
            (w, h)
        }
        ArtKind::Line { w, h } => {
            if w.abs() <= MAX_ART_EXTENT_PT && h.abs() <= MAX_ART_EXTENT_PT && (w != 0. || h != 0.)
            {
                return Ok(());
            }
            return Err(ArtError::new(
                ArtField::SizePt,
                format!(
                    "Line endpoints must differ and offsets must be within ±{MAX_ART_EXTENT_PT} pt."
                ),
            ));
        }
        _ => unreachable!("only the four primitive kinds"),
    };
    if !(w > 0. && h > 0. && w <= MAX_ART_EXTENT_PT && h <= MAX_ART_EXTENT_PT) {
        return Err(ArtError::new(
            ArtField::SizePt,
            format!("Width and height must be positive and at most {MAX_ART_EXTENT_PT} pt."),
        ));
    }
    Ok(())
}

pub(super) fn outline(kind: &ArtKind) -> Subpath {
    match *kind {
        ArtKind::Rect { w, h, corner } => super::boolean::rect_subpath(w, h, corner),
        ArtKind::Ellipse { w, h } => ellipse(w, h),
        ArtKind::Polygon { w, h, sides } => radial(w, h, sides, None),
        ArtKind::Star {
            w,
            h,
            points,
            inner,
        } => radial(w, h, points, Some(inner)),
        ArtKind::Line { w, h } => Subpath {
            nodes: vec![PathNode::corner(1, [0., 0.]), PathNode::corner(2, [w, h])],
            closed: false,
        },
        _ => unreachable!("only parametric shapes have an outline"),
    }
}

fn ellipse(w: f64, h: f64) -> Subpath {
    const K: f64 = 0.552_284_749_830_793_6;
    let (rx, ry) = (w * 0.5, h * 0.5);
    let node = |id, [x, y]: [f64; 2], [dx, dy]: [f64; 2]| PathNode {
        id,
        p: [x, y],
        mode: NodeMode::Symmetric,
        in_handle: Some([x - dx, y - dy]),
        out_handle: Some([x + dx, y + dy]),
    };
    Subpath {
        closed: true,
        nodes: vec![
            node(1, [rx, 0.], [K * rx, 0.]),
            node(2, [w, ry], [0., K * ry]),
            node(3, [rx, h], [-K * rx, 0.]),
            node(4, [0., ry], [0., -K * ry]),
        ],
    }
}

fn radial(w: f64, h: f64, count: u16, inner: Option<f64>) -> Subpath {
    let n = u32::from(count.clamp(3, MAX_SIDES)) * if inner.is_some() { 2 } else { 1 };
    let mut min = [1.0_f64; 2];
    let mut max = [-1.0_f64; 2];
    let mut nodes = Vec::with_capacity(n as usize);
    for i in 0..n {
        let angle = std::f64::consts::TAU * f64::from(i) / f64::from(n);
        let r = if i % 2 == 0 { 1. } else { inner.unwrap_or(1.) };
        let p = [r * angle.sin(), -r * angle.cos()];
        for k in 0..2 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
        nodes.push(PathNode::corner(i + 1, p));
    }
    for node in &mut nodes {
        for (k, side) in [w, h].into_iter().enumerate() {
            node.p[k] = (node.p[k] - min[k]) / (max[k] - min[k]) * side;
        }
    }
    Subpath {
        closed: true,
        nodes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{Appearance, ArtNode, Page, Paint, Stroke, hit::hit_node};
    use crate::command::{AddArt, ArtPatch, Command, SetArt};
    use crate::{Color, Project};

    #[test]
    fn ellipse_uses_the_circle_quarter_arcs_with_symmetric_handles() {
        let radius = 20. * 72. / 25.4;
        let path = outline(&ArtKind::Ellipse {
            w: radius * 2.,
            h: radius * 2.,
        });
        assert_eq!(path.nodes.len(), 4);
        for (i, node) in path.nodes.iter().enumerate() {
            let angle = i as f64 * std::f64::consts::FRAC_PI_2;
            let p = [radius * (1. + angle.sin()), radius * (1. - angle.cos())];
            let k = radius * 4. * (2_f64.sqrt() - 1.) / 3.;
            let tangent = [angle.cos() * k, angle.sin() * k];
            assert_eq!(node.mode, NodeMode::Symmetric);
            for axis in 0..2 {
                assert!((node.p[axis] - p[axis]).abs() < 0.01);
                assert!((node.in_point()[axis] - p[axis] + tangent[axis]).abs() < 0.01);
                assert!((node.out_point()[axis] - p[axis] - tangent[axis]).abs() < 0.01);
            }
        }
    }

    #[test]
    fn render_hit_bounds_and_expanded_geometry_agree_through_transforms() {
        for (kind, count) in [
            (ArtKind::Ellipse { w: 40., h: 30. }, 4),
            (
                ArtKind::Polygon {
                    w: 40.,
                    h: 30.,
                    sides: 7,
                },
                7,
            ),
            (
                ArtKind::Star {
                    w: 40.,
                    h: 30.,
                    points: 5,
                    inner: 0.4,
                },
                10,
            ),
            (ArtKind::Line { w: -40., h: 0. }, 2),
        ] {
            let mut node = ArtNode::new("Shape", kind);
            node.transform = [1.2, 0.3, -0.2, 0.9, 70., 80.];
            node.appearance = Appearance::fill(Paint::solid(Color::WHITE))
                .with_stroke(Some(Stroke::solid(Color::BLACK, 1.)));
            node.validate().unwrap();
            let mut path = node.clone();
            path.kind = node.kind.expanded_shape().unwrap();
            path.validate().unwrap();
            assert_eq!(outline(&node.kind).nodes.len(), count);
            assert_eq!(node.page_bounds(), path.page_bounds());
            assert_eq!(
                node.kind.local_bounds(),
                if count == 2 {
                    [-40., 0., 0., 0.]
                } else {
                    [0., 0., 40., 30.]
                }
            );
            let drawn = node.kind.to_items(&node.appearance);
            assert!(!drawn.is_empty());
            assert_eq!(drawn, path.kind.to_items(&path.appearance));
            let center = super::super::apply_transform(
                &node.transform,
                if count == 2 { [-20., 0.] } else { [20., 15.] },
            );
            assert!(hit_node(&node, center, 0.1).is_some());
            assert_eq!(hit_node(&node, center, 0.1), hit_node(&path, center, 0.1));
            assert!(hit_node(&node, [200., 200.], 0.).is_none());
        }
    }

    #[test]
    fn shape_edits_expansion_and_reader_requirement_are_atomic() {
        let mut p = Project::new("Shapes");
        let page = Page::new("Art", [300., 300.]);
        let page_id = page.id;
        p.pages.push(page);
        let mut node = ArtNode::new(
            "Star",
            ArtKind::Star {
                w: 40.,
                h: 30.,
                points: 5,
                inner: 0.5,
            },
        );
        let id = node.id;
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        let mut add = AddArt {
            page: page_id,
            node,
            index: None,
        };
        add.apply(&mut p).unwrap();
        assert_eq!(p.schema_version, 20);
        let mut value = serde_json::to_value(&p).unwrap();
        assert_eq!(serde_json::from_value::<Project>(value.clone()).unwrap(), p);
        value["schema_version"] = 19.into();
        assert!(serde_json::from_value::<Project>(value).is_err());
        for patch in [
            ArtPatch {
                points: Some(257),
                ..Default::default()
            },
            ArtPatch {
                sides: Some(8),
                ..Default::default()
            },
            ArtPatch {
                inner: Some(1.),
                ..Default::default()
            },
            ArtPatch {
                size_pt: Some([0., 12.]),
                ..Default::default()
            },
        ] {
            let before = p.clone();
            assert!(SetArt::new(id, patch).apply(&mut p).is_err());
            assert_eq!(p, before);
        }
        let mut edit = SetArt::new(
            id,
            ArtPatch {
                points: Some(8),
                inner: Some(0.3),
                ..Default::default()
            },
        );
        edit.apply(&mut p).unwrap();
        p.art_mut(id).unwrap().locked = true;
        let mut expand = SetArt::expand_shape(id);
        assert!(expand.apply(&mut p).is_err());
        p.art_mut(id).unwrap().locked = false;
        let before = p.clone();
        expand.apply(&mut p).unwrap();
        assert!(p.schema_version < 20);
        assert!(
            matches!(&p.art(id).unwrap().kind, ArtKind::Path{subpaths,..} if subpaths[0].nodes.len()==16)
        );
        expand.revert(&mut p).unwrap();
        assert_eq!(p, before);
        edit.revert(&mut p).unwrap();
        add.revert(&mut p).unwrap();
        assert!(p.schema_version < 20);
    }
}
