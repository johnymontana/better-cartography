//! Project + database → display list for one viewport.
//!
//! Every visible table-backed vector layer is drawn with its first rule. The
//! rule is compiled to one DuckDB query (`carto_data::style_query`) that
//! applies its filter and evaluates every SQL-valued property per feature;
//! a style whose SQL DuckDB rejects is drawn with defaults and reported in
//! [`DisplayList::warnings`] rather than failing the render. M1 adds
//! multiple rules and scale ranges, bbox pushdown, generalization, labels and
//! raster layers.

use std::borrow::Cow;

use carto_core::display_list::{
    DisplayList, FeatureRef, FillRule, Group, Item, Paint, Path, PathItem, Stroke,
};
use carto_core::{
    Bbox, Color, Expr, Layer, LayerKind, Project, Rule, StrokeSymbol, Symbol, SymbolLayer,
    VectorSource,
};
use carto_data::style_query::{self, Property, RenderParams, Slot, SlotValue, StyledRow};
use carto_data::{DataError, Database, TableSource};
use geo_types::{Coord, Geometry, LineString, Point, Polygon};

use crate::RenderError;

/// Metres per point (1/72 in): scenes are laid out in points, one per
/// viewport pixel.
const METRES_PER_POINT: f64 = 0.0254 / 72.0;

/// Metres per degree of longitude at the equator, for geographic map CRSs.
const METRES_PER_DEGREE: f64 = 111_320.0;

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

    /// The map scale denominator at the output size (the `N` of 1 : `N`),
    /// which style expressions read as `scale_denominator`: ground distance
    /// over distance on paper, with one viewport pixel being one point
    /// (1/72 in, the unit of every style length). Map units are taken as
    /// metres, or as degrees at the equator when `geographic`.
    pub fn scale_denominator(&self, geographic: bool) -> f64 {
        let units_per_point = self.extent.width() / self.width_px.max(1) as f64;
        let metres = if geographic {
            units_per_point * METRES_PER_DEGREE
        } else {
            units_per_point
        };
        metres / METRES_PER_POINT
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

/// Build the display list of `project` for `vp`: one style-compiled query per
/// visible vector layer. Problems that do not stop the build, such as style
/// SQL that DuckDB rejects, are collected in [`DisplayList::warnings`].
pub fn build_scene(
    db: &Database,
    project: &Project,
    vp: &Viewport,
) -> Result<DisplayList, RenderError> {
    let mut root = Group::named("map");
    let mut warnings = Vec::new();
    for layer in &project.layers {
        if let Some(g) = build_layer(db, project, layer, vp, &mut warnings)? {
            root.push(Item::Group(g));
        }
    }
    Ok(DisplayList { root, warnings })
}

fn build_layer(
    db: &Database,
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
    warnings: &mut Vec<String>,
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
                if let Some(g) = build_layer(db, project, child, vp, warnings)? {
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
            let source_crs = crs.to_auth_string();
            let target_crs = project.crs.to_auth_string();
            let source = TableSource {
                table,
                geometry_column,
                crs: &source_crs,
            };
            let params = RenderParams {
                target_crs: &target_crs,
                scale_denominator: vp.scale_denominator(carto_data::is_geographic(&target_crs)),
                view_bbox: vp.extent,
            };
            let (rows, slots) = query_rule(db, &layer.name, rule, &source, &params, warnings)?;
            let mut template = SymbolTemplate::new(&rule.symbol, &slots);
            let mut skipped = 0usize;
            for row in &rows {
                // Features that do not survive projection (e.g. the poles in
                // Web Mercator) come back with non-finite coordinates; skip
                // them rather than failing the whole layer. M1 clips in
                // geographic space before projecting.
                let geom: Option<Geometry<f64>> =
                    serde_json::from_str::<geojson::Geometry>(&row.geojson)
                        .ok()
                        .and_then(|gj| gj.try_into().ok());
                let Some(geom) = geom else {
                    skipped += 1;
                    continue;
                };
                let fref = FeatureRef {
                    layer: layer.id,
                    feature_id: row.feature_id,
                };
                let symbol = template.resolve(&row.values);
                push_geometry(&mut group, &geom, &symbol, vp, fref);
            }
            template.report(&layer.name, warnings);
            if skipped > 0 {
                warnings.push(format!(
                    "layer “{}”: skipped {skipped} unprojectable feature(s)",
                    layer.name
                ));
            }
        }
        // File-backed vectors (M1), rasters (M1) and terrain (M2) are not drawn yet.
        LayerKind::Vector { .. } | LayerKind::Raster { .. } | LayerKind::Terrain { .. } => {}
    }
    Ok(Some(group))
}

