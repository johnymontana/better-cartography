//! Parametric artwork. The displayed outline and Expand to Path share the
//! same local Bézier nodes. Polygon and star controls describe their tight
//! bounding box and the first (top) outer vertex points north.
use super::{
    ArtError, ArtField, ArtKind, MAX_ART_EXTENT_PT,
    boolean::{KAPPA, rect_subpath},
    path::{FillRule, NodeMode, PathNode, Subpath},
};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, TAU};

pub const MAX_SHAPE_SIDES: u16 = 128;

#[derive(Debug, Copy, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShapeGeometry {
    Rect {
        w: f64,
        h: f64,
        #[serde(default)]
        corner: f64,
    },
    Ellipse {
        w: f64,
        h: f64,
    },
    Polygon {
        w: f64,
        h: f64,
        sides: u16,
    },
    Star {
        w: f64,
        h: f64,
        points: u16,
        inner: f64,
    },
    /// From the local origin to this signed offset in points.
    Line {
        to: [f64; 2],
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ShapeEdit {
    Set(ShapeGeometry),
    Expand,
}

impl ArtKind {
    pub fn shape_geometry(&self) -> Option<ShapeGeometry> {
        Some(match *self {
            Self::Rect { w, h, corner } => ShapeGeometry::Rect { w, h, corner },
            Self::Ellipse { w, h } => ShapeGeometry::Ellipse { w, h },
            Self::Polygon { w, h, sides } => ShapeGeometry::Polygon { w, h, sides },
            Self::Star {
                w,
                h,
                points,
                inner,
            } => ShapeGeometry::Star {
                w,
                h,
                points,
                inner,
            },
            Self::Line { to } => ShapeGeometry::Line { to },
            _ => return None,
        })
    }
}

impl From<ShapeGeometry> for ArtKind {
    fn from(shape: ShapeGeometry) -> Self {
        match shape {
            ShapeGeometry::Rect { w, h, corner } => Self::Rect { w, h, corner },
            ShapeGeometry::Ellipse { w, h } => Self::Ellipse { w, h },
            ShapeGeometry::Polygon { w, h, sides } => Self::Polygon { w, h, sides },
            ShapeGeometry::Star {
                w,
                h,
                points,
                inner,
            } => Self::Star {
                w,
                h,
                points,
                inner,
            },
            ShapeGeometry::Line { to } => Self::Line { to },
        }
    }
}

impl ShapeGeometry {
    pub fn validate(self) -> Result<(), ArtError> {
        let size = |w: f64, h: f64| {
            if [w, h].iter().all(|&v| v > 0. && v <= MAX_ART_EXTENT_PT) {
                Ok(())
            } else {
                Err(ArtError::new(
                    ArtField::SizePt,
                    format!("width and height must be positive and at most {MAX_ART_EXTENT_PT} pt"),
                ))
            }
        };
        let count = |n, field| {
            if (3..=MAX_SHAPE_SIDES).contains(&n) {
                Ok(())
            } else {
                Err(ArtError::new(
                    field,
                    format!(
                        "a shape needs between 3 and {MAX_SHAPE_SIDES} vertices on the outer ring"
                    ),
                ))
            }
        };
        match self {
            Self::Rect { w, h, corner } => super::rect::validate(w, h, corner),
            Self::Ellipse { w, h } => size(w, h),
            Self::Polygon { w, h, sides } => {
                size(w, h)?;
                count(sides, ArtField::Sides)
            }
            Self::Star {
                w,
                h,
                points,
                inner,
            } => {
                size(w, h)?;
                count(points, ArtField::Points)?;
                if inner > 0. && inner < 1. {
                    Ok(())
                } else {
                    Err(ArtError::new(
                        ArtField::Inner,
                        "inner radius must be a fraction strictly between zero and one",
                    ))
                }
            }
            Self::Line { to } => {
                if to != [0., 0.] && to.iter().all(|v| v.abs() <= MAX_ART_EXTENT_PT) {
                    Ok(())
                } else {
                    Err(ArtError::new(
                        ArtField::To,
                        format!(
                            "line endpoint must be finite, distinct from its start and within ±{MAX_ART_EXTENT_PT} pt"
                        ),
                    ))
                }
            }
        }
    }

    pub fn subpath(self) -> Subpath {
        match self {
            Self::Rect { w, h, corner } => rect_subpath(w, h, corner),
            Self::Ellipse { w, h } => {
                let [rx, ry] = [w / 2., h / 2.];
                let nodes = [
                    ([rx, 0.], [KAPPA * rx, 0.]),
                    ([w, ry], [0., KAPPA * ry]),
                    ([rx, h], [-KAPPA * rx, 0.]),
                    ([0., ry], [0., -KAPPA * ry]),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, ([x, y], [dx, dy]))| PathNode {
                    id: i as u32 + 1,
                    p: [x, y],
                    in_handle: Some([x - dx, y - dy]),
                    out_handle: Some([x + dx, y + dy]),
                    mode: NodeMode::Symmetric,
                })
                .collect();
                Subpath {
                    closed: true,
                    nodes,
                }
            }
            Self::Polygon { w, h, sides } => radial(w, h, sides, None),
            Self::Star {
                w,
                h,
                points,
                inner,
            } => radial(w, h, points, Some(inner)),
            Self::Line { to } => Subpath {
                closed: false,
                nodes: vec![PathNode::corner(1, [0., 0.]), PathNode::corner(2, to)],
            },
        }
    }

    /// Exact analytic extrema of the displayed outline after the affine.
    /// The four cubics of a turned ellipse can reach slightly beyond the
    /// mathematical conic. Use their derivative roots just as its expanded
    /// path does, so picking, placement guards and expansion agree.
    pub fn bounds(self, t: &[f64; 6]) -> [f64; 4] {
        super::path::bounds(&[self.subpath()], t)
    }
}

