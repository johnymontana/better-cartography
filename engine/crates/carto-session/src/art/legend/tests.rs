//! Legends through the session (#856): one undo step each, linked only to
//! a map frame on their page, their entries following the frame's styles
//! each time they are read or drawn, kept across save and reopen, and never
//! left without their frame by a removal. The Natural Earth acceptance runs
//! when `make fixtures` has fetched the data (D-3) and skips otherwise.
use std::path::Path;

use carto_core::art::{ArtKind, PageSize};
use carto_core::{Crs, Layer, VectorSource, VectorStyle};
use carto_render::page::{PageCompileOptions, compile_page_with};

use super::*;
use crate::{
    FrameSpec, JobRequest, LinkedArt, PageExportFormat, PageExportOptions, PageSpec, RectSpec,
    Started,
};

fn page(s: &mut Session) -> String {
    s.add_page(PageSpec {
        name: None,
        size_pt: PageSize::A4.size_pt(false),
        margins_pt: None,
        bleed_pt: None,
        index: None,
    })
    .unwrap()
    .id
    .to_string()
}

fn frame_spec(name: &str, at: [f64; 2], size: [f64; 2], scale: f64) -> FrameSpec {
    FrameSpec {
        name: Some(name.into()),
        at_pt: Some(at),
        size_pt: Some(size),
        center: Some([0.0, 0.0]),
        scale_denominator: Some(scale),
        rotation_deg: None,
        clip: None,
        fill: None,
        stroke: Some(carto_core::Color::BLACK.into()),
        stroke_width_pt: None,
        index: None,
    }
}

fn rule(name: &str, filter: Option<&str>, color: &str) -> serde_json::Value {
    let mut r = serde_json::json!({"name": name, "symbol": {"layers": [
        {"type": "fill", "color": color},
        {"type": "stroke", "color": "#ffffff", "width": 0.25}]}});
    if let Some(f) = filter {
        r["filter"] = f.into();
    }
    r
}

/// Countries in three population classes (the Natural Earth acceptance's
/// style; `POP_EST` is Natural Earth's column).
fn three_rules() -> serde_json::Value {
    serde_json::json!({"rules": [
        rule("Under 10 million", Some("POP_EST < 1e7"), "#c7e9c0"),
        rule("10 to 100 million", Some("POP_EST >= 1e7 AND POP_EST < 1e8"), "#74c476"),
        rule("100 million or more", Some("POP_EST >= 1e8"), "#238b45"),
    ]})
}

fn four_rules() -> serde_json::Value {
    let mut style = three_rules();
    style["rules"].as_array_mut().unwrap().push(rule(
        "No estimate",
        Some("POP_EST IS NULL"),
        "#bdbdbd",
    ));
    style
}

