//! Legend samples (#856): a rule's symbol drawn on a small synthetic
//! feature by the scene's own symbol drawer, so a legend swatch is the map's
//! symbol and nothing else draws symbols.
//!
//! A layer stores no geometry type, so the feature is chosen from the
//! symbol stack ([`shape_of`]): a fill, hatch or pattern draws on a `w` ×
//! `h` patch, a stroke alone along a horizontal line at mid-height, and a
//! marker alone at the centre. The symbol is its constants
//! (`ResolvedSymbol::constants`): a property given by SQL takes the
//! scene's default for a feature whose value is unusable, since a sample
//! is no feature and DuckDB is the only expression language. A fill whose
//! colour is a named ramp (`color_ramp('<name>', …)`) is drawn with the
//! ramp as a left-to-right gradient instead ([`sample_items`]'s `ramp`),
//! and a marker's ramp as a bar of it ([`ramp_bar`]).
//!
//! The sample is drawn in a viewport one point a pixel whose `(0, 0)` is
//! the sample box's top-left corner, so its items are in the box's own
//! points, y down, as the legend places them. Its path items carry no
//! feature: a sample is not a feature of its layer.

use carto_core::display_list::{Gradient, GradientStop, Group, Item, Paint};
use carto_core::{Assets, Bbox, Color, LayerId, Symbol, SymbolLayer};
use geo_types::{Coord, Geometry, LineString, Point, Polygon};

use super::{FeatureRef, ResolvedLayer, ResolvedSymbol, Viewport, push_geometry};

/// The synthetic feature a sample is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SampleShape {
    /// A `w` × `h` polygon: the symbol has a fill, hatch or pattern.
    Patch,
    /// A horizontal line at mid-height: the symbol strokes and has no fill.
    Line,
    /// A point at the centre: the symbol only has markers.
    Point,
}

/// The feature `symbol` is sampled on; `None` when it draws nothing but
/// labels (or nothing at all).
pub(crate) fn shape_of(symbol: &Symbol) -> Option<SampleShape> {
    let has = |f: fn(&SymbolLayer) -> bool| symbol.layers.iter().any(f);
    if has(|l| {
        matches!(
            l,
            SymbolLayer::Fill(_) | SymbolLayer::Hatch(_) | SymbolLayer::Pattern(_)
        )
    }) {
        Some(SampleShape::Patch)
    } else if has(|l| matches!(l, SymbolLayer::Stroke(_))) {
        Some(SampleShape::Line)
    } else if has(|l| matches!(l, SymbolLayer::Marker(_) | SymbolLayer::SvgMarker(_))) {
        Some(SampleShape::Point)
    } else {
        None
    }
}

/// The ramp name a `color_ramp('<name>', …)` SQL colour names: the first
/// argument when it is a quoted literal, the expression being that one call
/// (whitespace and case aside). `None` for any other SQL.
pub(crate) fn ramp_name(sql: &str) -> Option<&str> {
    let s = sql.trim();
    let head = s.get(..11)?;
    if !head.eq_ignore_ascii_case("color_ramp(") || !s.ends_with(')') {
        return None;
    }
    let rest = s[11..].trim_start();
    let rest = rest.strip_prefix('\'')?;
    let end = rest.find('\'')?;
    let name = &rest[..end];
    let after = rest[end + 1..].trim_start();
    (!name.is_empty() && (after.starts_with(',') || after.starts_with(')'))).then_some(name)
}

/// `colors` spread evenly from offset 0 to 1.
pub(crate) fn even_stops(colors: &[Color]) -> Vec<GradientStop> {
    let last = colors.len().saturating_sub(1).max(1) as f32;
    colors
        .iter()
        .enumerate()
        .map(|(i, c)| GradientStop {
            offset: i as f32 / last,
            color: *c,
        })
        .collect()
}

/// A left-to-right gradient paint of `stops`, its solid fallback the
/// middle stop's colour.
fn ramp_paint(stops: &[GradientStop]) -> Paint {
    let color = stops.get(stops.len() / 2).map_or(Color::BLACK, |s| s.color);
    Paint {
        gradient: Some(Box::new(Gradient::linear_at_angle(0.0, stops.to_vec()))),
        ..Paint::from(color)
    }
}

