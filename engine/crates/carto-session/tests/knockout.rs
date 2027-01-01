//! Physical road-band and lower-layer label controls for #897.
use carto_core::{
    Bbox, Color, LabelOverride,
    display_list::{DisplayList, Group, Item, Path, PathItem, Stroke},
};
use carto_render::{
    PictureKeys, SampleDepth, ViewTransform, Viewport, build_scene,
    metal::{MetalRenderer, offscreen::Offscreen},
    raster::render_export_tile,
    render_rgba,
};
use carto_session::Session;
use serde_json::{Value, json};
use std::path::Path as FilePath;

const WATER: [u8; 4] = [38, 115, 179, 255];
const GROUND: [u8; 4] = [217, 150, 56, 255];
const LATER: [u8; 4] = [34, 122, 54, 255];

fn rect(x: f32, y: f32, w: f32, h: f32) -> Path {
    Path::polygon(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
}

fn fill(path: Path, rgba: [u8; 4]) -> Item {
    Item::Path(PathItem {
        path,
        fill: Some(Color::rgb(rgba[0], rgba[1], rgba[2]).into()),
        stroke: None,
        feature: None,
    })
}

fn road_band(isolated: bool) -> DisplayList {
    let bounds = rect(0., 0., 72., 72.);
    let erase = Group {
        knockout: true,
        items: vec![Item::Path(PathItem {
            path: Path::polyline(&[[0., 36.], [72., 36.]]),
            fill: None,
            stroke: Some(Stroke::new(Color::BLACK, 4.)),
            feature: None,
        })],
        ..Default::default()
    };
    let nested = Group {
        id: Some("road-overlay".into()),
        items: vec![Item::Group(erase)],
        ..Default::default()
    };
    let water = Group {
        clip: isolated.then(|| bounds.clone()),
        items: vec![
            fill(bounds.clone(), WATER),
            Item::Group(nested),
            fill(rect(40., 31., 9., 10.), LATER),
        ],
        ..Default::default()
    };
    DisplayList {
        root: Group {
            items: vec![fill(bounds, GROUND), Item::Group(water)],
            ..Default::default()
        },
        ..Default::default()
    }
}

fn pixel(data: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = (4 * (y * width + x)) as usize;
    data[offset..offset + 4].try_into().unwrap()
}

// Integral pixel footprints strictly inside or outside the hard band use
// the #839 alpha tolerance. Fractionally covered edge pixels are excluded.
fn check_band(data: &[u8], dpi: u32, isolated: bool, matte: Option<Color>) {
    let scale = dpi as f64 / 72.;
    let x = (18. * scale) as u32;
    let mid = (36. * scale) as u32;
    let alpha_bound = carto_testkit::tolerance::Tolerance::HardEdgeAlpha.bound();
    for y in 0..dpi {
        let inside = (y as f64) >= 34. * scale && (y + 1) as f64 <= 38. * scale;
        let outside = (y + 1) as f64 <= 34. * scale || y as f64 >= 38. * scale;
        if !(inside || outside) {
            continue;
        }
        let expected = if outside {
            WATER
        } else if isolated {
            GROUND
        } else if let Some(c) = matte {
            [c.r, c.g, c.b, c.a]
        } else {
            [0; 4]
        };
        let actual = pixel(data, dpi, x, y);
        assert!(
            f64::from(actual[3].abs_diff(expected[3])) <= alpha_bound,
            "alpha at {dpi} dpi, y={y}, isolated={isolated}, matte={matte:?}: {actual:?}, expected {expected:?}"
        );
        if expected[3] == 255 {
            assert_eq!(actual, expected, "y={y}");
        }
    }
    assert_eq!(
        pixel(data, dpi, (44. * scale) as u32, mid),
        LATER,
        "later mark at {dpi} dpi"
    );
}

#[test]
fn cpu_knockout_respects_the_four_point_band_at_each_export_resolution() {
    let control = carto_terrain::TerrainReadControl::new(64 << 20).unwrap();
    for dpi in [150, 300, 600] {
        let scale = dpi as f64 / 72.;
        for isolated in [false, true] {
            let dl = road_band(isolated);
            for matte in [None, Some(Color::rgb(241, 237, 228))] {
                let tile = render_export_tile(
                    &dl,
                    [0, 0, dpi, dpi],
                    [scale; 2],
                    matte,
                    SampleDepth::Eight,
                    &control,
                )
                .unwrap();
                check_band(&tile.rgba, dpi, isolated, matte);
            }
        }
    }
}

#[test]
fn metal_knockout_matches_four_point_band_in_direct_and_cached_picture_frames() {
    let Some(gpu) = Offscreen::for_test(
        "metal_knockout_matches_four_point_band_in_direct_and_cached_picture_frames",
    ) else {
        return;
    };
    for dpi in [150, 300, 600] {
        let texture = gpu.texture(dpi, dpi);
        let target = gpu.target(&texture);
        let mut renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
        let transform = ViewTransform::IDENTITY.then_scale(dpi as f64 / 72.);
        for isolated in [false, true] {
            let dl = road_band(isolated);
            let keys = PictureKeys {
                scene: 897_000 + u64::from(isolated),
                layers: [("road-overlay".into(), 897_u64)].into(),
            };
            for matte in [None, Some(Color::rgb(241, 237, 228))] {
                for cache in [None, Some(&keys), Some(&keys)] {
                    unsafe { renderer.render_scene(&target, &dl, cache, matte, transform) }
                        .unwrap();
                    check_band(&gpu.read_rgba(&texture), dpi, isolated, matte);
                }
            }
        }
    }
}

fn import(session: &mut Session, dir: &FilePath, name: &str, features: Vec<Value>) -> String {
    let file = dir.join(format!("{name}.geojson"));
    std::fs::write(
        &file,
        json!({"type":"FeatureCollection","features":features}).to_string(),
    )
    .unwrap();
    session.import_vector(&file, Some(name)).unwrap().id
}
fn feature(geometry: Value, properties: Value) -> Value {
    json!({"type":"Feature","properties":properties,"geometry":geometry})
}
fn style(layers: Vec<Value>) -> Value {
    json!({"rules":[{"name":"Cartographic symbols","symbol":{"layers":layers}}]})
}
fn knockout(width: Value) -> Value {
    json!({"type":"knockout","width_pt":width,"feather_pt":0.0})
}
fn scene(s: &Session) -> DisplayList {
    build_scene(
        s.database().unwrap(),
        s.project(),
        &Viewport::fit(Bbox::new(0., 0., 1., 1.), 72, 72),
    )
    .unwrap()
}

#[test]
fn knockout_geometry_and_sql_widths_validate_before_publication_and_survive_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = Session::new("Knockout dimensions");
    s.set_crs("EPSG:4326").unwrap();
    let lines = import(
        &mut s,
        tmp.path(),
        "roads",
        [2, 5, 0]
            .into_iter()
            .map(|width| {
                let y = 0.1 + f64::from(width) / 10.;
                feature(
                    json!({"type":"LineString","coordinates":[[0.,y],[1.,y]]}),
                    json!({"width":width}),
                )
            })
            .collect(),
    );
    let points = import(
        &mut s,
        tmp.path(),
        "places",
        vec![feature(
            json!({"type":"Point","coordinates":[0.5,0.5]}),
            json!({}),
        )],
    );
    let polygon = import(
        &mut s,
        tmp.path(),
        "lake",
        vec![feature(
            json!({"type":"Polygon","coordinates":[[[0.,0.],[1.,0.],[1.,1.],[0.,1.],[0.,0.]]]}),
            json!({}),
        )],
    );
    let zero = style(vec![knockout(json!(0.))]).to_string();
    let before = s.project_json().unwrap();
    for (id, width) in [
        (&lines, json!(0.)),
        (&points, json!(4.)),
        (&lines, json!(-1.)),
    ] {
        assert!(
            s.set_style_json(id, &style(vec![knockout(width)]).to_string())
                .is_err()
        );
        assert_eq!(s.project_json().unwrap(), before);
    }
    s.set_style_json(&polygon, &zero).unwrap();
    let old = s.style_json(&lines).unwrap();
    let sql = style(vec![knockout(json!({"sql":"width * 2.0"}))]);
    let schema = serde_json::to_value(carto_core::schema::style()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&sql));
    let mut typo = sql.clone();
    typo["rules"][0]["symbol"]["layers"][0]["feathers_pt"] = json!(1.);
    assert!(!validator.is_valid(&typo));
    s.set_layer_locked(&lines, true).unwrap();
    assert!(s.set_style_json(&lines, &sql.to_string()).is_err());
    s.set_layer_locked(&lines, false).unwrap();
    s.set_style_json(&lines, &sql.to_string()).unwrap();
    let saved = s.style_json(&lines).unwrap();
    s.undo().unwrap();
    assert_eq!(s.style_json(&lines).unwrap(), old);
    s.redo().unwrap();
    assert_eq!(s.style_json(&lines).unwrap(), saved);
    let package = tmp.path().join("Roads.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.style_json(&lines).unwrap(), saved);
    let dl = scene(&reopened);
    fn marks(group: &Group, out: &mut Vec<(String, i64, Option<f32>)>) {
        for item in &group.items {
            match item {
                Item::Group(g) => marks(g, out),
                Item::Path(path) if group.knockout => {
                    let source = path.feature.expect("source identity on knockout");
                    out.push((
                        source.layer.to_string(),
                        source.feature_id,
                        path.stroke.as_ref().map(|stroke| stroke.width),
                    ));
                    assert_eq!(path.fill.is_some(), path.stroke.is_none());
                }
                _ => {}
            }
        }
    }
    let mut marks_found = Vec::new();
    marks(&dl.root, &mut marks_found);
    let mut widths: Vec<_> = marks_found
        .iter()
        .filter(|p| p.0 == lines)
        .map(|p| (p.1, p.2))
        .collect();
    widths.sort_by_key(|(feature, _)| *feature);
    assert_eq!(widths, vec![(0, Some(4.)), (1, Some(10.))]);
    assert!(
        marks_found.contains(&(polygon, 0, None)),
        "zero-width polygon erases its interior"
    );
    assert!(
        dl.warnings
            .iter()
            .any(|w| w.contains("knockout") && w.contains("1 feature")),
        "{:?}",
        dl.warnings
    );
}

