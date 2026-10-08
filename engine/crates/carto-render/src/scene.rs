//! Project + database → display list for one viewport.
//!
//! M0 draws constant-styled geometries of every visible table-backed vector
//! layer. M1 adds rule filters, scale ranges, SQL-driven properties, bbox
//! pushdown, generalization, labels and raster layers.

use carto_core::display_list::{
    DisplayList, FeatureRef, FillRule, Group, Item, Paint, Path, PathItem, Stroke,
};
use carto_core::{Bbox, Color, Expr, Layer, LayerKind, Project, Symbol, SymbolLayer, VectorSource};
use carto_data::Database;
use geo_types::{Coord, Geometry, LineString, Point, Polygon};

use crate::RenderError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Visible extent in map CRS units; must already match the pixel aspect.
    pub extent: Bbox,
    pub width_px: u32,
    pub height_px: u32,
}

impl Viewport {
    /// Grow `extent` to the pixel aspect ratio and wrap it.
    pub fn fit(extent: Bbox, width_px: u32, height_px: u32) -> Self {
        let aspect = width_px.max(1) as f64 / height_px.max(1) as f64;
        Viewport {
            extent: extent.fit_aspect(aspect),
            width_px,
            height_px,
        }
    }

    /// Pixels per map unit.
    pub fn scale(&self) -> f64 {
        self.width_px as f64 / self.extent.width()
    }

    pub fn to_px(&self, x: f64, y: f64) -> [f32; 2] {
        let s = self.scale();
        [
            ((x - self.extent.min_x) * s) as f32,
            ((self.extent.max_y - y) * s) as f32,
        ]
    }

    /// The transform that moves a scene built for `self` to where the same map
    /// coordinates fall in `other`: `other.to_px(p) == self.to_px(p) * scale + translate`.
    pub fn transform_to(&self, other: &Viewport) -> ViewTransform {
        let s = other.scale();
        ViewTransform {
            scale: s / self.scale(),
            translate: [
                (self.extent.min_x - other.extent.min_x) * s,
                (other.extent.max_y - self.extent.max_y) * s,
            ],
        }
    }
}

/// A uniform scale followed by a translation in pixel space:
/// `p' = p * scale + translate`. Used to draw a scene built for one viewport
/// into another without rebuilding it, and to go from points to device pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewTransform {
    pub scale: f64,
    pub translate: [f64; 2],
}

impl ViewTransform {
    pub const IDENTITY: ViewTransform = ViewTransform {
        scale: 1.0,
        translate: [0.0, 0.0],
    };

    /// This transform followed by a uniform scale, e.g. points → pixels.
    pub fn then_scale(self, factor: f64) -> ViewTransform {
        ViewTransform {
            scale: self.scale * factor,
            translate: [self.translate[0] * factor, self.translate[1] * factor],
        }
    }

    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        [
            p[0] * self.scale + self.translate[0],
            p[1] * self.scale + self.translate[1],
        ]
    }
}

pub fn build_scene(
    db: &Database,
    project: &Project,
    vp: &Viewport,
) -> Result<DisplayList, RenderError> {
    let mut root = Group::named("map");
    for layer in &project.layers {
        if let Some(g) = build_layer(db, project, layer, vp)? {
            root.push(Item::Group(g));
        }
    }
    Ok(DisplayList { root })
}