/// The viewport whose `(0, 0)` pixel is map `(0, ceil(h))`: one point a
/// pixel, y down, over the whole points that hold `w` × `h`.
fn box_viewport(w: f64, h: f64) -> (Viewport, f64) {
    let (vw, vh) = (w.ceil().max(1.0), h.ceil().max(1.0));
    (
        Viewport {
            extent: Bbox::new(0.0, 0.0, vw, vh),
            width_px: vw as u32,
            height_px: vh as u32,
        },
        vh,
    )
}

/// The synthetic feature of `shape` for a `w` × `h` box in a viewport
/// whose top is map `top` (y up there).
fn feature(shape: SampleShape, w: f64, h: f64, top: f64) -> Geometry<f64> {
    let y = |down: f64| top - down;
    match shape {
        SampleShape::Patch => Geometry::Polygon(Polygon::new(
            LineString::from(vec![
                Coord { x: 0.0, y: y(0.0) },
                Coord { x: w, y: y(0.0) },
                Coord { x: w, y: y(h) },
                Coord { x: 0.0, y: y(h) },
                Coord { x: 0.0, y: y(0.0) },
            ]),
            Vec::new(),
        )),
        SampleShape::Line => Geometry::LineString(LineString::from(vec![
            Coord {
                x: 0.0,
                y: y(h / 2.0),
            },
            Coord {
                x: w,
                y: y(h / 2.0),
            },
        ])),
        SampleShape::Point => Geometry::Point(Point::new(w / 2.0, y(h / 2.0))),
    }
}

/// `items` without feature references, a sample being no feature.
fn without_features(items: &mut [Item]) {
    for item in items {
        match item {
            Item::Path(p) => p.feature = None,
            Item::Group(g) => without_features(&mut g.items),
            _ => {}
        }
    }
}

/// Draw `layers` on `shape` in a `w` × `h` box.
fn draw(layers: &[ResolvedLayer], shape: SampleShape, w: f64, h: f64, layer: LayerId) -> Group {
    let (vp, top) = box_viewport(w, h);
    let mut group = Group::default();
    let fref = FeatureRef {
        layer,
        feature_id: 0,
    };
    push_geometry(&mut group, &feature(shape, w, h, top), layers, &vp, fref);
    without_features(&mut group.items);
    group
}

/// The sample of `symbol` (layer `layer`'s rule) in a `w` × `h` box at the
/// box's own `(0, 0)`, its SVG markers' and patterns' files from `assets`:
/// every symbol layer but labels, bottom first, as the map draws a feature.
/// With `ramp`, each fill whose colour is a `color_ramp(…)` call is
/// filled with those stops left to right. Empty when the symbol draws
/// nothing but labels.
pub(crate) fn sample_items(
    symbol: &Symbol,
    assets: &Assets,
    w: f64,
    h: f64,
    layer: LayerId,
    ramp: Option<&[GradientStop]>,
) -> Group {
    let Some(shape) = shape_of(symbol) else {
        return Group::default();
    };
    let mut resolved = ResolvedSymbol::constants(symbol, assets);
    if let Some(stops) = ramp {
        for (given, drawn) in symbol.layers.iter().zip(&mut resolved.layers) {
            if let (SymbolLayer::Fill(f), ResolvedLayer::Fill(paint)) = (given, drawn)
                && f.color.sql().and_then(ramp_name).is_some()
            {
                *paint = ramp_paint(stops);
            }
        }
    }
    draw(&resolved.layers, shape, w, h, layer)
}

/// A `w` × `h` bar filled with `stops` left to right: a continuous ramp's
/// sample (a raster's, or a marker coloured by a ramp), drawn as a fill on
/// the patch.
pub(crate) fn ramp_bar(stops: &[GradientStop], w: f64, h: f64, layer: LayerId) -> Group {
    let layers = [ResolvedLayer::Fill(ramp_paint(stops))];
    draw(&layers, SampleShape::Patch, w, h, layer)
}

