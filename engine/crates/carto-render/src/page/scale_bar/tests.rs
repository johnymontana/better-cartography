//! Scale bars measured on synthetic frames (D-3: no fetched data): a UTM
//! frame on its central meridian, where k is 0.9996 exactly; a geographic
//! frame against the WGS 84 parallel's radius; a world Equal Earth frame
//! whose scale varies; and frames that cannot be measured.
use carto_core::art::{
    Appearance, ArtKind, ArtNode, FontSpec, FrameView, PT_PER_MM, Page, PageSize, Paint,
    ScaleBarStyle, ScaleLabelFormat, ScaleUnits,
};
use carto_core::display_list::Item;
use carto_core::{Crs, Project};

use super::*;
use crate::page::{PageCompileOptions, compile_page};

/// The tolerance of #853's acceptance: ±0.1 mm on the page.
const TOLERANCE_PT: f64 = 0.1 * PT_PER_MM;

fn frame(crs: Option<Crs>, center: [f64; 2], scale: f64, size: [f64; 2]) -> ArtNode {
    ArtNode::new(
        "Map",
        ArtKind::Frame {
            w: size[0],
            h: size[1],
            view: FrameView {
                crs,
                ..FrameView::fixed(center, scale)
            },
            clip: true,
        },
    )
}