/// An Equal Earth session with a synthetic countries layer (no data: a
/// legend reads styles) styled in three classes, and two A4 pages: the
/// first with a world frame and a rectangle, the second with a frame of its
/// own: (session, page, frame, rectangle, other page's frame, layer id).
fn session() -> (Session, String, String, String, String, String) {
    let mut s = Session::new("Legends");
    s.set_crs("EPSG:8857").unwrap();
    let layer = Layer::vector(
        "countries",
        VectorSource::Table {
            table: "countries".into(),
            geometry_column: "geom".into(),
            crs: Crs::WGS84,
            derived: None,
        },
        VectorStyle::from_json(&three_rules().to_string()).unwrap(),
    );
    let layer_id = layer.id.to_string();
    s.project.layers.push(layer);
    let p1 = page(&mut s);
    let frame = s
        .add_frame(
            &p1,
            frame_spec("World", [40.0, 40.0], [515.0, 300.0], 180_000_000.0),
        )
        .unwrap()
        .node
        .id
        .to_string();
    let rect = s
        .add_rect(
            &p1,
            RectSpec {
                name: Some("Box".into()),
                at_pt: [40.0, 700.0],
                size_pt: [20.0, 20.0],
                corner_pt: None,
                fill: None,
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let p2 = page(&mut s);
    let other = s
        .add_frame(&p2, frame_spec("Other", [40.0, 40.0], [200.0, 200.0], 1e8))
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, p1, frame, rect, other, layer_id)
}

fn spec(frame: &str) -> LegendSpec {
    LegendSpec {
        name: None,
        frame: frame.into(),
        at_pt: [40.0, 380.0],
        entries_policy: None,
        columns: None,
        max_height_pt: None,
        heading: Some("Population".into()),
        font: None,
        align: None,
        tracking_pt: None,
        fill: None,
        index: None,
    }
}

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn refusal(result: Result<impl std::fmt::Debug, SessionError>) -> ValidationProblem {
    match result {
        Err(SessionError::Validation(problems)) => problems[0].clone(),
        other => panic!("{other:?}"),
    }
}

fn labels(r: &LegendRecord) -> Vec<String> {
    r.layout
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .map(|e| e.label.clone())
        .collect()
}

/// A legend lists its frame's three rules; a style change through the
/// session's own style command adds a fourth, which the next read lists
/// and its undo takes away; the legend's stored node is untouched. Adding
/// and each edit are one undo step; a locked legend refuses edits.
#[test]
fn a_legend_follows_its_frames_styles_and_is_one_step_each() {
    let (mut s, p1, frame, _, _, layer) = session();
    let before = content(&s);
    let added = s.add_legend(&p1, spec(&frame)).unwrap();
    assert_eq!(s.undo_label(), Some("Add legend “Legend 1”"));
    let id = added.record.node.id.to_string();
    assert_eq!(added.frame_id.to_string(), frame);
    assert_eq!(
        labels(&added),
        [
            "Under 10 million",
            "10 to 100 million",
            "100 million or more"
        ]
    );
    let laid = added.layout.as_ref().unwrap();
    assert_eq!(laid.entries[2].id.rule_index, 2);
    assert_eq!(laid.entries[2].id.layer_id.to_string(), layer);
    assert!(added.warning.is_none());
    // The record's bounds are the laid-out box on the page.
    let [x0, y0, x1, y1] = added.record.bounds_pt;
    assert_eq!((x0, y0), (40.0, 380.0));
    assert!((x1 - 40.0 - laid.local_bounds_pt[2]).abs() < 1e-9);
    assert!((y1 - 380.0 - laid.local_bounds_pt[3]).abs() < 1e-9);

    let node = added.record.node.clone();
    s.set_style_json(&layer, &four_rules().to_string()).unwrap();
    let got = s.legend_get(&id).unwrap();
    assert_eq!(got.layout.as_ref().unwrap().entries.len(), 4);
    assert_eq!(labels(&got)[3], "No estimate");
    assert_eq!(got.record.node, node, "entries are never stored");
    s.undo().unwrap();
    assert_eq!(s.legend_get(&id).unwrap().layout.unwrap().entries.len(), 3);
    s.undo().unwrap();
    assert_eq!(content(&s), before, "one step adds it");
    s.redo().unwrap();
    assert_eq!(s.legend_get(&id).unwrap(), added);

    // Each edit is one step; the same again is no step.
    let revision = s.revision();
    let patch = LegendPatch {
        columns: Some(2),
        heading: Some(Some("  ".into())),
        entries_policy: Some(LegendPolicy::VisibleInFrame),
        ..LegendPatch::default()
    };
    assert!(s.set_legend(&id, patch.clone()).unwrap());
    assert_eq!(s.revision(), revision + 1);
    assert!(!s.set_legend(&id, patch).unwrap());
    let ArtKind::Legend {
        columns, heading, ..
    } = s.art_get(&id).unwrap().node.kind
    else {
        unreachable!()
    };
    assert_eq!((columns, heading), (2, None), "a blank heading is none");
    s.undo().unwrap();
    assert_eq!(s.legend_get(&id).unwrap(), added);
    s.set_art_locked(&id, true).unwrap();
    assert!(matches!(
        s.set_legend(
            &id,
            LegendPatch {
                columns: Some(3),
                ..LegendPatch::default()
            }
        ),
        Err(SessionError::Locked(_))
    ));
}

/// The link is a map frame on the legend's page: a rectangle, a frame on
/// another page and a missing id are refused at `/frame` with nothing
/// changed, as are values out of range; `art.node.set` refuses a legend's
/// own fields and a scale bar's read refuses a legend.
#[test]
fn a_link_must_be_a_map_frame_on_the_same_page_and_refusals_change_nothing() {
    let (mut s, p1, frame, rect, other, _) = session();
    let id = s
        .add_legend(&p1, spec(&frame))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let before = content(&s);
    let revision = s.revision();
    for bad in [
        &rect,
        &other,
        "nope",
        "00000000-0000-0000-0000-000000000000",
    ] {
        let p = refusal(s.add_legend(&p1, spec(bad)));
        assert_eq!(
            (p.path.as_str(), p.code.as_str()),
            ("/frame", "range"),
            "{bad}"
        );
        assert!(
            p.message.starts_with("a legend lists a map frame"),
            "{}",
            p.message
        );
        let p = refusal(s.set_legend(
            &id,
            LegendPatch {
                frame: Some(bad.to_string()),
                ..LegendPatch::default()
            },
        ));
        assert_eq!(p.path, "/frame");
    }
    for (patch, path) in [
        (
            LegendPatch {
                columns: Some(0),
                ..LegendPatch::default()
            },
            "/columns",
        ),
        (
            LegendPatch {
                max_height_pt: Some(Some(-4.0)),
                ..LegendPatch::default()
            },
            "/max_height_pt",
        ),
        (
            LegendPatch {
                tracking_pt: Some(f64::INFINITY),
                ..LegendPatch::default()
            },
            "/tracking_pt",
        ),
    ] {
        assert_eq!(refusal(s.set_legend(&id, patch)).path, path);
    }
    let p = refusal(s.add_legend(
        &p1,
        LegendSpec {
            columns: Some(9),
            ..spec(&frame)
        },
    ));
    assert_eq!(p.path, "/columns");
    let p = refusal(s.set_art(
        &id,
        ArtPatch {
            legend: Some(LegendChange {
                columns: Some(2),
                ..LegendChange::default()
            }),
            ..ArtPatch::default()
        },
    ));
    assert_eq!(p.path, "/legend");
    let p = refusal(s.set_art(
        &id,
        ArtPatch {
            linked_frame: Some(rect.parse().unwrap()),
            ..ArtPatch::default()
        },
    ));
    assert_eq!((p.path.as_str(), p.code.as_str()), ("/frame", "range"));
    assert!(p.message.starts_with("a legend lists"), "{}", p.message);
    let p = refusal(s.scale_bar_get(&id));
    assert_eq!((p.path.as_str(), p.code.as_str()), ("/art_id", "type"));
    let p = refusal(s.legend_get(&frame));
    assert_eq!((p.path.as_str(), p.code.as_str()), ("/art_id", "type"));
    // A scale is refused; a move and a turn are not.
    let p = refusal(s.set_art(
        &id,
        ArtPatch {
            transform: Some([2.0, 0.0, 0.0, 2.0, 40.0, 380.0]),
            ..ArtPatch::default()
        },
    ));
    assert_eq!(p.path, "/transform");
    assert_eq!(content(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);
    assert!(
        s.set_art(
            &id,
            ArtPatch {
                transform: Some([0.0, 1.0, -1.0, 0.0, 300.0, 380.0]),
                ..ArtPatch::default()
            },
        )
        .unwrap()
    );
}

/// Removing its frame needs the `linked` choice, as for a scale bar; a
/// legend whose frame went another way reads back with a warning.
#[test]
fn removing_a_linked_frame_offers_remove_or_retarget() {
    let (mut s, p1, frame, _, _, _) = session();
    let id = s
        .add_legend(&p1, spec(&frame))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let p = refusal(s.remove_art(&[&frame]));
    assert_eq!(p.code, "linked");
    assert!(p.message.contains(&id), "{}", p.message);
    let second = s
        .add_frame(
            &p1,
            frame_spec("Second", [40.0, 500.0], [200.0, 100.0], 1e8),
        )
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(
        s.remove_art_with(&[&frame], Some(LinkedArt::Retarget(second.clone())))
            .unwrap(),
        1
    );
    assert_eq!(s.legend_get(&id).unwrap().frame_id.to_string(), second);
    s.undo().unwrap();
    assert_eq!(
        s.remove_art_with(&[&frame], Some(LinkedArt::Remove))
            .unwrap(),
        2
    );
    assert!(s.legend_get(&id).is_err());
    s.undo().unwrap();
    // Dropped behind the session's back, the legend warns and lists nothing.
    let frame_id: ArtId = frame.parse().unwrap();
    s.project.pages[0].items.retain(|n| n.id != frame_id);
    let got = s.legend_get(&id).unwrap();
    assert_eq!(got.layout, None);
    assert!(got.warning.unwrap().contains("not on its page"));
}

#[test]
fn a_legend_survives_saving_and_reopening_the_package() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("p.bcarto");
    let (mut s, p1, frame, _, _, _) = session();
    // A package saves its layers' data, which the synthetic layer has not;
    // the Natural Earth acceptance saves one with entries.
    s.project.layers.clear();
    let added = s.add_legend(&p1, spec(&frame)).unwrap();
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    let got = reopened
        .legend_get(&added.record.node.id.to_string())
        .unwrap();
    assert_eq!(got, added);
}

/// A legend's hit test and selection box are its laid-out box.
#[test]
fn a_legend_is_hit_inside_its_laid_out_box() {
    let (mut s, p1, frame, _, _, _) = session();
    let added = s.add_legend(&p1, spec(&frame)).unwrap();
    let [x0, y0, x1, y1] = added.record.bounds_pt;
    let inside = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
    let hits = s.art_hit_scoped(&p1, inside, 0.0, None, false).unwrap();
    assert_eq!(hits.hits[0].art_id, added.record.node.id);
    let outside = [x1 + 5.0, y1 + 5.0];
    let hits = s.art_hit_scoped(&p1, outside, 0.0, None, false).unwrap();
    assert!(hits.hits.iter().all(|h| h.art_id != added.record.node.id));
}

fn natural_earth() -> Option<std::path::PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
    if !path.exists() {
        return None;
    }
    match carto_data::Database::open_in_memory() {
        Ok(_) => Some(path),
        Err(_) => None,
    }
}