#[test]
fn unrepresentable_positive_knockout_width_never_becomes_a_filled_polygon() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = Session::new("Knockout range");
    s.set_crs("EPSG:4326").unwrap();
    let area = import(
        &mut s,
        tmp.path(),
        "Study area",
        vec![feature(
            json!({"type":"Polygon","coordinates":[[[0.1,0.1],[0.9,0.1],[0.9,0.9],[0.1,0.9],[0.1,0.1]]]}),
            json!({}),
        )],
    );
    for value in [1e-60, 1e100] {
        let before = s.project_json().unwrap();
        assert!(
            s.set_style_json(&area, &style(vec![knockout(json!(value))]).to_string())
                .is_err()
        );
        assert_eq!(s.project_json().unwrap(), before);

        let expr = format!("CAST({value:e} AS DOUBLE)");
        s.set_style_json(
            &area,
            &style(vec![knockout(json!({"sql":expr}))]).to_string(),
        )
        .unwrap();
        let dl = scene(&s);
        assert!(
            !dl.root.contains_knockout(),
            "invalid SQL width {value:e} emitted geometry"
        );
        assert!(
            dl.warnings.iter().any(|w| w.contains("knockout width")),
            "{:?}",
            dl.warnings
        );
    }
    for value in [0.0, 4.0] {
        s.set_style_json(&area, &style(vec![knockout(json!(value))]).to_string())
            .unwrap();
        assert!(scene(&s).root.contains_knockout());
    }

    // A document may have been authored outside the inspector/set-style
    // path. The same unsupported input must never become a destructive fill.
    let package = tmp.path().join("External.bcarto");
    s.save_package(&package).unwrap();
    assert!(
        scene(&Session::open_package(&package).unwrap())
            .root
            .contains_knockout()
    );
    let path = package.join("project.json");
    carto_testkit::unstamp_fixture(&package);
    let mut external: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let width = "/layers/0/style/rules/0/symbol/layers/0/width_pt";
    assert_eq!(external.pointer(width), Some(&json!(4.0)));
    for value in [1e-60, 1e100] {
        *external.pointer_mut(width).unwrap() = json!(value);
        std::fs::write(&path, serde_json::to_vec(&external).unwrap()).unwrap();
        match Session::open_package(&package) {
            Ok(s) => {
                let dl = scene(&s);
                assert!(
                    !dl.root.contains_knockout(),
                    "invalid stored width {value:e} emitted an eraser"
                );
                assert!(
                    dl.warnings.iter().any(|w| w.contains("knockout")),
                    "{:?}",
                    dl.warnings
                );
            }
            Err(error) => assert!(
                error.to_string().to_lowercase().contains("knockout"),
                "{error}"
            ),
        }
    }
}