fn build_layer(
    db: &Database,
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
) -> Result<Option<Group>, RenderError> {
    if !layer.visible {
        return Ok(None);
    }
    let mut group = Group {
        id: Some(layer.id.to_string()),
        name: Some(layer.name.clone()),
        opacity: layer.opacity,
        ..Default::default()
    };
    match &layer.kind {
        LayerKind::Group { children } => {
            for child in children {
                if let Some(g) = build_layer(db, project, child, vp)? {
                    group.push(Item::Group(g));
                }
            }
        }
        LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    crs,
                },
            style,
        } => {
            let Some(rule) = style.rules.first() else {
                return Ok(Some(group));
            };
            let rows = db.geometries_geojson(
                table,
                geometry_column,
                &crs.to_auth_string(),
                &project.crs.to_auth_string(),
            )?;
            let symbol = ResolvedSymbol::from(&rule.symbol);
            let mut skipped = 0usize;
            for (feature_id, geojson) in rows {
                // Features that do not survive projection (e.g. the poles in
                // Web Mercator) come back with non-finite coordinates; skip
                // them rather than failing the whole layer. M1 clips in
                // geographic space before projecting.
                let geom: Option<Geometry<f64>> =
                    serde_json::from_str::<geojson::Geometry>(&geojson)
                        .ok()
                        .and_then(|gj| gj.try_into().ok());
                let Some(geom) = geom else {
                    skipped += 1;
                    continue;
                };
                let fref = FeatureRef {
                    layer: layer.id,
                    feature_id,
                };
                push_geometry(&mut group, &geom, &symbol, vp, fref);
            }
            if skipped > 0 {
                eprintln!(
                    "layer “{}”: skipped {skipped} unprojectable feature(s)",
                    layer.name
                );
            }
        }
        // File-backed vectors (M1), rasters (M1) and terrain (M2) are not drawn yet.
        LayerKind::Vector { .. } | LayerKind::Raster { .. } | LayerKind::Terrain { .. } => {}
    }
    Ok(Some(group))
}

/// Constant parts of a symbol. SQL-valued properties fall back to defaults
/// until M1 evaluates them per feature.
struct ResolvedSymbol {
    fill: Option<Paint>,
    stroke: Option<Stroke>,
    marker: Option<(f32, Paint, Option<Stroke>)>,
}

fn color_of(e: &Expr<Color>, fallback: Color) -> Color {
    e.constant().copied().unwrap_or(fallback)
}

fn number_of(e: &Expr<f64>, fallback: f64) -> f64 {
    e.constant().copied().unwrap_or(fallback)
}

fn stroke_of(s: &carto_core::StrokeSymbol) -> Stroke {
    let mut stroke = Stroke::new(
        color_of(&s.color, Color::BLACK),
        number_of(&s.width, 1.0) as f32,
    );
    stroke.dash = s
        .dash
        .as_ref()
        .map(|d| d.iter().map(|v| *v as f32).collect());
    stroke
}

impl From<&Symbol> for ResolvedSymbol {
    fn from(symbol: &Symbol) -> Self {
        let mut r = ResolvedSymbol {
            fill: None,
            stroke: None,
            marker: None,
        };
        for layer in &symbol.layers {
            match layer {
                SymbolLayer::Fill(f) => {
                    r.fill = Some(Paint {
                        color: color_of(&f.color, Color::rgb(200, 200, 200)),
                    })
                }
                SymbolLayer::Stroke(s) => r.stroke = Some(stroke_of(s)),
                SymbolLayer::Marker(m) => {
                    r.marker = Some((
                        number_of(&m.size, 6.0) as f32,
                        Paint {
                            color: color_of(&m.fill, Color::BLACK),
                        },
                        m.stroke.as_ref().map(stroke_of),
                    ))
                }
            }
        }
        r
    }
}

fn push_geometry(
    group: &mut Group,
    geom: &Geometry<f64>,
    symbol: &ResolvedSymbol,
    vp: &Viewport,
    fref: FeatureRef,
) {
    match geom {
        Geometry::Point(p) => push_point(group, p, symbol, vp, fref),
        Geometry::MultiPoint(mp) => {
            mp.0.iter()
                .for_each(|p| push_point(group, p, symbol, vp, fref))
        }
        Geometry::LineString(ls) => push_lines(group, std::slice::from_ref(ls), symbol, vp, fref),
        Geometry::MultiLineString(mls) => push_lines(group, &mls.0, symbol, vp, fref),
        Geometry::Polygon(poly) => {
            push_polygons(group, std::slice::from_ref(poly), symbol, vp, fref)
        }
        Geometry::MultiPolygon(mp) => push_polygons(group, &mp.0, symbol, vp, fref),
        Geometry::GeometryCollection(gc) => {
            gc.0.iter()
                .for_each(|g| push_geometry(group, g, symbol, vp, fref))
        }
        Geometry::Line(l) => {
            let ls = LineString::from(vec![l.start, l.end]);
            push_lines(group, std::slice::from_ref(&ls), symbol, vp, fref)
        }
        Geometry::Rect(r) => {
            let poly = r.to_polygon();
            push_polygons(group, std::slice::from_ref(&poly), symbol, vp, fref)
        }
        Geometry::Triangle(t) => {
            let poly = t.to_polygon();
            push_polygons(group, std::slice::from_ref(&poly), symbol, vp, fref)
        }
    }
}