fn export(s: &Session, page: &str, path: &Path, format: PageExportFormat) {
    let options = PageExportOptions {
        format,
        dpi: 150.0,
        ..PageExportOptions::default()
    };
    match s
        .export_page(page, path, &options, JobRequest::default(), &mut |_| true)
        .unwrap()
    {
        Started::New(_) => {}
        Started::Existing(record) => panic!("existing {record:?}"),
    }
}

/// The `data-name="<name>"` group of an SVG document.
fn named<'a, 'i>(doc: &'a roxmltree::Document<'i>, name: &str) -> roxmltree::Node<'a, 'i> {
    doc.descendants()
        .find(|n| n.has_tag_name("g") && n.attribute("data-name") == Some(name))
        .unwrap_or_else(|| panic!("no group named {name}"))
}

fn svg_legend(path: &Path) -> (Vec<String>, usize) {
    let text = std::fs::read_to_string(path).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    let legend = named(&doc, "Legend");
    let texts = legend
        .descendants()
        .filter(|n| n.has_tag_name("text"))
        .map(|n| {
            n.descendants()
                .filter(|d| d.is_text())
                .filter_map(|d| d.text())
                .collect::<String>()
        })
        .collect();
    let paths = legend
        .descendants()
        .filter(|n| n.has_tag_name("path"))
        .filter(|n| n.attribute("d").is_some_and(|d| !d.is_empty()))
        .count();
    (texts, paths)
}