#[test]
fn knockout_only_polygon_honors_explicit_label_obstacles_on_canvas_and_export() {
    use carto_render::{
        export_admission::ExportSceneAdmission,
        scene::{build_export_scene, placed_label_groups},
    };
    use std::sync::Arc;

    let tmp = tempfile::tempdir().unwrap();
    let mut s = Session::new("Explicit label obstacles");
    s.set_crs("EPSG:4326").unwrap();
    let mask = import(
        &mut s,
        tmp.path(),
        "Area",
        vec![feature(
            json!({"type":"Polygon","coordinates":[[[0.,0.],[1.,0.],[1.,1.],[0.,1.],[0.,0.]]]}),
            json!({}),
        )],
    );
    let point = import(
        &mut s,
        tmp.path(),
        "Sites",
        vec![feature(
            json!({"type":"Point","coordinates":[0.5,0.5]}),
            json!({}),
        )],
    );
    s.set_style_json(
        &point,
        &style(vec![
            json!({"type":"label","text":"A","size":9.,"color":"#000000"}),
        ])
        .to_string(),
    )
    .unwrap();
    s.move_layer(&point, None, 1).unwrap();
    let vp = Viewport::fit(Bbox::new(0., 0., 1., 1.), 72, 72);
    for (obstacle, should_place) in [
        (json!(false), true),
        (json!("outline"), true),
        (json!(true), false),
    ] {
        let mut rules = style(vec![knockout(json!(0.))]);
        rules["obstacle"] = obstacle.clone();
        s.set_style_json(&mask, &rules.to_string()).unwrap();
        let control = carto_terrain::TerrainReadControl::new(64 << 20).unwrap();
        let export = build_export_scene(
            s.database(),
            s.project(),
            &vp,
            Default::default(),
            Arc::new(ExportSceneAdmission::new(control, 16 << 20)),
        )
        .unwrap();
        for (path, dl) in [("canvas", scene(&s)), ("bounded export", export)] {
            assert!(dl.root.contains_knockout());
            assert_eq!(
                !placed_label_groups(&dl.root).is_empty(),
                should_place,
                "{path}, obstacle {obstacle}, warnings {:?}",
                dl.warnings
            );
        }
    }
}