#[cfg(test)]
mod tests {
    use carto_core::display_list::{GradientKind, PathItem};
    use carto_core::{
        Expr, FillSymbol, MarkerShape, MarkerSymbol, StrokeSymbol, Symbol, SymbolLayer,
    };

    use super::*;

    fn paths(g: &Group) -> Vec<&PathItem> {
        let mut out = Vec::new();
        for item in &g.items {
            match item {
                Item::Path(p) => out.push(p),
                Item::Group(child) => out.extend(paths(child)),
                _ => {}
            }
        }
        out
    }

    fn symbol(layers: Vec<SymbolLayer>) -> Symbol {
        Symbol { layers }
    }

    fn stroke(color: Color, width: f64) -> SymbolLayer {
        SymbolLayer::Stroke(StrokeSymbol {
            color: color.into(),
            width: width.into(),
            ..StrokeSymbol::default()
        })
    }

    #[test]
    fn studio_sample_keeps_widely_offset_passes_visible() {
        let outer = SymbolLayer::Stroke(StrokeSymbol {
            offset: 25.0.into(),
            width: 2.0.into(),
            color: Color::rgb(240, 0, 0).into(),
            ..StrokeSymbol::default()
        });
        let pair = symbol(vec![outer, stroke(Color::rgb(0, 0, 240), 2.)]);
        let bytes = crate::scene::symbol_sample_png(LayerId::new(), &pair, &Assets::default())
            .unwrap()
            .unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgba).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        let rows = |channel: usize| {
            rgba.chunks_exact(416 * 4)
                .enumerate()
                .filter(|(_, row)| row.chunks_exact(4).any(|p| p[channel] > 150 && p[3] > 80))
                .map(|(y, _)| y)
                .collect::<Vec<_>>()
        };
        let red = rows(0);
        let blue = rows(2);
        assert!(!red.is_empty() && !blue.is_empty());
        assert!(red.iter().chain(&blue).all(|y| (1..63).contains(y)));
        assert!(red[0].abs_diff(blue[0]) > 10);
    }

    #[test]
    fn ramp_calls_name_their_ramp_and_nothing_else_does() {
        assert_eq!(
            ramp_name("color_ramp('viridis', pop / 20)"),
            Some("viridis")
        );
        assert_eq!(ramp_name("  COLOR_RAMP( 'Blues' ,x)  "), Some("Blues"));
        assert_eq!(ramp_name("color_ramp('magma')"), Some("magma"));
        for other in [
            "'#ff0000'",
            "color_ramp(name, 1)",
            "color_ramp('', 1)",
            "case when x then color_ramp('viridis', 1) end",
            "color_ramp('viridis', 1) || ''",
            "color",
        ] {
            assert_eq!(ramp_name(other), None, "{other}");
        }
        let stops = even_stops(&[Color::BLACK, Color::WHITE, Color::BLACK]);
        assert_eq!(
            stops.iter().map(|s| s.offset).collect::<Vec<_>>(),
            [0.0, 0.5, 1.0]
        );
    }

    #[test]
    fn the_shape_follows_the_symbol_stack() {
        let fill = SymbolLayer::Fill(FillSymbol::solid(Color::BLACK));
        let marker = SymbolLayer::Marker(MarkerSymbol::new(
            MarkerShape::Circle,
            Expr::Constant(6.0),
            Color::BLACK.into(),
        ));
        let label = SymbolLayer::Label(carto_core::LabelSymbol::new(Expr::Sql {
            sql: "name".into(),
        }));
        assert_eq!(
            shape_of(&symbol(vec![stroke(Color::BLACK, 1.0), fill.clone()])),
            Some(SampleShape::Patch)
        );
        assert_eq!(
            shape_of(&symbol(vec![stroke(Color::BLACK, 1.0), marker.clone()])),
            Some(SampleShape::Line)
        );
        assert_eq!(
            shape_of(&symbol(vec![marker, label.clone()])),
            Some(SampleShape::Point)
        );
        assert_eq!(shape_of(&symbol(vec![label])), None);
        assert_eq!(shape_of(&symbol(vec![])), None);
    }

    /// A fill and its outline draw one path over the whole box, a stroke a
    /// line across its middle, a marker at its centre; no item carries a
    /// feature.
    #[test]
    fn fills_lines_and_markers_draw_where_the_box_says() {
        let layer = LayerId::new();
        let red = Color::rgb(0xcc, 0x33, 0x33);
        let patch = sample_items(
            &symbol(vec![
                SymbolLayer::Fill(FillSymbol::solid(red)),
                stroke(Color::BLACK, 0.5),
            ]),
            &Assets::default(),
            16.0,
            10.0,
            layer,
            None,
        );
        let p = paths(&patch);
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0].fill.as_ref().unwrap().color, red);
        assert_eq!(p[0].stroke.as_ref().unwrap().width, 0.5);
        assert_eq!(p[0].path.bounds(), Some([0.0, 0.0, 16.0, 10.0]));
        assert!(p[0].feature.is_none());

        let line = sample_items(
            &symbol(vec![stroke(red, 2.0)]),
            &Assets::default(),
            16.0,
            10.0,
            layer,
            None,
        );
        let p = paths(&line);
        assert_eq!(p.len(), 1);
        assert!(p[0].fill.is_none());
        assert_eq!(p[0].path.bounds(), Some([0.0, 5.0, 16.0, 5.0]));

        let point = sample_items(
            &symbol(vec![SymbolLayer::Marker(MarkerSymbol::new(
                MarkerShape::Square,
                Expr::Constant(6.0),
                red.into(),
            ))]),
            &Assets::default(),
            16.0,
            10.0,
            layer,
            None,
        );
        let p = paths(&point);
        assert_eq!(p.len(), 1);
        let [x0, y0, x1, y1] = p[0].path.bounds().unwrap();
        assert!(((x0 + x1) / 2.0 - 8.0).abs() < 1e-4 && ((y0 + y1) / 2.0 - 5.0).abs() < 1e-4);
        assert!((x1 - x0) > 3.0 && (x1 - x0) <= 6.5, "{x0}..{x1}");
    }

    /// A gradient fill keeps its gradient; a `color_ramp` fill takes the
    /// ramp's stops left to right; a bar is that gradient on the box.
    #[test]
    fn gradients_and_ramps_draw_as_gradients() {
        let layer = LayerId::new();
        let spec: carto_core::GradientSpec = serde_json::from_value(serde_json::json!({
            "kind": {"type": "linear", "angle_deg": 90},
            "stops": [{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]
        }))
        .unwrap();
        let gradient = sample_items(
            &symbol(vec![SymbolLayer::Fill(FillSymbol {
                color: Color::BLACK.into(),
                gradient: Some(spec),
            })]),
            &Assets::default(),
            16.0,
            10.0,
            layer,
            None,
        );
        let g = paths(&gradient)[0].fill.as_ref().unwrap().gradient.clone();
        assert_eq!(g.unwrap().stops.len(), 2);

        let stops = even_stops(&[Color::BLACK, Color::WHITE]);
        let ramped = sample_items(
            &symbol(vec![SymbolLayer::Fill(FillSymbol::solid(Expr::Sql {
                sql: "color_ramp('viridis', pop / 1e9)".into(),
            }))]),
            &Assets::default(),
            16.0,
            10.0,
            layer,
            Some(&stops),
        );
        let fill = paths(&ramped)[0].fill.clone().unwrap();
        let g = fill.gradient.unwrap();
        assert_eq!(g.stops, stops);
        let GradientKind::Linear { start, end } = g.kind else {
            panic!("{:?}", g.kind)
        };
        assert!(start[0] < end[0] && (start[1] - end[1]).abs() < 1e-6);

        let bar = ramp_bar(&stops, 16.0, 10.0, layer);
        let p = paths(&bar);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].path.bounds(), Some([0.0, 0.0, 16.0, 10.0]));
        assert!(p[0].fill.as_ref().unwrap().gradient.is_some());
    }
}