/// The legend's group in a display list: its page group's item named
/// "Legend".
fn legend_group(dl: &carto_core::display_list::DisplayList) -> carto_core::display_list::Group {
    dl.root
        .items
        .iter()
        .find_map(|i| match i {
            carto_core::display_list::Item::Group(g) if g.name.as_deref() == Some("Legend") => {
                Some(g.clone())
            }
            _ => None,
        })
        .expect("a legend group")
}

/// #856's acceptance on Natural Earth (`make fixtures`): the 110 m countries
/// styled in three population classes give a legend of three samples;
/// `carto style set`'s path (`set_style_json`) adds a fourth rule and the
/// re-export lists four. The SVG export holds each sample's path geometry
/// and a `<text>` per label; the canvas compiles the same legend as the
/// export, and the exported PNG draws what that display list draws.
#[test]
fn natural_earth_countries_list_three_rules_then_four() {
    let Some(path) = natural_earth() else {
        eprintln!(
            "skipped natural_earth_countries_list_three_rules_then_four: run `make fixtures`"
        );
        return;
    };
    let mut s = Session::new("World");
    s.set_crs("EPSG:8857").unwrap();
    let layer = s.import_vector(&path, Some("countries")).unwrap().id;
    s.set_style_json(&layer, &three_rules().to_string())
        .unwrap();
    let page = page(&mut s);
    let frame = s
        .add_frame(
            &page,
            frame_spec("World", [40.0, 40.0], [515.0, 300.0], 180_000_000.0),
        )
        .unwrap()
        .node
        .id
        .to_string();
    let legend = s
        .add_legend(
            &page,
            LegendSpec {
                name: Some("Legend".into()),
                entries_policy: Some(LegendPolicy::VisibleInFrame),
                ..spec(&frame)
            },
        )
        .unwrap();
    let id = legend.record.node.id.to_string();
    assert_eq!(legend.layout.as_ref().unwrap().entries.len(), 3);
    assert!(legend.layout.as_ref().unwrap().diagnostics.is_empty());

    let dir = tempfile::tempdir().unwrap();
    let svg = dir.path().join("three.svg");
    export(&s, &page, &svg, PageExportFormat::Svg);
    let (texts, paths) = svg_legend(&svg);
    assert_eq!(
        texts,
        [
            "Population",
            "Under 10 million",
            "10 to 100 million",
            "100 million or more"
        ]
    );
    assert_eq!(paths, 3, "one sample path (fill and outline) per entry");

    // The canvas compiles the same legend as the export.
    let (page_id, canvas) = s.compile_canvas_page(&page).unwrap();
    let exported = compile_page_with(
        &s.project,
        s.db.as_ref(),
        page_id,
        &PageCompileOptions::default(),
        &s.export_scene_options(),
    )
    .unwrap();
    let group = legend_group(&canvas);
    assert_eq!(group, legend_group(&exported));
    assert_eq!(
        canvas
            .warnings
            .iter()
            .filter(|w| w.contains("legend"))
            .count(),
        0,
        "{:?}",
        canvas.warnings
    );

    // The PNG draws the legend's pixels as its display list does.
    let png = dir.path().join("three.png");
    export(&s, &page, &png, PageExportFormat::Png);
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let channels = info.color_type.samples();
    let scale = 150.0 / 72.0;
    let mut legend_only = carto_core::display_list::DisplayList {
        root: carto_core::display_list::Group::default(),
        warnings: Vec::new(),
    };
    legend_only
        .root
        .push(carto_core::display_list::Item::Group(group.clone()));
    let size = (info.width, info.height);
    let mut rgba = Vec::new();
    carto_render::render_tiled(
        &legend_only,
        scale,
        size,
        Some(carto_core::Color::WHITE),
        carto_render::DEFAULT_TILE,
        &mut |strip| {
            rgba.extend_from_slice(&strip.rgba);
            Ok(true)
        },
    )
    .unwrap();
    let [bx0, by0, bx1, by1] = legend.record.bounds_pt.map(|v| v * scale);
    let mut compared = 0;
    for y in (by0.floor() as u32)..(by1.ceil() as u32).min(info.height) {
        for x in (bx0.floor() as u32)..(bx1.ceil() as u32).min(info.width) {
            let i = (y * info.width + x) as usize;
            let png_px = &buf[i * channels..i * channels + 3];
            let dl_px = &rgba[i * 4..i * 4 + 3];
            assert_eq!(png_px, dl_px, "pixel {x},{y}");
            compared += 1;
        }
    }
    assert!(compared > 1000, "{compared}");

    // A fourth rule, and the re-export lists four.
    s.set_style_json(&layer, &four_rules().to_string()).unwrap();
    let got = s.legend_get(&id).unwrap();
    assert_eq!(got.layout.as_ref().unwrap().entries.len(), 4);
    let svg = dir.path().join("four.svg");
    export(&s, &page, &svg, PageExportFormat::Svg);
    let (texts, paths) = svg_legend(&svg);
    assert_eq!(texts.len(), 5);
    assert_eq!(texts[4], "No estimate");
    assert_eq!(paths, 4);

    // Saved and reopened, it lists the same four.
    let package = dir.path().join("world.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.legend_get(&id).unwrap(), got);
}

/// The label and swatch must be linked in the exported page. Checking for
/// the right set of colours alone would miss a palette shifted by one row.
fn check_class_swatch(doc: &roxmltree::Document<'_>, label: &str, hex: &str) {
    let fill = named(doc, label)
        .descendants()
        .find_map(|n| n.attribute("fill"))
        .unwrap();
    if let Some(id) = fill.strip_prefix("url(#").and_then(|s| s.strip_suffix(')')) {
        let gradient = doc
            .descendants()
            .find(|n| n.attribute("id") == Some(id))
            .unwrap();
        let stops: Vec<_> = gradient
            .children()
            .filter_map(|n| n.attribute("stop-color"))
            .collect();
        assert_eq!(stops, [hex, hex], "{label}");
    } else {
        assert_eq!(fill, hex, "{label}");
    }
}

/// Small synthetic chips with native codes. The reference rows are from
/// USGS LSDS-2103 Table 2-2 and the Copernicus CORINE v20 100 m class table.
#[test]
fn land_cover_local_editions_keep_codes_swatches_and_credits_across_save_and_export() {
    let _offline = carto_data::http::NetworkDenied::enter();
    check_local_cover(
        "worldcover.map-2021-v200",
        [-105., 40.],
        "© ESA WorldCover project 2021 / Contains modified Copernicus Sentinel data (2021) processed by ESA WorldCover consortium",
        [
            (10, "#006400", "Tree cover"),
            (30, "#ffff4c", "Grassland"),
            (50, "#fa0000", "Built-up"),
            (80, "#0064c8", "Permanent water bodies"),
        ],
    );
    check_local_cover(
        "annual-nlcd.conus-2023",
        [-105., 40.],
        "USGS Annual NLCD Collection 1.0, 2023 (CONUS). https://doi.org/10.5066/P94UXNTS",
        [
            (11, "#466b9f", "Open Water"),
            (31, "#b3ac9f", "Barren Land (Rock/Sand/Clay)"),
            (41, "#68ab5f", "Deciduous Forest"),
            (95, "#6c9fb8", "Emergent Herbaceous Wetlands"),
        ],
    );
    check_local_cover(
        "corine.clc-2018",
        [10., 50.],
        "CORINE 2018 (EEA). Generated using European Union's Copernicus Land Monitoring Service information. https://doi.org/10.2909/960998c1-1870-4e82-8051-6485205ebbac",
        [
            (111, "#e6004d", "Continuous urban fabric"),
            (
                243,
                "#e6cc4d",
                "Land principally occupied by agriculture, with significant areas of natural vegetation",
            ),
            (311, "#80ff00", "Broad-leaved forest"),
            (523, "#e6f2ff", "Sea and ocean"),
        ],
    );
}

fn check_local_cover(
    edition: &str,
    center: [f64; 2],
    credit: &str,
    samples: [(u16, &str, &str); 4],
) {
    use carto_core::raster_preparation::{
        RasterPrecision, RasterRequest, RasterSampling, RasterScaling,
    };
    use gdal::{Dataset, DriverManager, raster::Buffer, spatial_ref::SpatialRef};

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("chip.tif");
    let codes = samples.map(|s| s.0);
    let step = 1. / 256.;
    let origin = [center[0] - step, center[1] + step];
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<u16, _>(&src, 2, 2, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
        .unwrap();
    ds.set_geo_transform(&[origin[0], step, 0., origin[1], 0., -step])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write((0, 0), (2, 2), &mut Buffer::new((2, 2), codes.to_vec()))
        .unwrap();
    ds.close().unwrap();
    let check_codes = |path: &Path| {
        let ds = Dataset::open(path).unwrap();
        assert_eq!(ds.raster_count(), 1);
        let raw = ds.rasterband(1).unwrap().read_band_as::<u16>().unwrap();
        assert_eq!(raw.data(), &codes);
    };

    let mut s = Session::new("Class maps");
    s.set_crs("EPSG:4326").unwrap();
    let chip = crate::LocalCover::prepare(&src, edition, s.revision(), Default::default()).unwrap();
    let layer = s
        .add_local_cover(chip.confirm_print_terms().unwrap())
        .unwrap()
        .id;
    let id = layer.parse().unwrap();
    std::fs::remove_file(src).unwrap();
    let page = page(&mut s);
    let mut frame = frame_spec("Map", [40., 40.], [120., 100.], 50_000.);
    frame.center = Some(center);
    let frame = s.add_frame(&page, frame).unwrap().node.id.to_string();
    let legend = s
        .add_legend(
            &page,
            LegendSpec {
                name: Some("Legend".into()),
                at_pt: [40., 160.],
                heading: None,
                ..spec(&frame)
            },
        )
        .unwrap();
    let art = legend.record.node.id.to_string();
    assert!(
        s.require_print_rights(s.project(), &s.project().pages[0])
            .is_err(),
        "print still requires a visible credit"
    );
    let mut attribution = crate::art::attribution_tests::spec();
    attribution.font = carto_core::art::FontSpec::new("Helvetica", 6.);
    s.add_attribution(&page, attribution).unwrap();

    let verify = |session: &Session| {
        let layer = session.project().layer(id).unwrap();
        let source = session.layer_source(&id.to_string()).unwrap().unwrap();
        assert_eq!(source.snapshot.dataset_id, edition);
        assert_eq!(source.attribution_text.as_deref(), Some(credit));
        use carto_catalog::UseDecision::{Conditional, Unknown};
        let rights = source.snapshot.edition_rights(session.catalog());
        assert_eq!(rights.printing, Conditional);
        assert_eq!(
            (rights.embedding, rights.redistribution),
            (Unknown, Unknown)
        );
        let mut changed = source.snapshot.clone();
        changed.class_legend.as_mut().unwrap().classes[0].1 = "#ffffff".into();
        assert_eq!(changed.edition_rights(session.catalog()).printing, Unknown);
        let mut changed = source.snapshot.clone();
        changed.licence.publication = None;
        assert_eq!(changed.edition_rights(session.catalog()).printing, Unknown);
        let mut changed = source.snapshot.clone();
        changed.plan_id = "0".repeat(64);
        assert_eq!(changed.edition_rights(session.catalog()).printing, Unknown);
        let legend = carto_core::raster_style::class_legend(layer).unwrap();
        assert_eq!(legend.dataset_id, edition);
        let carto_core::LayerKind::Raster { source, style } = &layer.kind else {
            panic!("expected a raster")
        };
        assert_eq!(Some(style), legend.style().as_ref());
        check_codes(
            &carto_data::xyz::raster_file_path(source, session.raster_package_dir()).unwrap(),
        );
        let labels = labels(&session.legend_get(&art).unwrap());
        for (code, hex, name) in samples {
            assert!(legend.classes.contains(&(code, hex.into(), name.into())));
            assert!(labels.contains(&format!("{code} · {name}")));
        }
    };
    verify(&s);
    let package = dir.path().join("cover.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&package).unwrap();
    verify(&reopened);
    let preflight = reopened
        .preflight_run(&crate::PreflightRequest {
            profile: crate::PreflightProfile::Proof,
            scope: crate::PreflightScope::Document,
            output_intent: None,
            effect_dpi: None,
            include_bleed: false,
        })
        .unwrap();
    assert!(
        !preflight
            .findings
            .iter()
            .any(|f| f.code == crate::FindingCode::Attribution
                && f.severity == crate::FindingSeverity::Error),
        "{:?}",
        preflight.findings
    );

    let svg = dir.path().join("edition.svg");
    export(&reopened, &page, &svg, PageExportFormat::Svg);
    let text = std::fs::read_to_string(&svg).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    let (texts, _) = svg_legend(&svg);
    for (code, hex, name) in samples {
        let label = format!("{code} · {name}");
        assert!(texts.contains(&label));
        check_class_swatch(&doc, &label, hex);
    }
    assert!(
        doc.descendants()
            .filter(|n| n.has_tag_name("text"))
            .any(|n| {
                n.descendants()
                    .filter(|d| d.is_text())
                    .filter_map(|d| d.text())
                    .collect::<String>()
                    == credit
            })
    );

    // A raw GIS export is independent of the page rendering. In particular,
    // a byte-sized result cannot represent the full CORINE legend.
    let mut request = RasterRequest {
        source: id,
        name: "Raw classes".into(),
        bands: vec![1],
        target_epsg: 4326,
        origin,
        resolution: [step, step],
        size: [2, 2],
        polygon: None,
        categorical: true,
        resampling: Some(RasterSampling::Nearest),
        datatype: RasterPrecision::UInt8,
        scaling: RasterScaling::Preserve,
        nodata: 0.,
        write_mask: true,
    };
    if edition == "corine.clc-2018" {
        assert!(reopened.raster_estimate(request.clone()).is_err());
        request.datatype = RasterPrecision::Int16;
    }
    let preview = reopened
        .raster_preview(request, Default::default())
        .unwrap();
    let prepared = reopened.raster_apply(preview, Default::default()).unwrap();
    let exported = dir.path().join("classes.tif");
    reopened
        .export_prepared_raster(prepared, &exported)
        .unwrap();
    check_codes(&exported);
}

#[test]
fn controlled_legend_label_respects_scope_stop_revision_and_undo() {
    use crate::{InvokeRequest, Outcome};
    let (mut s, page, frame, _, _, _) = session();
    let legend = s.add_legend(&page, spec(&frame)).unwrap();
    let id = legend.record.node.id.to_string();
    let rows = s.legend_overrides(&id).unwrap();
    let request = InvokeRequest::new(
        "page.legend_override.apply",
        serde_json::json!({
            "art_id":id,"expected_revision":rows.revision,
            "action":{"op":"set","entry_id":rows.list.entries[0].entry_id,"label":"Park boundary"}
        }),
    );
    let document = s.document_id().to_string();
    let preview = s
        .begin_agent_run_scoped(&document, Some(vec!["page.legend.get".into()]), true)
        .unwrap();
    let full = s.begin_agent_run(&document).unwrap();
    let before = content(&s);
    assert!(matches!(
        s.invoke_agent_controlled(&preview, request.clone()),
        Outcome::Unavailable { .. }
    ));
    assert_eq!(content(&s), before);
    assert!(s.invoke_agent_controlled(&full, request.clone()).is_ok());
    assert_eq!(s.revision(), rows.revision + 1);
    assert_eq!(labels(&s.legend_get(&id).unwrap())[0], "Park boundary");
    assert!(!s.invoke_agent_controlled(&full, request.clone()).is_ok());
    full.stop();
    assert!(matches!(
        s.invoke_agent_controlled(&full, request),
        Outcome::Cancelled { .. }
    ));
    s.undo().unwrap();
    assert_eq!(content(&s), before);
}

#[test]
fn manual_legend_entries_follow_their_rule_or_require_reconciliation() {
    use crate::LegendOverrideAction::{Reconcile, Reorder, Set};
    let (mut s, page, frame, _, _, layer) = session();
    let id = s
        .add_legend(&page, spec(&frame))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let rows = s.legend_overrides(&id).unwrap().list.entries;
    let (a, b, c) = (
        rows[0].entry_id.clone(),
        rows[1].entry_id.clone(),
        rows[2].entry_id.clone(),
    );
    let rev = s.revision();
    let rename = Set {
        entry_id: a.clone(),
        label: Some(Some("Contour, 50 m".into())),
        hidden: None,
    };
    assert!(s.edit_legend_override(&id, rev, rename.clone()).unwrap());
    let saved = content(&s);
    assert!(s.edit_legend_override(&id, rev, rename.clone()).is_err());
    assert!(!s.edit_legend_override(&id, s.revision(), rename).unwrap());
    assert_eq!(content(&s), saved);
    s.edit_legend_override(
        &id,
        s.revision(),
        Reorder {
            entry_ids: vec![c.clone(), a.clone(), b.clone()],
        },
    )
    .unwrap();
    s.edit_legend_override(
        &id,
        s.revision(),
        Set {
            entry_id: c.clone(),
            hidden: Some(true),
            label: None,
        },
    )
    .unwrap();
    assert_eq!(
        labels(&s.legend_get(&id).unwrap()),
        vec!["Contour, 50 m".to_string(), b.rule_name.clone()]
    );
    let before = content(&s);
    let mut style = three_rules();
    style["rules"][0]["name"] = serde_json::json!("Renamed rule");
    s.set_style_json(&layer, &style.to_string()).unwrap();
    assert_eq!(labels(&s.legend_get(&id).unwrap())[0], "Contour, 50 m");
    style["rules"].as_array_mut().unwrap().remove(0);
    s.set_style_json(&layer, &style.to_string()).unwrap();
    assert_eq!(
        labels(&s.legend_get(&id).unwrap()),
        vec![b.rule_name.clone()]
    );
    let orphan = s.legend_overrides(&id).unwrap().list.orphans;
    assert_eq!(orphan.len(), 1);
    let key = *orphan.keys().next().unwrap();
    assert_eq!(orphan[&key].label.as_deref(), Some("Contour, 50 m"));
    let mut reopened = Session::new("Reopened");
    reopened
        .load_project_json(&s.project_json().unwrap())
        .unwrap();
    assert_eq!(reopened.legend_overrides(&id).unwrap().list.orphans, orphan);
    let after_remove = content(&s);
    s.edit_legend_override(
        &id,
        s.revision(),
        Reconcile {
            override_id: key,
            entry_id: None,
        },
    )
    .unwrap();
    assert!(s.legend_overrides(&id).unwrap().list.orphans.is_empty());
    s.undo().unwrap();
    assert_eq!(content(&s), after_remove);
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    s.redo().unwrap();
    assert_eq!(labels(&s.legend_get(&id).unwrap())[0], "Contour, 50 m");
}

#[test]
fn thematic_compatible_legend_edits_survive_recalculation_and_round_trip() {
    let (mut session, _dir, layer) = crate::capabilities::conformance::session_with_layer();
    let page = page(&mut session);
    let frame = session
        .add_frame(
            &page,
            frame_spec("Area", [40., 40.], [515., 300.], 180_000_000.),
        )
        .unwrap()
        .node
        .id;
    let legend = session
        .add_legend(&page, spec(&frame.to_string()))
        .unwrap()
        .record
        .node
        .id;
    let id = legend.to_string();
    let mut recipe:carto_core::thematic::ThematicSpec=serde_json::from_value(serde_json::json!({
        "value_sql":"name","method":"categorical","classes":3,"units":"","low":"#abc","high":"#456","null_color":"#999","invalid_color":"#ccc"
    })).unwrap();
    let first = session.thematic_preview(&layer, recipe.clone()).unwrap();
    assert_eq!(first.affected_legends, [legend]);
    session.thematic_apply(&layer, first.review).unwrap();
    let entry = session.legend_overrides(&id).unwrap().list.entries[0]
        .entry_id
        .clone();
    session
        .edit_legend_override(
            &id,
            session.revision(),
            crate::LegendOverrideAction::Set {
                entry_id: entry,
                label: Some(Some("Manual category".into())),
                hidden: None,
            },
        )
        .unwrap();
    recipe.reverse = true;
    let second = session.thematic_preview(&layer, recipe).unwrap();
    assert_eq!(second.membership_changes, Some(0));
    session.thematic_apply(&layer, second.review).unwrap();
    assert_eq!(
        labels(&session.legend_get(&id).unwrap())[0],
        "Manual category"
    );
    let mut reopened = Session::new("Reopened");
    reopened
        .load_project_json(&session.project_json().unwrap())
        .unwrap();
    assert_eq!(
        labels(&reopened.legend_get(&id).unwrap())[0],
        "Manual category"
    );
}

#[test]
fn magnitude_review_probe_and_legend_survive_refresh() {
    use crate::capabilities::conformance::invoke_approved;
    use crate::{InvokeRequest, LegendOverrideAction, Outcome};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("magnitude.geojson");
    let features:Vec<_>=[1,4,100].into_iter().map(|n|json!({"type":"Feature","properties":{"n":n},"geometry":{"type":"Point","coordinates":[1,2]}})).collect();
    std::fs::write(
        &path,
        json!({"type":"FeatureCollection","features":features}).to_string(),
    )
    .unwrap();
    let mut s = Session::new("Magnitudes");
    let layer = s.import_vector(&path, None).unwrap().id;
    let p = page(&mut s);
    let frame = s
        .add_frame(
            &p,
            frame_spec("Map", [40., 40.], [515., 300.], 180_000_000.),
        )
        .unwrap()
        .node
        .id;
    let legend = s
        .add_legend(&p, spec(&frame.to_string()))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let mut recipe:carto_core::thematic::ThematicSpec=serde_json::from_value(json!({
        "value_sql":"n","method":"manual","classes":2,"breaks":[4],"units":"people",
        "low":"#abc","high":"#456","null_color":"#999","invalid_color":"#ccc",
        "size":{"reference_value":4,"reference_pt":6,"minimum_pt":1,"maximum_pt":12,"samples":[1,4],"decimals":0}
    })).unwrap();
    let preview = s.thematic_preview(&layer, recipe.clone()).unwrap();
    let native = s
        .capture_thematic(&layer, recipe.clone())
        .unwrap()
        .prepare(Default::default())
        .unwrap();
    assert_eq!(&preview, native.preview());
    assert_eq!(preview.sizes.as_ref().unwrap().capped, 1);
    let applied = invoke_approved(
        &mut s,
        InvokeRequest::new(
            "style.thematic.apply",
            json!({"layer_id":layer,"review":preview.review}),
        ),
    );
    assert!(
        matches!(applied, Outcome::Success { .. }),
        "{}",
        applied.to_json()
    );
    let before = s.revision();
    let probe = json!({"values":[1,4,null,-1,100]});
    let expected = s
        .thematic_sizes(&layer, serde_json::from_value(probe.clone()).unwrap())
        .unwrap();
    let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
        "style.thematic.query_sizes",
        json!({"layer_id":layer,"probe":probe}),
    )) else {
        panic!("probe refused");
    };
    assert_eq!(result, serde_json::to_value(&expected).unwrap());
    assert_eq!(expected.entries[0].diameter_pt, 6.);
    assert_eq!(expected.entries[1].diameter_pt, 12.);
    assert_eq!(s.revision(), before);
    let entries = s.legend_overrides(&legend).unwrap().list.entries;
    assert_eq!(entries[1].source_label, "4 people");
    let first = entries[0].entry_id.clone();
    let second = entries[1].entry_id.clone();
    s.edit_legend_override(
        &legend,
        s.revision(),
        LegendOverrideAction::Set {
            entry_id: first.clone(),
            label: Some(Some("Custom label".into())),
            hidden: None,
        },
    )
    .unwrap();
    s.edit_legend_override(
        &legend,
        s.revision(),
        LegendOverrideAction::Reorder {
            entry_ids: vec![
                second.clone(),
                first.clone(),
                entries[2].entry_id.clone(),
                entries[3].entry_id.clone(),
            ],
        },
    )
    .unwrap();
    let fixed = s.style(&layer).unwrap();
    s.set_column(&layer, "n", "n * 2").unwrap();
    assert_eq!(s.style(&layer).unwrap(), fixed);
    recipe.reverse = true;
    let recalculated = s.thematic_preview(&layer, recipe.clone()).unwrap();
    assert!(
        recalculated
            .sizes
            .as_ref()
            .unwrap()
            .warnings
            .iter()
            .any(|w| w.contains("outside"))
    );
    s.thematic_apply(&layer, recalculated.review).unwrap();
    assert_eq!(labels(&s.legend_get(&legend).unwrap())[1], "Custom label");
    s.undo().unwrap();
    assert_eq!(s.style(&layer).unwrap(), fixed);
    s.redo().unwrap();
    let package = dir.path().join("Magnitudes.bcarto");
    s.save_package(&package).unwrap();
    let mut reopened = Session::open_package(&package).unwrap();
    let record = reopened.legend_overrides(&legend).unwrap();
    assert_eq!(record.list.entries[0].entry_id, second);
    assert_eq!(record.list.entries[1].entry_id, first);
    assert_eq!(record.list.entries[1].label, "Custom label");
    assert_eq!(
        reopened
            .thematic_inspect(&layer)
            .unwrap()
            .binding
            .unwrap()
            .spec,
        recipe
    );
    let stale = reopened.thematic_preview(&layer, recipe.clone()).unwrap();
    reopened.set_layer_locked(&layer, true).unwrap();
    assert!(reopened.thematic_apply(&layer, stale.review).is_err());
    let locked = reopened.thematic_preview(&layer, recipe).unwrap();
    assert!(reopened.thematic_apply(&layer, locked.review).is_err());
}
