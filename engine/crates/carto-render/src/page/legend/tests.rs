//! Legends on synthetic projects (D-3: no fetched data; a legend reads the
//! project's styles, not its features, so no database is opened): a
//! three-rule style gives three samples, fill, line, marker and gradient
//! samples draw what their symbols say, a `color_ramp` rule is a gradient
//! bar, columns wrap, overflow is reported and a legend without its frame
//! draws nothing and warns.
use carto_core::art::{
    Appearance, ArtKind, ArtNode, AttributionTextStyle, FontSpec, FrameView, LegendPolicy, Page,
    PageSize, Paint, TextAlign,
};
use carto_core::display_list::{DisplayList, PathItem};
use carto_core::{Crs, Layer, Project, RasterSource, RasterStyle, VectorSource, VectorStyle};

use super::*;
use crate::page::{PageCompileOptions, compile_page};

fn table(name: &str) -> VectorSource {
    VectorSource::Table {
        table: name.into(),
        geometry_column: "geom".into(),
        crs: Crs::WGS84,
        derived: None,
    }
}

/// A vector layer with `style` (JSON).
fn layer(name: &str, style: serde_json::Value) -> Layer {
    Layer::vector(
        name,
        table(name),
        VectorStyle::from_json(&style.to_string()).unwrap(),
    )
}

fn fill_rule(name: &str, color: &str) -> serde_json::Value {
    serde_json::json!({"name": name, "symbol": {"layers": [
        {"type": "fill", "color": color},
        {"type": "stroke", "color": "#333333", "width": 0.5}]}})
}

/// Countries in three population classes, as the Natural Earth acceptance
/// styles them.
fn three_rules() -> Layer {
    layer(
        "countries",
        serde_json::json!({"rules": [
            fill_rule("Small", "#c7e9c0"),
            fill_rule("Medium", "#74c476"),
            fill_rule("Large", "#238b45"),
        ]}),
    )
}