/// Run `rule`'s compiled query: the features to draw and the slots their
/// values belong to.
///
/// SQL that DuckDB rejects does not fail the render. A failed query is
/// first run once more: the failure may not be the style's but a statement
/// that failed earlier on the connection, outside [`Database`]'s methods
/// (which recover after their own failures), and left it failing its next
/// statement (#95); the failed query recovered it. If it fails again, the
/// query is retried without the SQL properties, which then take their
/// defaults, and if that fails too, without the filter: when only the filter
/// was at fault the rule draws nothing. Each case adds one warning. When
/// even the bare geometry query fails the problem is not the style (a
/// missing table, a CRS DuckDB cannot use) and the error is returned.
fn query_rule(
    db: &Database,
    layer_name: &str,
    rule: &Rule,
    source: &TableSource,
    params: &RenderParams,
    warnings: &mut Vec<String>,
) -> Result<(Vec<StyledRow>, Vec<Slot>), RenderError> {
    let compiled = style_query::compile(rule, source, params);
    let result = match db.query_styled(&compiled) {
        Err(DataError::Db(_)) => db.query_styled(&compiled),
        other => other,
    };
    let mut error = match result {
        Ok(rows) => return Ok((rows, compiled.slots)),
        Err(DataError::Db(e)) => e,
        Err(e) => return Err(e.into()),
    };
    let constant = Rule {
        symbol: Symbol::default(),
        ..rule.clone()
    };
    if !compiled.slots.is_empty() {
        match db.query_styled(&style_query::compile(&constant, source, params)) {
            Ok(rows) => {
                let mut properties: Vec<&str> = Vec::new();
                for slot in &compiled.slots {
                    if !properties.contains(&slot.property.label()) {
                        properties.push(slot.property.label());
                    }
                }
                warnings.push(format!(
                    "layer “{layer_name}”: the SQL of rule “{}” failed, so it is drawn with the \
                     default {}: {error}",
                    rule.name,
                    properties.join(", ")
                ));
                return Ok((rows, Vec::new()));
            }
            Err(DataError::Db(e)) => error = e,
            Err(e) => return Err(e.into()),
        }
    }
    if rule.filter.is_none() {
        return Err(DataError::Db(error).into());
    }
    let bare = Rule {
        filter: None,
        ..constant
    };
    db.query_styled(&style_query::compile(&bare, source, params))?;
    warnings.push(format!(
        "layer “{layer_name}”: the filter of rule “{}” failed, so the rule draws nothing: {error}",
        rule.name
    ));
    Ok((Vec::new(), Vec::new()))
}

/// What one feature is drawn with: the last fill, stroke and marker layer of
/// its rule's symbol, with every property resolved to a value.
#[derive(Debug, Clone, PartialEq)]
struct ResolvedSymbol {
    fill: Option<Paint>,
    stroke: Option<Stroke>,
    marker: Option<Marker>,
}

#[derive(Debug, Clone, PartialEq)]
struct Marker {
    /// Diameter in points.
    size: f32,
    fill: Paint,
    stroke: Option<Stroke>,
}

/// Values for SQL properties that give nothing usable for a feature.
const DEFAULT_FILL: Color = Color::rgb(200, 200, 200);
const DEFAULT_STROKE: Color = Color::BLACK;
const DEFAULT_STROKE_WIDTH: f64 = 1.0;
const DEFAULT_MARKER_SIZE: f64 = 6.0;
const DEFAULT_MARKER_FILL: Color = Color::BLACK;

fn color_of(e: &Expr<Color>, fallback: Color) -> Color {
    e.constant().copied().unwrap_or(fallback)
}

fn number_of(e: &Expr<f64>, fallback: f64) -> f64 {
    e.constant().copied().unwrap_or(fallback)
}