fn bar(frame: &ArtNode, units: ScaleUnits, style: ScaleBarStyle) -> ArtNode {
    let mut node = ArtNode::new(
        "Scale",
        ArtKind::ScaleBar {
            frame: frame.id,
            units,
            segments: 4,
            length_hint_pt: 50.0 * PT_PER_MM,
            style,
            label_format: ScaleLabelFormat {
                font: FontSpec::new("Helvetica", 8.0),
                show_note: true,
            },
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, 100.0, 700.0];
    node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    node
}

/// A project in `crs` with one A4 page holding `items`.
fn project(crs: Crs, items: Vec<ArtNode>) -> Project {
    let mut p = Project::new("Bars");
    p.crs = crs;
    let mut page = Page::new("Sheet", PageSize::A4.size_pt(false));
    page.items = items;
    p.pages.push(page);
    p
}

fn utm(scale: f64) -> (Project, ArtNode, ArtNode) {
    let f = frame(
        Some(Crs::Epsg { code: 32632 }),
        [500_000.0, 5_200_000.0],
        scale,
        [288.0, 216.0],
    );
    let b = bar(&f, ScaleUnits::Metric, ScaleBarStyle::Alternating);
    // The project is in Equal Earth; the frame's own CRS is measured.
    let p = project(Crs::Epsg { code: 8857 }, vec![f.clone(), b.clone()]);
    (p, f, b)
}

fn laid(p: &Project, b: &ArtNode) -> ScaleBarLayout {
    layout(p, b, &p.pages[0].items).unwrap().unwrap()
}

/// #853's acceptance: a 1:25 000 UTM frame on its central meridian (k =
/// 0.9996) reads 0–1 km at 39.984 mm, which is 40 mm ±0.1 mm; at 1:50 000
/// it reads 0–2 km at the same length.
#[test]
fn a_utm_frame_on_its_central_meridian_reads_one_km_at_forty_mm() {
    let (mut p, _, b) = utm(25_000.0);
    let l = laid(&p, &b);
    assert_eq!(l.measure.method, MeasureMethod::Projected);
    let k = l.measure.scale_factor.unwrap();
    assert!((k - 0.9996).abs() < 1e-6, "k = {k}");
    assert!(!l.measure.scale_varies);
    assert_eq!(l.note, NOTE_AT_CENTRE);
    assert_eq!((l.unit.as_str(), l.ground_length_m), ("km", 1000.0));
    assert_eq!(l.labels, ["0", "0.25", "0.5", "0.75", "1"]);
    let m = 25_000.0 * 0.0254 / 72.0;
    let expected = 1000.0 * 0.9996 / m;
    assert!((expected / PT_PER_MM - 39.984).abs() < 1e-3);
    assert!((l.length_pt - expected).abs() < 1e-3, "{}", l.length_pt);
    assert!((l.length_pt - 40.0 * PT_PER_MM).abs() < TOLERANCE_PT);

    // The frame's scale changes; the bar follows.
    let ArtKind::Frame { view, .. } = &mut p.pages[0].items[0].kind else {
        unreachable!()
    };
    view.scale_denominator = 50_000.0;
    let l = laid(&p, &b);
    assert_eq!((l.unit.as_str(), l.ground_length_m), ("km", 2000.0));
    assert_eq!(l.labels, ["0", "0.5", "1", "1.5", "2"]);
    assert!((l.length_pt - 40.0 * PT_PER_MM).abs() < TOLERANCE_PT);
}

/// #895: a frame turned in its box is measured along the box's x axis at
/// its corners and edges, not at the corners of its turned extent: the
/// conformal UTM frame reads the same k, and the same bar, at 30° and 390°
/// as unturned.
#[test]
fn a_turned_utm_frame_reads_the_same_bar() {
    let (mut p, _, b) = utm(25_000.0);
    let flat = laid(&p, &b);
    for deg in [30.0, 390.0] {
        let ArtKind::Frame { view, .. } = &mut p.pages[0].items[0].kind else {
            unreachable!()
        };
        view.rotation_deg = deg;
        let l = laid(&p, &b);
        let k = l.measure.scale_factor.unwrap();
        assert!((k - 0.9996).abs() < 1e-6, "{deg}°: k = {k}");
        assert!(!l.measure.scale_varies, "{deg}°");
        assert!((l.length_pt - flat.length_pt).abs() < 1e-6, "{deg}°");
        assert_eq!(l.labels, flat.labels);
    }
}

/// Imperial units take feet below a mile; a bar's length is a maximum.
#[test]
fn imperial_bars_read_feet_below_a_mile() {
    let (mut p, _, mut b) = utm(25_000.0);
    if let ArtKind::ScaleBar { units, .. } = &mut b.kind {
        *units = ScaleUnits::Imperial;
    }
    p.pages[0].items[1] = b.clone();
    let l = laid(&p, &b);
    // 50 mm is 1250.5 m of ground, 4102.7 ft: 2000 ft.
    assert_eq!(l.unit, "ft");
    assert!((l.ground_length_m - 2000.0 * 0.3048).abs() < 1e-9);
    let expected = 2000.0 * 0.3048 * 0.9996 / (25_000.0 * 0.0254 / 72.0);
    assert!((l.length_pt - expected).abs() < 1e-3);
    assert!(l.length_pt <= 50.0 * PT_PER_MM);
}

/// A geographic frame is measured by the geodesic: along a parallel at
/// latitude φ, a degree of longitude is π/180 · a cos φ / √(1 − e² sin² φ).
#[test]
fn a_geographic_frame_is_measured_by_the_geodesic() {
    let f = frame(None, [11.0, 47.0], 25_000.0, [288.0, 216.0]);
    let b = bar(&f, ScaleUnits::Metric, ScaleBarStyle::Ticks);
    let p = project(Crs::WGS84, vec![f, b.clone()]);
    let l = laid(&p, &b);
    assert_eq!(l.measure.method, MeasureMethod::Geodesic);
    assert_eq!(l.measure.scale_factor, None);
    let (a, f_inv) = (6_378_137.0_f64, 298.257_223_563_f64);
    let e2 = (2.0 - 1.0 / f_inv) / f_inv;
    let phi = 47f64.to_radians();
    let per_degree =
        std::f64::consts::PI / 180.0 * a * phi.cos() / (1.0 - e2 * phi.sin().powi(2)).sqrt();
    // ADR 0015's nominal geographic scale: 111 320 m a degree.
    let degrees_per_pt = 25_000.0 * 0.0254 / 72.0 / 111_320.0;
    let expected = degrees_per_pt * per_degree;
    assert!(
        (l.measure.ground_m_per_pt - expected).abs() < 1e-6 * expected,
        "{} vs {expected}",
        l.measure.ground_m_per_pt
    );
    // 50 mm spans 141.7 pt × 6.03 m: 500 m.
    assert_eq!((l.unit.as_str(), l.ground_length_m), ("m", 500.0));
}

/// #853's acceptance: a world-extent Equal Earth locator's scale varies,
/// and its bar says it is measured at the centre.
#[test]
fn a_world_equal_earth_frame_reports_that_its_scale_varies() {
    let f = frame(None, [0.0, 0.0], 300_000_000.0, [340.157, 255.118]);
    let b = bar(&f, ScaleUnits::Metric, ScaleBarStyle::Alternating);
    let p = project(Crs::Epsg { code: 8857 }, vec![f, b.clone()]);
    let l = laid(&p, &b);
    assert!(l.measure.scale_varies);
    assert_eq!(l.note, NOTE_SCALE_VARIES);
    assert_eq!(l.unit, "km");
    assert!(l.length_pt <= 50.0 * PT_PER_MM && l.length_pt > 20.0 * PT_PER_MM);
}

/// A dangling link, a link to another kind and a centre off the globe have
/// no measurement: the page compiles, warns and draws no bar.
#[test]
fn a_bar_that_cannot_be_measured_warns_and_draws_nothing() {
    let off_globe = frame(None, [3e7, 0.0], 25_000.0, [288.0, 216.0]);
    let mut rect = ArtNode::new(
        "Box",
        ArtKind::Rect {
            w: 10.0,
            h: 10.0,
            corner: 0.0,
        },
    );
    rect.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    let elsewhere = frame(None, [0.0, 0.0], 25_000.0, [288.0, 216.0]);
    for (target, holds, why) in [
        (&elsewhere, vec![], "not on its page"),
        (&rect, vec![rect.clone()], "not a map frame"),
        (&off_globe, vec![off_globe.clone()], "no place on the globe"),
    ] {
        let b = bar(target, ScaleUnits::Metric, ScaleBarStyle::Alternating);
        let mut items = holds;
        items.push(b.clone());
        let p = project(Crs::Epsg { code: 8857 }, items);
        let e = layout(&p, &b, &p.pages[0].items).unwrap().unwrap_err();
        assert!(e.0.contains(why) && e.0.contains("“Scale”"), "{e}");
        let page = p.pages[0].id;
        let dl = compile_page(&p, None, page, &PageCompileOptions::default()).unwrap();
        assert!(
            dl.warnings.iter().any(|w| w.contains(why)),
            "{:?}",
            dl.warnings
        );
        let groups: Vec<_> = dl
            .root
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Group(g) => g.name.clone(),
                _ => None,
            })
            .collect();
        assert!(!groups.contains(&"Scale".to_string()), "{groups:?}");
    }
    // Another kind has no layout.
    let p = project(Crs::WGS84, vec![rect.clone()]);
    assert!(layout(&p, &rect, &p.pages[0].items).is_none());
}