#[test]
fn later_road_erases_the_water_label_that_precedes_it_in_map_order() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = Session::new("Water with overlaid road");
    s.set_crs("EPSG:4326").unwrap();
    let water = import(
        &mut s,
        tmp.path(),
        "water",
        vec![feature(
            json!({"type":"Polygon","coordinates":[[[0.,0.],[1.,0.],[1.,1.],[0.,1.],[0.,0.]]]}),
            json!({"name":"Lake"}),
        )],
    );
    s.set_style_json(
        &water,
        &style(vec![
            json!({"type":"fill","color":"#2673b3"}),
            json!({"type":"label","text":{"sql":"name"},"size":14.0,"color":"#000000"}),
        ])
        .to_string(),
    )
    .unwrap();
    // A pinned native label fixes its anchor in map coordinates and preserves
    // its feature ID. Count glyphs in the actual before frame, independent
    // of font rasterization.
    let anchor = LabelOverride {
        position: Some([0.5, 0.44]),
        ..Default::default()
    };
    s.set_label_override(&water, 0, anchor.clone()).unwrap();
    let before = render_rgba(&scene(&s), 72, 72, None).unwrap();
    let mut inside = Vec::new();
    let mut outside = Vec::new();
    for y in 1..71 {
        for x in 1..71 {
            let [r, g, b, a] = pixel(&before, 72, x, y);
            if a == 255 && r.max(g).max(b) < 32 {
                if (35..=36).contains(&y) {
                    inside.push((x, y))
                }
                if !(33..=38).contains(&y) {
                    outside.push((x, y))
                }
            }
        }
    }
    assert!(
        !inside.is_empty() && !outside.is_empty(),
        "glyph fixture must straddle the road"
    );
    // An intervening ordinary fill used to sit below the global label pass.
    // It must stay below surviving glyphs when the road is introduced.
    let fill_layer = import(
        &mut s,
        tmp.path(),
        "unlabelled overlay",
        vec![feature(
            json!({"type":"Polygon","coordinates":[[[0.,0.],[1.,0.],[1.,1.],[0.,1.],[0.,0.]]]}),
            json!({}),
        )],
    );
    s.set_style_json(
        &fill_layer,
        &style(vec![json!({"type":"fill", "color":"#2673b3"})]).to_string(),
    )
    .unwrap();
    s.move_layer(&fill_layer, None, 1).unwrap();
    let road = import(
        &mut s,
        tmp.path(),
        "crossing",
        vec![feature(
            json!({"type":"LineString","coordinates":[[0.,0.5],[1.,0.5]]}),
            json!({}),
        )],
    );
    s.move_layer(&road, None, 2).unwrap();
    s.set_style_json(&road, &style(vec![knockout(json!(4.))]).to_string())
        .unwrap();
    let dl = scene(&s);
    for matte in [None, Some(Color::WHITE)] {
        let actual = render_rgba(&dl, 72, 72, matte).unwrap();
        let blank = if matte.is_some() { [255; 4] } else { [0; 4] };
        for &(x, y) in &inside {
            assert_eq!(
                pixel(&actual, 72, x, y),
                blank,
                "glyph beneath road at {x},{y}"
            );
        }
        for &(x, y) in &outside {
            assert_eq!(
                pixel(&actual, 72, x, y),
                pixel(&before, 72, x, y),
                "uncovered glyph at {x},{y}"
            );
        }
    }
    // The native label hit test consumes the last settled canvas frame.
    if let Some(gpu) = Offscreen::for_test("knockout_lower_label_canvas_hit_target") {
        let texture = gpu.texture(72, 72);
        let target = gpu.target(&texture);
        for _ in 0..2 {
            // SAFETY: this GPU, queue and texture outlive both submissions.
            unsafe {
                s.render_into_texture(
                    &target,
                    1.0,
                    Bbox::new(0., 0., 1., 1.),
                    carto_session::FrameKind::Settled,
                )
            }
            .unwrap();
            s.wait_for_scene();
        }
        assert!(!s.last_frame_was_stale());
        let labels = s.placed_labels();
        assert!(
            labels.iter().any(|l| l.layer_id == water
                && l.feature_id == 0
                && l.text == "Lake"
                && l.overridden),
            "partially erased labels retain their native hit target: {labels:?}"
        );
    }
    assert_eq!(
        s.label_overrides(&water).unwrap(),
        vec![(0, anchor.clone())]
    );
    s.set_label_override(
        &water,
        0,
        LabelOverride {
            hidden: true,
            ..anchor
        },
    )
    .unwrap();
    let hidden = render_rgba(&scene(&s), 72, 72, None).unwrap();
    for (x, y) in outside {
        assert_eq!(
            pixel(&hidden, 72, x, y),
            WATER,
            "hidden by original source feature ID"
        );
    }
}