fn stroke_of(s: &StrokeSymbol) -> Stroke {
    let mut stroke = Stroke::new(
        color_of(&s.color, DEFAULT_STROKE),
        number_of(&s.width, DEFAULT_STROKE_WIDTH) as f32,
    );
    stroke.dash = s
        .dash
        .as_ref()
        .map(|d| d.iter().map(|v| *v as f32).collect());
    stroke
}

impl ResolvedSymbol {
    /// The constants of `symbol`, with SQL properties at their defaults.
    fn constants(symbol: &Symbol) -> Self {
        let mut r = ResolvedSymbol {
            fill: None,
            stroke: None,
            marker: None,
        };
        for layer in &symbol.layers {
            match layer {
                SymbolLayer::Fill(f) => {
                    r.fill = Some(Paint {
                        color: color_of(&f.color, DEFAULT_FILL),
                    })
                }
                SymbolLayer::Stroke(s) => r.stroke = Some(stroke_of(s)),
                SymbolLayer::Marker(m) => {
                    r.marker = Some(Marker {
                        size: number_of(&m.size, DEFAULT_MARKER_SIZE) as f32,
                        fill: Paint {
                            color: color_of(&m.fill, DEFAULT_MARKER_FILL),
                        },
                        stroke: m.stroke.as_ref().map(stroke_of),
                    })
                }
            }
        }
        r
    }

    /// Set one property to a value read from SQL.
    fn set(&mut self, property: Property, value: Value) {
        fn marker_stroke(m: &mut Marker) -> Option<&mut Stroke> {
            m.stroke.as_mut()
        }
        match (property, value) {
            (Property::FillColor, Value::Color(c)) => {
                if let Some(f) = &mut self.fill {
                    f.color = c;
                }
            }
            (Property::StrokeColor, Value::Color(c)) => {
                if let Some(s) = &mut self.stroke {
                    s.paint.color = c;
                }
            }
            (Property::StrokeWidth, Value::Length(w)) => {
                if let Some(s) = &mut self.stroke {
                    s.width = w;
                }
            }
            (Property::MarkerSize, Value::Length(size)) => {
                if let Some(m) = &mut self.marker {
                    m.size = size;
                }
            }
            (Property::MarkerFill, Value::Color(c)) => {
                if let Some(m) = &mut self.marker {
                    m.fill.color = c;
                }
            }
            (Property::MarkerStrokeColor, Value::Color(c)) => {
                if let Some(s) = self.marker.as_mut().and_then(marker_stroke) {
                    s.paint.color = c;
                }
            }
            (Property::MarkerStrokeWidth, Value::Length(w)) => {
                if let Some(s) = self.marker.as_mut().and_then(marker_stroke) {
                    s.width = w;
                }
            }
            _ => {}
        }
    }
}

/// A usable property value.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Color(Color),
    /// Points: finite and non-negative.
    Length(f32),
}

impl Value {
    /// `value` as a value of `property`'s kind, if it is a usable one: a
    /// colour `Color::from_hex` accepts, or a finite, non-negative length.
    fn parse(property: Property, value: Option<&SlotValue>) -> Option<Value> {
        match (property.is_color(), value?) {
            (true, SlotValue::Text(s)) => Color::from_hex(s).ok().map(Value::Color),
            (false, SlotValue::Number(n)) if n.is_finite() && *n >= 0.0 => {
                Some(Value::Length(*n as f32))
            }
            _ => None,
        }
    }
}

/// A rule's symbol prepared for per-feature resolution: its constants are
/// resolved once, and each [`Slot`] whose symbol layer is the one drawn is
/// applied on top from the feature's values. Unusable values (`NULL`, a
/// malformed colour, a negative width) keep the default and are counted for
/// [`report`](Self::report).
struct SymbolTemplate<'a> {
    slots: &'a [Slot],
    base: ResolvedSymbol,
    /// Per slot: whether its symbol layer is the one drawn (the last of its
    /// kind; [`ResolvedSymbol`] holds one fill, stroke and marker).
    active: Vec<bool>,
    /// Per slot: features with an unusable value, and the first such value.
    invalid: Vec<(usize, String)>,
    resolved: usize,
}