/// The compiled bar: alternating blocks and an outline `length_pt` long,
/// a centred number over each division, the unit after the last and the
/// note under the bar, all in the fill, under the node's transform;
/// ticks are one stroked path. No fill, nothing drawn.
#[test]
fn the_compiled_bar_draws_blocks_or_ticks_labels_and_the_note() {
    let (p, _, b) = utm(25_000.0);
    let length = laid(&p, &b).length_pt;
    let page = p.pages[0].id;
    let dl = compile_page(&p, None, page, &PageCompileOptions::default()).unwrap();
    let Some(Item::Group(g)) = dl.root.items.last() else {
        panic!("{:?}", dl.root.items)
    };
    assert_eq!(g.name.as_deref(), Some("Scale"));
    assert_eq!(g.transform, [1.0, 0.0, 0.0, 1.0, 100.0, 700.0]);
    let paths: Vec<_> = g
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Path(p) => Some(p),
            _ => None,
        })
        .collect();
    let texts: Vec<_> = g
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Text(t) => Some(t),
            _ => None,
        })
        .collect();
    // Four blocks, then the outline.
    assert_eq!(paths.len(), 5);
    let fills: Vec<_> = paths[..4]
        .iter()
        .map(|p| p.fill.as_ref().unwrap().color)
        .collect();
    assert_eq!(
        fills,
        [Color::BLACK, Color::WHITE, Color::BLACK, Color::WHITE]
    );
    let outline = paths[4].path.bounds().unwrap();
    assert!((f64::from(outline[2]) - length).abs() < 1e-3);
    assert_eq!(outline[0], 0.0);
    assert!(paths[4].stroke.is_some() && paths[4].fill.is_none());
    let words: Vec<&str> = texts.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(
        words,
        ["0", "0.25", "0.5", "0.75", "1", "km", NOTE_AT_CENTRE]
    );
    assert!((f64::from(texts[4].origin[0]) - length).abs() < 1e-3);
    assert!(texts[5].origin[0] > texts[4].origin[0]);
    assert!(texts.iter().all(|t| t.paint.color == Color::BLACK));

    // Ticks, and no note.
    let mut ticked = b.clone();
    if let ArtKind::ScaleBar {
        style,
        label_format,
        ..
    } = &mut ticked.kind
    {
        *style = ScaleBarStyle::Ticks;
        label_format.show_note = false;
    }
    let mut p2 = p.clone();
    p2.pages[0].items[1] = ticked;
    let dl = compile_page(&p2, None, page, &PageCompileOptions::default()).unwrap();
    let Some(Item::Group(g)) = dl.root.items.last() else {
        panic!()
    };
    let paths = g
        .items
        .iter()
        .filter(|i| matches!(i, Item::Path(_)))
        .count();
    let texts = g
        .items
        .iter()
        .filter(|i| matches!(i, Item::Text(_)))
        .count();
    assert_eq!((paths, texts), (1, 6));

    // Without a fill nothing is drawn, and nothing is said.
    let mut bare = b.clone();
    bare.appearance = Appearance::none();
    let mut p3 = p.clone();
    p3.pages[0].items[1] = bare;
    let dl = compile_page(&p3, None, page, &PageCompileOptions::default()).unwrap();
    assert!(
        !dl.root
            .items
            .iter()
            .any(|i| matches!(i, Item::Group(g) if g.name.as_deref() == Some("Scale")))
    );
    assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
}

#[test]
fn numbers_print_short() {
    assert_eq!(number(0.25), "0.25");
    assert_eq!(number(2.0), "2");
    assert_eq!(number(2.0 / 3.0), "0.667");
    assert_eq!(number(-0.0001), "0");
    assert_eq!(number(20_000.0), "20000");
}

/// Numbers that would run into each other (a world bar's 2500 … 10000 km
/// over 29 mm) leave the inner divisions unlabelled: 0 and the end stay,
/// and the record still lists every division.
#[test]
fn crowded_numbers_keep_only_the_ends() {
    let f = frame(None, [0.0, 0.0], 300_000_000.0, [340.157, 255.118]);
    let b = bar(&f, ScaleUnits::Metric, ScaleBarStyle::Alternating);
    let p = project(Crs::Epsg { code: 8857 }, vec![f, b.clone()]);
    assert_eq!(laid(&p, &b).labels.len(), 5);
    let page = p.pages[0].id;
    let dl = compile_page(&p, None, page, &PageCompileOptions::default()).unwrap();
    let Some(Item::Group(g)) = dl.root.items.last() else {
        panic!()
    };
    let words: Vec<&str> = g
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(words, ["0", "10000", "km", NOTE_SCALE_VARIES]);
}
