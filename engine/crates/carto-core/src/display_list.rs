//! Display-list intermediate representation.
//!
//! Every renderer backend (Skia GPU, Skia raster, PDF, SVG) consumes this
//! and nothing else, which is what makes screen and export identical. It is
//! also the representation of "frozen" vector art.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::project::LayerId;
use crate::style::Color;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DisplayList {
    pub root: Group,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Stable id (layer id, feature id…) carried into SVG/PDF output.
    pub id: Option<String>,
    pub name: Option<String>,
    pub opacity: f32,
    pub blend: BlendMode,
    pub items: Vec<Item>,
}

impl Default for Group {
    fn default() -> Self {
        Group {
            id: None,
            name: None,
            opacity: 1.0,
            blend: BlendMode::Normal,
            items: Vec::new(),
        }
    }
}

impl Group {
    pub fn named(name: impl Into<String>) -> Self {
        Group {
            name: Some(name.into()),
            ..Default::default()
        }
    }

    pub fn push(&mut self, item: Item) {
        self.items.push(item);
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Total number of leaf items, recursively.
    pub fn leaf_count(&self) -> usize {
        self.items
            .iter()
            .map(|i| match i {
                Item::Group(g) => g.leaf_count(),
                _ => 1,
            })
            .sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    SoftLight,
    HardLight,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Group(Group),
    Path(PathItem),
    Text(TextItem),
    Image(ImageItem),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathItem {
    pub path: Path,
    pub fill: Option<Paint>,
    pub stroke: Option<Stroke>,
    pub feature: Option<FeatureRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FeatureRef {
    pub layer: LayerId,
    pub feature_id: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paint {
    pub color: Color,
}

impl From<Color> for Paint {
    fn from(color: Color) -> Self {
        Paint { color }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineCap {
    Butt,
    #[default]
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineJoin {
    Miter,
    #[default]
    Round,
    Bevel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub paint: Paint,
    /// Width in output pixels/points.
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub dash: Option<Vec<f32>>,
}

impl Stroke {
    pub fn new(color: Color, width: f32) -> Self {
        Stroke {
            paint: Paint { color },
            width,
            cap: LineCap::default(),
            join: LineJoin::default(),
            dash: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Path {
    pub commands: Vec<PathCmd>,
    pub fill_rule: FillRule,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCmd {
    MoveTo([f32; 2]),
    LineTo([f32; 2]),
    QuadTo([f32; 2], [f32; 2]),
    CubicTo([f32; 2], [f32; 2], [f32; 2]),
    Close,
}

impl Path {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn move_to(&mut self, p: [f32; 2]) -> &mut Self {
        self.commands.push(PathCmd::MoveTo(p));
        self
    }

    pub fn line_to(&mut self, p: [f32; 2]) -> &mut Self {
        self.commands.push(PathCmd::LineTo(p));
        self
    }

    pub fn quad_to(&mut self, c: [f32; 2], p: [f32; 2]) -> &mut Self {
        self.commands.push(PathCmd::QuadTo(c, p));
        self
    }

    pub fn cubic_to(&mut self, c1: [f32; 2], c2: [f32; 2], p: [f32; 2]) -> &mut Self {
        self.commands.push(PathCmd::CubicTo(c1, c2, p));
        self
    }

    pub fn close(&mut self) -> &mut Self {
        self.commands.push(PathCmd::Close);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Append a closed ring. Rings with fewer than three points are ignored.
    pub fn add_ring(&mut self, points: &[[f32; 2]]) -> &mut Self {
        if points.len() < 3 {
            return self;
        }
        self.move_to(points[0]);
        for p in &points[1..] {
            self.line_to(*p);
        }
        self.close()
    }

    /// Append an open polyline. Fewer than two points are ignored.
    pub fn add_polyline(&mut self, points: &[[f32; 2]]) -> &mut Self {
        if points.len() < 2 {
            return self;
        }
        self.move_to(points[0]);
        for p in &points[1..] {
            self.line_to(*p);
        }
        self
    }

    pub fn polygon(points: &[[f32; 2]]) -> Self {
        let mut p = Path::new();
        p.add_ring(points);
        p
    }

    pub fn polyline(points: &[[f32; 2]]) -> Self {
        let mut p = Path::new();
        p.add_polyline(points);
        p
    }

    /// Circle from four cubic Béziers.
    pub fn circle(cx: f32, cy: f32, r: f32) -> Self {
        const K: f32 = 0.552_284_8;
        let k = K * r;
        let mut p = Path::new();
        p.move_to([cx + r, cy]);
        p.cubic_to([cx + r, cy + k], [cx + k, cy + r], [cx, cy + r]);
        p.cubic_to([cx - k, cy + r], [cx - r, cy + k], [cx - r, cy]);
        p.cubic_to([cx - r, cy - k], [cx - k, cy - r], [cx, cy - r]);
        p.cubic_to([cx + k, cy - r], [cx + r, cy - k], [cx + r, cy]);
        p.close();
        p
    }

    /// Bounding box of all control points as `[min_x, min_y, max_x, max_y]`.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let mut b: Option<[f32; 4]> = None;
        let mut add = |p: &[f32; 2]| {
            b = Some(match b {
                None => [p[0], p[1], p[0], p[1]],
                Some(c) => [
                    c[0].min(p[0]),
                    c[1].min(p[1]),
                    c[2].max(p[0]),
                    c[3].max(p[1]),
                ],
            });
        };
        for cmd in &self.commands {
            match cmd {
                PathCmd::MoveTo(p) | PathCmd::LineTo(p) => add(p),
                PathCmd::QuadTo(c, p) => {
                    add(c);
                    add(p);
                }
                PathCmd::CubicTo(c1, c2, p) => {
                    add(c1);
                    add(c2);
                    add(p);
                }
                PathCmd::Close => {}
            }
        }
        b
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextItem {
    pub text: String,
    /// Baseline origin.
    pub origin: [f32; 2],
    pub size: f32,
    pub paint: Paint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageItem {
    pub width: u32,
    pub height: u32,
    /// RGBA8, row-major, unpremultiplied.
    pub rgba: Arc<Vec<u8>>,
    /// Destination rectangle `[x, y, w, h]`.
    pub dest: [f32; 4],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_bounds() {
        let c = Path::circle(10.0, 10.0, 5.0);
        let b = c.bounds().unwrap();
        assert!((b[0] - 5.0).abs() < 1e-5 && (b[2] - 15.0).abs() < 1e-5);
        assert_eq!(c.commands.len(), 6);
    }

    #[test]
    fn leaf_count_recurses() {
        let mut inner = Group::named("inner");
        inner.push(Item::Path(PathItem {
            path: Path::polygon(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: None,
        }));
        let mut root = Group::default();
        root.push(Item::Group(inner));
        root.push(Item::Text(TextItem {
            text: "x".into(),
            origin: [0.0, 0.0],
            size: 12.0,
            paint: Color::BLACK.into(),
        }));
        assert_eq!(root.leaf_count(), 2);
    }
}