fn radial(w: f64, h: f64, count: u16, inner: Option<f64>) -> Subpath {
    let n = usize::from(count) * if inner.is_some() { 2 } else { 1 };
    let mut nodes: Vec<_> = (0..n)
        .map(|i| {
            let r = if i % 2 == 1 { inner.unwrap_or(1.) } else { 1. };
            let (s, c) = (TAU * i as f64 / n as f64 - FRAC_PI_2).sin_cos();
            PathNode::corner(i as u32 + 1, [r * c, r * s])
        })
        .collect();
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for node in &nodes {
        for axis in 0..2 {
            lo[axis] = lo[axis].min(node.p[axis]);
            hi[axis] = hi[axis].max(node.p[axis]);
        }
    }
    for node in &mut nodes {
        for (axis, size) in [w, h].into_iter().enumerate() {
            node.p[axis] = (node.p[axis] - lo[axis]) / (hi[axis] - lo[axis]) * size;
        }
    }
    Subpath {
        closed: true,
        nodes,
    }
}

impl ShapeEdit {
    pub fn apply(&self, original: &ArtKind) -> Result<ArtKind, ArtError> {
        let shape = original.shape_geometry().ok_or_else(|| {
            ArtError::new(
                ArtField::Geometry,
                format!("a {} has no parametric shape controls", original.noun()),
            )
        })?;
        match self {
            Self::Set(next) => {
                if std::mem::discriminant(&shape) != std::mem::discriminant(next) {
                    return Err(ArtError::new(
                        ArtField::Geometry,
                        "the shape type must match the selected artwork",
                    ));
                }
                next.validate()?;
                Ok((*next).into())
            }
            Self::Expand => {
                if matches!(shape,ShapeGeometry::Rect{w,h,..} if w<=0. || h<=0.) {
                    return Err(ArtError::new(
                        ArtField::SizePt,
                        "an empty rectangle has no outline to expand",
                    ));
                }
                Ok(ArtKind::Path {
                    subpaths: vec![shape.subpath()],
                    fill_rule: FillRule::Nonzero,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;
    use crate::art::{
        Appearance, ArtNode, Paint, Stroke,
        hit::{HitPart, hit_node},
    };

    #[test]
    fn parametric_ellipse_and_expanded_nodes_share_paint_and_control_positions() {
        let d = 40. * 72. / 25.4;
        let kind = ArtKind::Ellipse { w: d, h: d };
        let appearance = Appearance::fill(Paint::solid(Color::BLACK));
        let path = ShapeEdit::Expand.apply(&kind).unwrap();
        assert_eq!(kind.to_items(&appearance), path.to_items(&appearance));
        let ArtKind::Path { subpaths, .. } = path else {
            unreachable!()
        };
        let r = d / 2.;
        // Independent SVG quarter-circle reference, centred at [r,r].
        let k = 0.5522847498307936 * r;
        let expected = [
            ([r, 0.], [r + k, 0.]),
            ([d, r], [d, r + k]),
            ([r, d], [r - k, d]),
            ([0., r], [0., r - k]),
        ];
        assert_eq!(subpaths[0].nodes.len(), 4);
        for (node, (p, out)) in subpaths[0].nodes.iter().zip(expected) {
            assert!(node.mode == NodeMode::Symmetric);
            let handle = node.out_handle.unwrap();
            for a in 0..2 {
                assert!((node.p[a] - p[a]).abs() < 0.01);
                assert!((handle[a] - out[a]).abs() < 0.01);
            }
        }
        let mut node = ArtNode::new("E", ArtKind::Ellipse { w: 20., h: 10. });
        node.appearance = appearance;
        assert_eq!(hit_node(&node, [10., 5.], 0.), Some(HitPart::Fill));
        assert_eq!(hit_node(&node, [0.1, 0.1], 0.), None);
        let actual = node.bounds_through(&[1., 2., 3., -4., 7., 11.]);
        let delta = [325_f64.sqrt(), 800_f64.sqrt()];
        let expected = [
            32. - delta[0],
            11. - delta[1],
            32. + delta[0],
            11. + delta[1],
        ];
        for (a, b) in actual.into_iter().zip(expected) {
            assert!((a - b).abs() < 0.01, "{a} vs ideal ellipse {b}");
        }
        let mut expanded = node.clone();
        expanded.kind = ShapeEdit::Expand.apply(&node.kind).unwrap();
        assert_eq!(actual, expanded.bounds_through(&[1., 2., 3., -4., 7., 11.]));
        // A 0.31 rad rotation exposes the standard cubic's outward bulge.
        // The mathematically exact circle would clear the limit by 0.005 pt.
        let (sin, cos) = 0.31_f64.sin_cos();
        let mut near_limit = ArtNode::new("At edge", ArtKind::Ellipse { w: 100., h: 100. });
        near_limit.transform = [
            cos,
            sin,
            -sin,
            cos,
            MAX_ART_EXTENT_PT - 50. - 50. * (cos - sin) - 0.005,
            0.,
        ];
        assert!(near_limit.validate().is_err());
    }

    #[test]
    fn polygon_star_and_line_bounds_and_hits_follow_drawn_vertices_in_each_direction() {
        let shapes = [
            ShapeGeometry::Polygon {
                w: 40.,
                h: 70.,
                sides: 3,
            },
            ShapeGeometry::Star {
                w: 40.,
                h: 70.,
                points: 5,
                inner: 0.22,
            },
        ];
        for (shape, n) in shapes.into_iter().zip([3, 10]) {
            let kind = ArtKind::from(shape);
            let mut node = ArtNode::new("Shape", kind.clone());
            node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
            assert_eq!(shape.subpath().nodes.len(), n);
            assert_eq!(node.page_bounds(), [0., 0., 40., 70.]);
            assert_eq!(hit_node(&node, [20., 35.], 0.), Some(HitPart::Fill));
            assert_eq!(hit_node(&node, [0.01, 0.01], 0.), None);
            assert_eq!(
                kind.to_items(&node.appearance),
                ShapeEdit::Expand
                    .apply(&kind)
                    .unwrap()
                    .to_items(&node.appearance)
            );
        }
        for to in [
            [0., -5.],
            [0., 5.],
            [-9., 0.],
            [9., 0.],
            [9., -5.],
            [-9., 5.],
            [-9., -5.],
            [9., 5.],
        ] {
            let shape = ShapeGeometry::Line { to };
            let mut node = ArtNode::new("Line", shape.into());
            node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
            assert!(node.kind.to_items(&node.appearance).is_empty());
            node.appearance = node
                .appearance
                .with_stroke(Some(Stroke::solid(Color::BLACK, 2.)));
            assert!(node.validate().is_ok());
            assert_eq!(
                node.page_bounds(),
                [to[0].min(0.), to[1].min(0.), to[0].max(0.), to[1].max(0.)]
            );
            assert_eq!(
                hit_node(&node, [to[0] / 2., to[1] / 2.], 0.),
                Some(HitPart::Stroke)
            );
            assert!(!shape.subpath().closed);
            assert_eq!(shape.subpath().nodes[1].p, to);
            assert_eq!(
                node.kind.to_items(&node.appearance),
                ShapeEdit::Expand
                    .apply(&node.kind)
                    .unwrap()
                    .to_items(&node.appearance)
            );
        }
        assert!(
            ShapeGeometry::Ellipse {
                w: f64::INFINITY,
                h: 1.
            }
            .validate()
            .is_err()
        );
        for n in [0, 2, 129, u16::MAX] {
            assert!(
                ShapeGeometry::Polygon {
                    w: 2.,
                    h: 3.,
                    sides: n
                }
                .validate()
                .is_err()
            );
        }
        for r in [-1., 0., 1., f64::NAN] {
            assert!(
                ShapeGeometry::Star {
                    w: 2.,
                    h: 3.,
                    points: 5,
                    inner: r
                }
                .validate()
                .is_err()
            );
        }
        assert!(ShapeGeometry::Line { to: [0., 0.] }.validate().is_err());
    }
}