fn frame() -> ArtNode {
    let mut node = ArtNode::new(
        "Map",
        ArtKind::Frame {
            w: 300.0,
            h: 200.0,
            view: FrameView::fixed([0.0, 0.0], 50_000_000.0),
            clip: true,
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, 40.0, 40.0];
    node
}

fn legend(frame: &ArtNode, columns: u8, max_height_pt: Option<f64>) -> ArtNode {
    let mut node = ArtNode::new(
        "Legend",
        ArtKind::Legend {
            overrides: Default::default(),
            frame: frame.id,
            entries_policy: LegendPolicy::AllRules,
            columns,
            max_height_pt,
            heading: Some("Legend".into()),
            text_style: AttributionTextStyle {
                font: FontSpec::new("Helvetica", 8.0),
                align: TextAlign::Left,
                tracking_pt: 0.0,
            },
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, 40.0, 260.0];
    node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    node
}

/// An Equal Earth project with `layers` and an A4 page holding a frame and
/// its legend: (project, legend).
fn project(layers: Vec<Layer>, columns: u8, max_height_pt: Option<f64>) -> (Project, ArtNode) {
    let mut p = Project::new("Legends");
    p.crs = Crs::Epsg { code: 8857 };
    p.layers = layers;
    let f = frame();
    let l = legend(&f, columns, max_height_pt);
    let mut page = Page::new("Sheet", PageSize::A4.size_pt(false));
    page.items = vec![f, l.clone()];
    p.pages.push(page);
    (p, l)
}

fn laid(p: &Project, l: &ArtNode) -> LegendLayout {
    layout(p, l, &p.pages[0].items).unwrap().unwrap()
}

fn compiled(p: &Project) -> DisplayList {
    compile_page(p, None, p.pages[0].id, &PageCompileOptions::default()).unwrap()
}

/// The legend's group in a compiled page: the page's last item.
fn legend_group_of(dl: &DisplayList) -> &Group {
    match dl.root.items.last() {
        Some(Item::Group(g)) if g.name.as_deref() == Some("Legend") => g,
        other => panic!("no legend group: {other:?}"),
    }
}

fn samples(g: &Group) -> Vec<&Group> {
    g.items
        .iter()
        .filter_map(|i| match i {
            Item::Group(s) => Some(s),
            _ => None,
        })
        .collect()
}

fn texts(g: &Group) -> Vec<&str> {
    g.items
        .iter()
        .filter_map(|i| match i {
            Item::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect()
}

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

/// #856's first acceptance on synthetic styles: three rules give three
/// entries, each a sample group (a fill and its outline) and a label, in
/// rule order under the heading; a fourth rule gives four.
#[test]
fn a_three_rule_style_gives_three_samples_and_a_fourth_rule_a_fourth() {
    let (mut p, l) = project(vec![three_rules()], 1, None);
    let laid = laid(&p, &l);
    assert_eq!(laid.entry_count, 3);
    let labels: Vec<&str> = laid.entries.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels, ["Small", "Medium", "Large"]);
    let layer_id = p.layers[0].id;
    for (i, e) in laid.entries.iter().enumerate() {
        assert_eq!(e.id.layer_id, layer_id);
        assert_eq!(e.id.rule_index, i);
        assert_eq!(e.id.rule_name, labels[i]);
        assert_eq!(e.sample_kind, SampleKind::Fill);
        assert_eq!((e.column, e.row), (0, i));
    }
    assert!(laid.overflow.is_empty() && laid.diagnostics.is_empty());
    // Rows go down from under the heading, one pitch apart.
    let g = model::geometry(8.0);
    let tops: Vec<f64> = laid.entries.iter().map(|e| e.sample_box_pt[1]).collect();
    assert!(tops[0] > g.heading_size);
    assert!((tops[1] - tops[0] - g.row_pitch).abs() < 1e-9);
    let [x0, y0, x1, y1] = laid.local_bounds_pt;
    assert_eq!((x0, y0), (0.0, 0.0));
    assert!((y1 - (tops[2] + g.sample_h)).abs() < 1e-9);
    assert!(x1 > g.sample_w + g.label_gap, "labels have width: {x1}");

    let dl = compiled(&p);
    let group = legend_group_of(&dl);
    assert_eq!(group.transform, [1.0, 0.0, 0.0, 1.0, 40.0, 260.0]);
    assert_eq!(samples(group).len(), 3);
    assert_eq!(texts(group), ["Legend", "Small", "Medium", "Large"]);
    for (s, color) in samples(group).iter().zip(["#c7e9c0", "#74c476", "#238b45"]) {
        let p = paths(s);
        assert_eq!(p.len(), 1, "a fill and the stroke over it are one path");
        assert_eq!(p[0].fill.as_ref().unwrap().color.to_hex(), color);
        assert_eq!(p[0].stroke.as_ref().unwrap().width, 0.5);
        assert!(p[0].feature.is_none());
    }
    // The only page warning is the frame's: there is no map data.
    assert!(
        dl.warnings.iter().all(|w| w.starts_with("map frame “Map”")),
        "{:?}",
        dl.warnings
    );

    let LayerKind::Vector { style, .. } = &mut p.layers[0].kind else {
        unreachable!()
    };
    style
        .rules
        .push(serde_json::from_value(fill_rule("Very large", "#00441b")).unwrap());
    assert_eq!(laid_entries(&p, &l), 4);
    assert_eq!(samples(legend_group_of(&compiled(&p))).len(), 4);
}

fn laid_entries(p: &Project, l: &ArtNode) -> usize {
    laid(p, l).entries.len()
}

/// Lines, markers and gradient fills draw what their symbols say; a rule
/// that only labels is not listed and says so.
#[test]
fn line_marker_and_gradient_samples_draw_their_symbols() {
    let rivers = layer(
        "rivers",
        serde_json::json!({"rules": [{"name": "River", "symbol": {"layers": [
            {"type": "stroke", "color": "#1f78b4", "width": 1.5}]}}]}),
    );
    let towns = layer(
        "towns",
        serde_json::json!({"rules": [
            {"name": "Town", "symbol": {"layers": [
                {"type": "marker", "shape": "circle", "size": 6, "fill": "#e31a1c"}]}},
            {"name": "Names", "symbol": {"layers": [
                {"type": "label", "text": {"sql": "name"}}]}}]}),
    );
    let lakes = layer(
        "lakes",
        serde_json::json!({"rules": [{"name": "Lake", "symbol": {"layers": [
            {"type": "fill", "color": "#a6cee3", "gradient": {
                "kind": {"type": "linear", "angle_deg": 90},
                "stops": [{"offset": 0, "color": "#a6cee3"}, {"offset": 1, "color": "#1f78b4"}]}}]}}]}),
    );
    let (p, l) = project(vec![lakes, rivers, towns], 1, None);
    let laid = laid(&p, &l);
    let kinds: Vec<SampleKind> = laid.entries.iter().map(|e| e.sample_kind).collect();
    assert_eq!(
        kinds,
        [SampleKind::Fill, SampleKind::Line, SampleKind::Marker]
    );
    assert_eq!(laid.diagnostics.len(), 1);
    assert!(
        laid.diagnostics[0].contains("rule “Names” of layer “towns” draws only labels"),
        "{:?}",
        laid.diagnostics
    );
    let dl = compiled(&p);
    let group = legend_group_of(&dl);
    let s = samples(group);
    let lake = paths(s[0]);
    assert!(lake[0].fill.as_ref().unwrap().gradient.is_some());
    let river = paths(s[1]);
    assert!(river[0].fill.is_none());
    assert_eq!(
        river[0].stroke.as_ref().unwrap().paint.color.to_hex(),
        "#1f78b4"
    );
    let [_, ry0, _, ry1] = river[0].path.bounds().unwrap();
    assert_eq!(ry0, ry1, "a horizontal line");
    let town = paths(s[2]);
    assert_eq!(town[0].fill.as_ref().unwrap().color.to_hex(), "#e31a1c");
    assert!(town[0].stroke.is_none());
    // The diagnostic is a page warning too.
    assert!(dl.warnings.iter().any(|w| w.contains("draws only labels")));
}

/// A fill coloured by `color_ramp('<name>', …)` is the library ramp's
/// gradient bar; another SQL colour falls back and says so; a single-band
/// raster's ramp is a bar too.
#[test]
fn a_color_ramp_rule_becomes_a_gradient_bar() {
    let ramped = layer(
        "population",
        serde_json::json!({"rules": [
            {"name": "Population", "symbol": {"layers": [
                {"type": "fill", "color": {"sql": "color_ramp('viridis', pop_est / 1.4e9)"}}]}},
            {"name": "By SQL", "symbol": {"layers": [
                {"type": "fill", "color": {"sql": "CASE WHEN x THEN '#ff0000' END"}}]}}]}),
    );
    let raster = Layer::raster(
        "relief",
        RasterSource::File {
            path: "dem.tif".into(),
            managed: None,
        },
        serde_json::from_value::<RasterStyle>(
            serde_json::json!({"bands": {"type": "single_band", "ramp": "magma"}}),
        )
        .unwrap(),
    );
    let (p, l) = project(vec![raster, ramped], 1, None);
    let laid = laid(&p, &l);
    let kinds: Vec<SampleKind> = laid.entries.iter().map(|e| e.sample_kind).collect();
    assert_eq!(
        kinds,
        [SampleKind::Ramp, SampleKind::Ramp, SampleKind::Fill]
    );
    assert_eq!(laid.entries[0].label, "relief");
    assert_eq!(laid.entries[0].id.rule_name, "relief");
    assert_eq!(laid.diagnostics.len(), 1, "{:?}", laid.diagnostics);
    assert!(
        laid.diagnostics[0].contains("rule “By SQL”")
            && laid.diagnostics[0].contains("fill by SQL")
    );
    let group = legend_group_of(&compiled(&p)).clone();
    let s = samples(&group);
    let viridis = carto_core::library::ramp("viridis").unwrap();
    let bar = paths(s[1]);
    let gradient = bar[0].fill.as_ref().unwrap().gradient.as_ref().unwrap();
    assert_eq!(gradient.stops.len(), viridis.stops.len());
    assert_eq!(gradient.stops[0].color, viridis.stops[0]);
    assert_eq!(
        gradient.stops.last().unwrap().color,
        *viridis.stops.last().unwrap()
    );
    let magma = carto_core::library::ramp("magma").unwrap();
    let relief = paths(s[0]);
    let g = relief[0].fill.as_ref().unwrap().gradient.as_ref().unwrap();
    assert_eq!(g.stops[0].color, magma.stops[0]);
    // The SQL fill takes the scene's default fill.
    let fallback = paths(s[2]);
    assert_eq!(
        fallback[0].fill.as_ref().unwrap().color,
        Color::rgb(200, 200, 200)
    );
}

/// Entries flow down a column and into the next: five in two columns are
/// three and two, the second column right of the first's widest label.
#[test]
fn columns_wrap_column_major() {
    let rules: Vec<serde_json::Value> = ["A", "B", "C", "Delta delta delta", "E"]
        .iter()
        .map(|n| fill_rule(n, "#888888"))
        .collect();
    let (p, l) = project(
        vec![layer("l", serde_json::json!({"rules": rules}))],
        2,
        None,
    );
    let laid = laid(&p, &l);
    let at: Vec<(usize, usize)> = laid.entries.iter().map(|e| (e.column, e.row)).collect();
    assert_eq!(at, [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1)]);
    assert_eq!((laid.columns_used, laid.rows_per_column), (2, 3));
    let g = model::geometry(8.0);
    let x1 = laid.entries[3].sample_box_pt[0];
    assert!(x1 >= g.sample_w + g.label_gap + g.column_gap, "{x1}");
    assert_eq!(
        laid.entries[3].sample_box_pt[1],
        laid.entries[0].sample_box_pt[1]
    );
    // The box holds the second column's long label.
    assert!(laid.local_bounds_pt[2] > x1 + g.sample_w + g.label_gap + 30.0);
}

/// A column clipped by the maximum height leaves the rest over: they are
/// listed by id and named in a page warning, never dropped silently. A
/// height below one row draws only the heading.
#[test]
fn overflow_is_reported_not_dropped() {
    let rules: Vec<serde_json::Value> = (1..=6)
        .map(|i| fill_rule(&format!("Class {i}"), "#888888"))
        .collect();
    let g = model::geometry(8.0);
    let probe = {
        let (p, l) = project(
            vec![layer("l", serde_json::json!({"rules": rules.clone()}))],
            1,
            None,
        );
        laid(&p, &l)
    };
    let top = probe.entries[0].sample_box_pt[1];
    // Room for two rows in a column, two columns: four of six.
    let max = top + g.row_pitch + g.sample_h + 0.1;
    let (p, l) = project(
        vec![layer("l", serde_json::json!({"rules": rules.clone()}))],
        2,
        Some(max),
    );
    let got = laid(&p, &l);
    assert_eq!(got.entries.len(), 4);
    assert_eq!(got.entry_count, 6);
    let over: Vec<&str> = got
        .overflow
        .iter()
        .map(|id| id.rule_name.as_str())
        .collect();
    assert_eq!(over, ["Class 5", "Class 6"]);
    assert!(got.local_bounds_pt[3] <= max);
    let dl = compiled(&p);
    assert_eq!(samples(legend_group_of(&dl)).len(), 4);
    assert!(
        dl.warnings
            .iter()
            .any(|w| w.starts_with("legend “Legend”: 2 of 6 entries do not fit")),
        "{:?}",
        dl.warnings
    );
    // Too short for a row: the heading alone.
    let (p, l) = project(
        vec![layer("l", serde_json::json!({"rules": rules}))],
        2,
        Some(top),
    );
    let got = laid(&p, &l);
    assert!(got.entries.is_empty());
    assert_eq!(got.overflow.len(), 6);
    assert_eq!(texts(legend_group_of(&compiled(&p))), ["Legend"]);
}

/// Past [`MAX_LEGEND_ENTRIES`] the rest are reported too.
#[test]
fn a_legend_lists_at_most_its_bound() {
    let rules: Vec<serde_json::Value> = (0..MAX_LEGEND_ENTRIES + 4)
        .map(|i| fill_rule(&format!("R{i}"), "#888888"))
        .collect();
    let (p, l) = project(
        vec![layer("l", serde_json::json!({"rules": rules}))],
        6,
        None,
    );
    let laid = laid(&p, &l);
    assert_eq!(laid.entries.len(), MAX_LEGEND_ENTRIES);
    assert_eq!(laid.overflow.len(), 4);
    assert!(laid.diagnostics[0].contains(&format!("4 of {} entries", MAX_LEGEND_ENTRIES + 4)));
    assert!(laid.diagnostics[0].contains("at most 256"));
}

/// Visible in frame: hidden layers, layers outside their scale range and
/// rules outside theirs are left out; all rules lists them all.
#[test]
fn visible_in_frame_lists_what_the_frame_draws() {
    let mut hidden = layer(
        "hidden",
        serde_json::json!({"rules": [fill_rule("H", "#000000")]}),
    );
    hidden.visible = false;
    let mut zoomed = layer(
        "zoomed",
        serde_json::json!({"rules": [fill_rule("Z", "#000000")]}),
    );
    zoomed.max_scale = Some(100_000.0);
    let ranged = layer(
        "ranged",
        serde_json::json!({"rules": [
            fill_rule("Always", "#000000"),
            {"name": "Close up", "max_scale": 100000, "symbol": {"layers": [
                {"type": "fill", "color": "#000000"}]}}]}),
    );
    let grouped = Layer::group("group", vec![hidden, ranged]);
    let (mut p, l) = project(vec![grouped, zoomed], 1, None);
    let all: Vec<String> = laid(&p, &l).entries.into_iter().map(|e| e.label).collect();
    assert_eq!(all, ["H", "Always", "Close up", "Z"]);
    let ArtKind::Legend { entries_policy, .. } = &mut p.pages[0].items[1].kind else {
        unreachable!()
    };
    *entries_policy = LegendPolicy::VisibleInFrame;
    let l = p.pages[0].items[1].clone();
    let visible: Vec<String> = laid(&p, &l).entries.into_iter().map(|e| e.label).collect();
    assert_eq!(visible, ["Always"]);
    // The frame's own override hides a layer in it only.
    let ArtKind::Frame { view, .. } = &mut p.pages[0].items[0].kind else {
        unreachable!()
    };
    let ranged_id = match &p.layers[0].kind {
        LayerKind::Group { children } => children[1].id,
        _ => unreachable!(),
    };
    view.overrides.insert(
        ranged_id,
        carto_core::art::FrameLayerOverride {
            visible: Some(false),
            labels: None,
        },
    );
    assert!(laid(&p, &l).entries.is_empty());
}

/// A legend whose frame is gone or is not a map frame draws nothing and
/// warns; one without a fill draws nothing.
#[test]
fn a_legend_without_its_frame_warns_and_draws_nothing() {
    let (mut p, l) = project(vec![three_rules()], 1, None);
    p.pages[0].items.remove(0);
    let err = layout(&p, &l, &p.pages[0].items).unwrap().unwrap_err();
    assert!(err.0.contains("which is not on its page"), "{err}");
    let dl = compiled(&p);
    assert!(dl.root.items.is_empty());
    assert!(
        dl.warnings[0].starts_with("legend “Legend”"),
        "{:?}",
        dl.warnings
    );

    let (mut p, l) = project(vec![three_rules()], 1, None);
    let id = p.pages[0].items[0].id;
    p.pages[0].items[0] = ArtNode {
        id,
        ..ArtNode::new(
            "Box",
            ArtKind::Rect {
                w: 10.0,
                h: 10.0,
                corner: 0.0,
            },
        )
    };
    let err = layout(&p, &l, &p.pages[0].items).unwrap().unwrap_err();
    assert!(
        err.0.contains("which is a rectangle, not a map frame"),
        "{err}"
    );

    let (mut p, _) = project(vec![three_rules()], 1, None);
    p.pages[0].items[1].appearance = Appearance::none();
    let dl = compiled(&p);
    assert_eq!(dl.root.items.len(), 1, "the frame only");
}

/// The heading sits over the entries as its alignment says, and a legend
/// whose font is not installed says so.
#[test]
fn the_heading_aligns_and_a_missing_font_warns() {
    let (mut p, _) = project(vec![three_rules()], 1, None);
    let ArtKind::Legend {
        text_style,
        heading,
        ..
    } = &mut p.pages[0].items[1].kind
    else {
        unreachable!()
    };
    text_style.align = TextAlign::Right;
    text_style.font.family = "Aventa Next 4c1d".into();
    *heading = Some("Population\n2026".into());
    let l = p.pages[0].items[1].clone();
    let width = laid(&p, &l).local_bounds_pt[2];
    let dl = compiled(&p);
    let group = legend_group_of(&dl);
    let Item::Text(h) = &group.items[0] else {
        panic!("{:?}", group.items[0])
    };
    assert_eq!(h.text, "Population\n2026");
    assert!(
        (f64::from(h.origin[0]) - width).abs() < 1e-3,
        "{:?} {width}",
        h.origin
    );
    assert!(
        dl.warnings
            .iter()
            .any(|w| w.contains("asks for the font “Aventa Next 4c1d”, which is not installed")),
        "{:?}",
        dl.warnings
    );
}

#[test]
fn magnitude_legend_and_map_use_the_same_diameters_at_two_scales_and_dpis() {
    use carto_core::thematic::{
        Binding, BreakPolicy, Observation, ThematicSpec, VERSION, estimate,
    };
    use std::sync::atomic::AtomicBool;

    let spec: ThematicSpec = serde_json::from_value(serde_json::json!({
        "value_sql":"n","method":"manual","classes":2,"breaks":[4],"units":"people",
        "low":"#f00","high":"#f00","null_color":"#999","invalid_color":"#ccc",
        "size":{"reference_value":4,"reference_pt":6,"minimum_pt":1,"maximum_pt":10,
            "samples":[1,4],"decimals":0}
    }))
    .unwrap();
    let rows = [Observation::Number(1.), Observation::Number(4.)];
    let (classes, summary) = estimate(&spec, &rows, &AtomicBool::default()).unwrap();
    let mut original = VectorStyle::default_point();
    original.generalize = false;
    let SymbolLayer::Marker(marker) = &mut original.rules[0].symbol.layers[0] else {
        panic!()
    };
    marker.stroke = None;
    let mut binding = Binding {
        algorithm_version: VERSION,
        break_policy: BreakPolicy::Fixed,
        input_revision: 0,
        spec,
        density: None,
        classes,
        summary,
        sizes: None,
        template: original.rules[0].clone(),
    };
    binding.sizes = binding.size_report(&rows).unwrap();
    let style = carto_data::thematic::generated_style(&binding, &original).unwrap();
    let mut layer = Layer::vector("People", table("people"), style);
    layer.thematic = Some(Box::new(binding));
    let (mut p, legend) = project(vec![layer], 1, None);
    let db = carto_data::Database::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE people AS SELECT ST_Point(0,0) AS geom, 4 AS n")
        .unwrap();
    for denominator in [500_000., 5_000_000.] {
        let ArtKind::Frame { view, .. } = &mut p.pages[0].items[0].kind else {
            panic!()
        };
        view.scale_denominator = denominator;
        let layout = laid(&p, &legend);
        assert_eq!(layout.entries[1].label, "4 people");
        let [x0, y0, x1, y1] = layout.entries[1].sample_box_pt;
        assert!(y1 - y0 >= 12.);
        let dl =
            compile_page(&p, Some(&db), p.pages[0].id, &PageCompileOptions::default()).unwrap();
        let circles = samples(legend_group_of(&dl));
        for (index, expected) in [6., 12.].into_iter().enumerate() {
            let bounds = paths(circles[index])[0].path.bounds().unwrap();
            assert!((bounds[2] - bounds[0] - expected).abs() < 1e-4);
        }
        for dpi in [72., 144.] {
            let scale = dpi / 72.;
            let (w, h) = ((380. * scale) as u32, (450. * scale) as u32);
            let mut pixels = Vec::new();
            crate::render_tiled(&dl, scale, (w, h), Some(Color::WHITE), 2048, &mut |strip| {
                pixels.extend_from_slice(&strip.rgba);
                Ok(true)
            })
            .unwrap();
            for (x, y) in [(190., 140.), (40. + (x0 + x1) / 2., 260. + (y0 + y1) / 2.)] {
                let y = (y * scale) as u32;
                let count = (((x - 10.) * scale) as u32..((x + 10.) * scale) as u32)
                    .filter(|col| {
                        let i = ((y * w + col) * 4) as usize;
                        pixels[i] > 150 && pixels[i + 1] < 120 && pixels[i + 2] < 120
                    })
                    .count();
                assert!(
                    (count as f64 - 12. * scale).abs() <= 1.,
                    "{count} pixels at {dpi} dpi and 1:{denominator}, ({x},{y})"
                );
            }
        }
    }
}

#[test]
fn catalog_legend_restores_each_class_as_a_named_swatch() {
    let legend = carto_core::raster_style::ClassLegend {
        dataset_id: "worldcover.map-2021-v200".into(),
        classes: vec![
            (10, "#006400".into(), "Tree cover".into()),
            (80, "#0064c8".into(), "Permanent water bodies".into()),
        ],
    };
    let mut grid = Layer::raster(
        "Cover",
        RasterSource::File {
            path: "classes.tif".into(),
            managed: None,
        },
        legend.style().unwrap(),
    );
    grid.source = Some(carto_core::LayerSource::Catalog {
        snapshot: serde_json::json!({"dataset_id": legend.dataset_id, "class_legend": legend}),
    });
    let saved = serde_json::to_vec(&grid).unwrap();
    let loaded: Layer = serde_json::from_slice(&saved).unwrap();
    let mut rows = Vec::new();
    let mut diagnostics = Vec::new();
    candidates(
        "Key",
        &[loaded],
        LegendPolicy::AllRules,
        1.,
        &[],
        &mut rows,
        &mut diagnostics,
    );
    assert!(diagnostics.is_empty());
    assert_eq!(rows.len(), 2);
    for (row, (n, rgb, label)) in rows.iter().zip(&legend.classes) {
        assert_eq!(row.label, format!("{n} · {label}"));
        assert!(
            matches!(row.sample, Sample::Class { color, .. } if color == Color::from_hex(rgb).unwrap())
        );
    }

    // An override changes the printed text, never the source offered for restoration.
    let (p, mut node) = project(vec![grid], 1, None);
    let items = &p.pages[0].items;
    let original = override_list(&p, &node, items).unwrap();
    let tree = &original.entries[0];
    assert_eq!(tree.source_label, "10 · Tree cover");
    assert_eq!(tree.label, tree.source_label);
    if let ArtKind::Legend { overrides, .. } = &mut node.kind {
        overrides.insert(
            model::LegendOverrideId::new_v4(),
            model::LegendEntryOverride {
                entry: tree.entry_id.clone(),
                detached: false,
                label: Some("Woodland".into()),
                order: None,
                hidden: false,
            },
        );
    }
    let edited = override_list(&p, &node, items).unwrap();
    assert_eq!(edited.entries[0].source_label, tree.source_label);
    assert_eq!(edited.entries[0].label, "Woodland");
    assert_eq!(laid(&p, &node).entries[0].label, "Woodland");
    if let ArtKind::Legend { overrides, .. } = &mut node.kind {
        overrides.clear();
    }
    assert_eq!(override_list(&p, &node, items).unwrap(), original);
    assert_eq!(laid(&p, &node).entries[0].label, tree.source_label);
}