fn ring_px(coords: &[Coord<f64>], vp: &Viewport) -> Vec<[f32; 2]> {
    coords
        .iter()
        .filter(|c| c.x.is_finite() && c.y.is_finite())
        .map(|c| vp.to_px(c.x, c.y))
        .collect()
}

fn push_polygons(
    group: &mut Group,
    polys: &[Polygon<f64>],
    symbol: &ResolvedSymbol,
    vp: &Viewport,
    fref: FeatureRef,
) {
    if symbol.fill.is_none() && symbol.stroke.is_none() {
        return;
    }
    let mut path = Path {
        fill_rule: FillRule::EvenOdd,
        ..Default::default()
    };
    for poly in polys {
        path.add_ring(&ring_px(&poly.exterior().0, vp));
        for hole in poly.interiors() {
            path.add_ring(&ring_px(&hole.0, vp));
        }
    }
    if !path.is_empty() {
        group.push(Item::Path(PathItem {
            path,
            fill: symbol.fill.clone(),
            stroke: symbol.stroke.clone(),
            feature: Some(fref),
        }));
    }
}

fn push_lines(
    group: &mut Group,
    lines: &[LineString<f64>],
    symbol: &ResolvedSymbol,
    vp: &Viewport,
    fref: FeatureRef,
) {
    let Some(stroke) = &symbol.stroke else { return };
    let mut path = Path::new();
    for line in lines {
        path.add_polyline(&ring_px(&line.0, vp));
    }
    if !path.is_empty() {
        group.push(Item::Path(PathItem {
            path,
            fill: None,
            stroke: Some(stroke.clone()),
            feature: Some(fref),
        }));
    }
}

fn push_point(
    group: &mut Group,
    p: &Point<f64>,
    symbol: &ResolvedSymbol,
    vp: &Viewport,
    fref: FeatureRef,
) {
    let Some((size, fill, stroke)) = &symbol.marker else {
        return;
    };
    let [x, y] = vp.to_px(p.x(), p.y());
    group.push(Item::Path(PathItem {
        path: Path::circle(x, y, size / 2.0),
        fill: Some(fill.clone()),
        stroke: stroke.clone(),
        feature: Some(fref),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_maps_corners() {
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 100.0, 50.0), 200, 100);
        assert_eq!(vp.to_px(0.0, 50.0), [0.0, 0.0]);
        assert_eq!(vp.to_px(100.0, 0.0), [200.0, 100.0]);
        assert_eq!(vp.scale(), 2.0);
    }

    #[test]
    fn viewport_fit_pads_narrow_extent() {
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 10.0, 10.0), 200, 100);
        assert_eq!(vp.extent.width(), 20.0);
        assert_eq!(vp.extent.center(), [5.0, 5.0]);
    }

    #[test]
    fn transform_to_maps_a_built_scene_into_a_panned_and_zoomed_view() {
        let built = Viewport::fit(Bbox::new(0.0, 0.0, 100.0, 50.0), 200, 100);
        // Pan right/down and zoom in 2.5× around another point.
        let live = Viewport::fit(Bbox::new(30.0, 5.0, 70.0, 25.0), 200, 100);
        let t = built.transform_to(&live);
        assert!((t.scale - 2.5).abs() < 1e-12);
        for (x, y) in [(0.0, 0.0), (30.0, 25.0), (70.0, 5.0), (55.5, 12.25)] {
            let [bx, by] = built.to_px(x, y);
            let [lx, ly] = live.to_px(x, y);
            let [tx, ty] = t.apply([bx as f64, by as f64]);
            assert!((tx - lx as f64).abs() < 1e-3, "x of ({x}, {y})");
            assert!((ty - ly as f64).abs() < 1e-3, "y of ({x}, {y})");
        }
        assert_eq!(built.transform_to(&built), ViewTransform::IDENTITY);
    }

    #[test]
    fn then_scale_goes_from_points_to_pixels() {
        let t = ViewTransform {
            scale: 1.5,
            translate: [10.0, -4.0],
        }
        .then_scale(2.0);
        assert_eq!(t.apply([2.0, 3.0]), [26.0, 1.0]);
    }
}