impl<'a> SymbolTemplate<'a> {
    fn new(symbol: &Symbol, slots: &'a [Slot]) -> Self {
        let last = |kind: fn(&SymbolLayer) -> bool| symbol.layers.iter().rposition(kind);
        let fill = last(|l| matches!(l, SymbolLayer::Fill(_)));
        let stroke = last(|l| matches!(l, SymbolLayer::Stroke(_)));
        let marker = last(|l| matches!(l, SymbolLayer::Marker(_)));
        let active = slots
            .iter()
            .map(|slot| {
                let drawn = match slot.property {
                    Property::FillColor => fill,
                    Property::StrokeColor | Property::StrokeWidth => stroke,
                    Property::MarkerSize
                    | Property::MarkerFill
                    | Property::MarkerStrokeColor
                    | Property::MarkerStrokeWidth => marker,
                };
                drawn == Some(slot.layer)
            })
            .collect();
        SymbolTemplate {
            slots,
            base: ResolvedSymbol::constants(symbol),
            active,
            invalid: vec![(0, String::new()); slots.len()],
            resolved: 0,
        }
    }

    /// The symbol for one feature, from its row's values (one per slot).
    /// Borrowed when no slot applies, so constant styles cost no copy.
    fn resolve(&mut self, values: &[Option<SlotValue>]) -> Cow<'_, ResolvedSymbol> {
        self.resolved += 1;
        if !self.active.contains(&true) {
            return Cow::Borrowed(&self.base);
        }
        let mut symbol = self.base.clone();
        for (i, slot) in self.slots.iter().enumerate() {
            if !self.active[i] {
                continue;
            }
            let value = values.get(i).and_then(Option::as_ref);
            match Value::parse(slot.property, value) {
                Some(v) => symbol.set(slot.property, v),
                None => {
                    let (count, example) = &mut self.invalid[i];
                    if *count == 0 {
                        *example = match value {
                            None => "NULL".to_string(),
                            Some(SlotValue::Text(s)) => format!("“{s}”"),
                            Some(SlotValue::Number(n)) => n.to_string(),
                        };
                    }
                    *count += 1;
                }
            }
        }
        Cow::Owned(symbol)
    }

    /// One warning per property that had unusable values.
    fn report(&self, layer_name: &str, warnings: &mut Vec<String>) {
        for (slot, (count, example)) in self.slots.iter().zip(&self.invalid) {
            if *count > 0 {
                warnings.push(format!(
                    "layer “{layer_name}”: {count} of {} features got no usable {} from `{}` \
                     (e.g. {example}) and use the default",
                    self.resolved,
                    slot.property.label(),
                    slot.sql.trim(),
                ));
            }
        }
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
    let Some(marker) = &symbol.marker else {
        return;
    };
    let [x, y] = vp.to_px(p.x(), p.y());
    group.push(Item::Path(PathItem {
        path: Path::circle(x, y, marker.size / 2.0),
        fill: Some(marker.fill.clone()),
        stroke: marker.stroke.clone(),
        feature: Some(fref),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{FillSymbol, MarkerShape, MarkerSymbol};

    fn sql<T>(s: &str) -> Expr<T> {
        Expr::Sql { sql: s.into() }
    }

    fn slot(layer: usize, property: Property) -> Slot {
        Slot {
            layer,
            property,
            sql: "x".into(),
        }
    }

    fn text(s: &str) -> Option<SlotValue> {
        Some(SlotValue::Text(s.into()))
    }

    const RED: Color = Color::rgb(255, 0, 0);

    #[test]
    fn templates_apply_slot_values_over_constants() {
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol { color: sql("ramp") }),
                SymbolLayer::Stroke(StrokeSymbol {
                    color: RED.into(),
                    width: sql("w"),
                    dash: Some(vec![2.0, 1.0]),
                }),
            ],
        };
        let slots = [slot(0, Property::FillColor), slot(1, Property::StrokeWidth)];
        let mut template = SymbolTemplate::new(&symbol, &slots);

        let a = template
            .resolve(&[text("#21908c"), Some(SlotValue::Number(2.5))])
            .into_owned();
        assert_eq!(a.fill, Some(Paint::from(Color::rgb(0x21, 0x90, 0x8c))));
        let stroke = a.stroke.unwrap();
        assert_eq!((stroke.paint.color, stroke.width), (RED, 2.5));
        assert_eq!(stroke.dash, Some(vec![2.0, 1.0]), "constants are kept");

        // Unusable values keep the defaults and are reported once per property.
        let b = template
            .resolve(&[None, Some(SlotValue::Number(-1.0))])
            .into_owned();
        assert_eq!(b.fill, Some(Paint::from(DEFAULT_FILL)));
        assert_eq!(b.stroke.unwrap().width, DEFAULT_STROKE_WIDTH as f32);
        let c = template
            .resolve(&[text("teal"), Some(SlotValue::Number(f64::NAN))])
            .into_owned();
        assert_eq!(c.fill, Some(Paint::from(DEFAULT_FILL)));
        template.resolve(&[text("#fff"), Some(SlotValue::Number(0.0))]);
        // Table data, not just style JSON: a multibyte character where a
        // byte-wise parser would split it is unusable, not a panic.
        let d = template
            .resolve(&[text("#aéaaa"), Some(SlotValue::Number(1.0))])
            .into_owned();
        assert_eq!(d.fill, Some(Paint::from(DEFAULT_FILL)));

        let mut warnings = Vec::new();
        template.report("Countries", &mut warnings);
        assert_eq!(
            warnings,
            [
                "layer “Countries”: 3 of 5 features got no usable fill color from `x` \
                 (e.g. NULL) and use the default",
                "layer “Countries”: 2 of 5 features got no usable stroke width from `x` \
                 (e.g. -1) and use the default",
            ]
        );
    }

    #[test]
    fn templates_without_slots_are_the_constants() {
        let symbol = carto_core::VectorStyle::default_point().rules[0]
            .symbol
            .clone();
        let mut template = SymbolTemplate::new(&symbol, &[]);
        assert!(
            matches!(template.resolve(&[]), Cow::Borrowed(_)),
            "constant styles are not copied per feature"
        );
        let r = template.resolve(&[]).into_owned();
        let marker = r.marker.unwrap();
        assert_eq!(marker.size, 6.0);
        assert_eq!(marker.fill.color, Color::rgb(0xe5, 0x39, 0x35));
        let mut warnings = Vec::new();
        template.report("Places", &mut warnings);
        assert!(warnings.is_empty());
    }

    #[test]
    fn only_the_drawn_layer_of_each_kind_takes_slot_values() {
        // Two fills: the second is drawn; a value for the first is ignored.
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol { color: sql("a") }),
                SymbolLayer::Fill(FillSymbol { color: RED.into() }),
                SymbolLayer::Marker(MarkerSymbol {
                    shape: MarkerShape::Circle,
                    size: sql("s"),
                    fill: Color::WHITE.into(),
                    stroke: Some(StrokeSymbol {
                        color: sql("c"),
                        width: 2.0.into(),
                        dash: None,
                    }),
                }),
            ],
        };
        let slots = [
            slot(0, Property::FillColor),
            slot(2, Property::MarkerSize),
            slot(2, Property::MarkerStrokeColor),
        ];
        let mut template = SymbolTemplate::new(&symbol, &slots);
        let r = template
            .resolve(&[
                text("#000000"),
                Some(SlotValue::Number(9.0)),
                text("#00ff00"),
            ])
            .into_owned();
        assert_eq!(r.fill, Some(Paint::from(RED)));
        let marker = r.marker.unwrap();
        assert_eq!(marker.size, 9.0);
        assert_eq!(marker.stroke.unwrap().paint.color, Color::rgb(0, 255, 0));
    }

    #[test]
    fn scale_denominator_is_ground_over_paper() {
        // 1 000 km across 1 000 points (0.3528 m of paper).
        let vp = Viewport::fit(Bbox::new(0.0, 0.0, 1_000_000.0, 500_000.0), 1000, 500);
        let expected = 1_000_000.0 / (1000.0 * 0.0254 / 72.0);
        assert!((vp.scale_denominator(false) - expected).abs() < 1e-6);
        // 10° of longitude at the equator, in degrees.
        let geo = Viewport::fit(Bbox::new(0.0, 0.0, 10.0, 5.0), 1000, 500);
        let expected = 10.0 * 111_320.0 / (1000.0 * 0.0254 / 72.0);
        assert!((geo.scale_denominator(true) - expected).abs() < 1e-6);
    }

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
