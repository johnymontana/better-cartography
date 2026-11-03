use super::*;
use resvg::{tiny_skia, usvg};

const WATER: Color = Color::rgba(0, 85, 204, 255);
const GREEN: Color = Color::rgba(24, 170, 80, 255);

fn rect(x: f32, y: f32, w: f32, h: f32, color: Color) -> Item {
    Item::Path(PathItem {
        path: Path::polygon(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]]),
        fill: Some(color.into()),
        stroke: None,
        feature: None,
    })
}

fn knockout(item: Item) -> Group {
    Group {
        knockout: true,
        items: vec![item],
        ..Default::default()
    }
}

fn band() -> Group {
    knockout(Item::Path(PathItem {
        path: Path::polyline(&[[19., 1.], [19., 31.]]),
        fill: None,
        stroke: Some(Stroke::new(Color::BLACK, 4.)),
        feature: None,
    }))
}

fn page() -> DisplayList {
    let roads = Group {
        name: Some("Roads".into()),
        id: Some("roads".into()),
        transform: [1., 0., 0., 1., 5., 0.],
        items: vec![
            rect(12., 5., 12., 12., Color::rgba(210, 0, 20, 180)),
            Item::Group(band()),
            rect(16., 19., 6., 6., GREEN),
        ],
        ..Default::default()
    };
    DisplayList {
        root: Group {
            items: vec![rect(0., 0., 48., 32., WATER), Item::Group(roads)],
            ..Default::default()
        },
        ..Default::default()
    }
}

fn render(svg: &str, width: u32, height: u32) -> Vec<u8> {
    let tree = usvg::Tree::from_str(svg, &Default::default()).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
    let scale = tiny_skia::Transform::from_scale(
        width as f32 / tree.size().width(),
        height as f32 / tree.size().height(),
    );
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    pixels[offset..offset + 4].try_into().unwrap()
}

#[test]
fn svg_knockout_band_matches_png_at_print_dpis_and_shows_the_opaque_matte() {
    let dl = page();
    for bg in [None, Some(Color::rgb(241, 237, 228))] {
        let svg = write_svg(&dl, 48, 32, bg, &SvgOptions::default())
            .unwrap()
            .svg;
        let tree = roxmltree::Document::parse(&svg).unwrap();
        assert_eq!(
            tree.descendants()
                .filter(|n| n.attribute("id") == Some("layer-roads"))
                .count(),
            1
        );
        assert!(svg.contains("<mask"));
        for dpi in [150., 300., 600.] {
            let scale = dpi / 72.0_f32;
            let w = (48. * scale).round() as u32;
            let h = (32. * scale).round() as u32;
            let mut cpu = dl.clone();
            cpu.root.transform = [w as f32 / 48., 0., 0., h as f32 / 32., 0., 0.];
            let png = crate::raster::render_rgba(&cpu, w, h, bg).unwrap();
            let svg_pixels = render(&svg, w, h);
            let hole = bg.map_or([0; 4], |c| [c.r, c.g, c.b, c.a]);
            // Samples wholly inside/outside the physical band have known alpha.
            // The line's two fractional boundary pixels are renderer-dependent.
            let sx = f64::from(w) / 48.;
            let row = (4. * f64::from(h) / 32.) as u32;
            for x in 0..w {
                let left = f64::from(x);
                let right = f64::from(x + 1);
                let expected = if left >= 22. * sx && right <= 26. * sx {
                    hole
                } else if right <= 22. * sx || left >= 26. * sx {
                    [0, 85, 204, 255]
                } else {
                    continue;
                };
                assert_eq!(
                    pixel(&svg_pixels, w, x, row),
                    expected,
                    "SVG {dpi} dpi band x={x}"
                );
            }
            for (x, y, expected) in [
                (24., 10., hole),
                (21., 4., [0, 85, 204, 255]),
                (27., 4., [0, 85, 204, 255]),
                (24., 22., [24, 170, 80, 255]),
            ] {
                let x = (x / 48. * f64::from(w)) as u32;
                let y = (y / 32. * f64::from(h)) as u32;
                assert_eq!(
                    pixel(&svg_pixels, w, x, y),
                    expected,
                    "{dpi} dpi at {x},{y}"
                );
                assert_eq!(pixel(&png, w, x, y), expected, "PNG at {x},{y}");
            }
        }
    }
}

#[test]
fn svg_multiply_after_knockout_composites_before_the_page_matte() {
    let cyan = Color::rgb(0, 255, 255);
    let yellow = Color::rgb(255, 255, 0);
    let mut dl = DisplayList::default();
    dl.root.items = vec![
        rect(0., 0., 20., 12., WATER),
        Item::Group(knockout(rect(4., 0., 12., 12., Color::BLACK))),
        Item::Group(Group {
            blend: carto_core::display_list::BlendMode::Multiply,
            items: vec![rect(0., 4., 20., 4., cyan)],
            ..Default::default()
        }),
    ];
    let svg = write_svg(&dl, 20, 12, Some(yellow), &Default::default())
        .unwrap()
        .svg;
    // Numeric reader control: without the root isolation, multiply sees the
    // yellow matte through the hole and incorrectly turns the cyan stripe green.
    let exposed = svg.replace("style=\"isolation:isolate\"", "");
    assert_eq!(
        pixel(&render(&exposed, 20, 12), 20, 10, 6),
        [0, 255, 0, 255]
    );
    let actual = render(&svg, 20, 12);
    let cpu = crate::raster::render_rgba(&dl, 20, 12, Some(yellow)).unwrap();
    for (x, y, expected) in [
        (10, 6, [0, 255, 255, 255]),
        (10, 2, [255, 255, 0, 255]),
        (2, 6, [0, 85, 204, 255]),
    ] {
        assert_eq!(pixel(&actual, 20, x, y), expected);
        assert_eq!(pixel(&cpu, 20, x, y), expected);
    }
}

#[test]
fn multiply_keeps_the_page_matte_when_only_an_isolated_child_has_a_knockout() {
    let yellow = Color::rgb(255, 255, 0);
    let mut dl = DisplayList::default();
    dl.root.items = vec![
        Item::Group(Group {
            opacity: 0.5,
            items: vec![
                rect(0., 0., 20., 12., WATER),
                Item::Group(knockout(rect(4., 0., 12., 12., Color::BLACK))),
            ],
            ..Default::default()
        }),
        Item::Group(Group {
            blend: carto_core::display_list::BlendMode::Multiply,
            items: vec![rect(0., 4., 20., 4., Color::rgb(0, 255, 255))],
            ..Default::default()
        }),
    ];
    let svg = write_svg(&dl, 20, 12, Some(yellow), &Default::default())
        .unwrap()
        .svg;
    let actual = render(&svg, 20, 12);
    let cpu = crate::raster::render_rgba(&dl, 20, 12, Some(yellow)).unwrap();
    for (x, y, expected) in [(10, 6, [0, 255, 0, 255]), (10, 2, [255, 255, 0, 255])] {
        assert_eq!(pixel(&actual, 20, x, y), expected);
        assert_eq!(pixel(&cpu, 20, x, y), expected);
    }
}

#[test]
fn svg_knockout_respects_local_isolation_feather_and_draw_order() {
    let mut erase = knockout(rect(5., 3., 10., 14., Color::rgba(250, 20, 100, 128)));
    erase.effects.push(Effect::Blur { sigma: 0.75 });
    let nested = Group {
        opacity: 0.5,
        items: vec![
            rect(0., 0., 20., 20., Color::WHITE),
            Item::Group(erase),
            rect(7., 9., 6., 3., GREEN),
        ],
        ..Default::default()
    };
    let mut dl = DisplayList::default();
    dl.root.items = vec![rect(0., 0., 20., 20., WATER), Item::Group(nested)];
    let svg = write_svg(&dl, 20, 20, None, &Default::default())
        .unwrap()
        .svg;
    assert_eq!(
        svg,
        write_svg(&dl, 20, 20, None, &Default::default())
            .unwrap()
            .svg
    );
    let pixels = render(&svg, 20, 20);
    let png = crate::raster::render_rgba(&dl, 20, 20, None).unwrap();
    // Un-erased white at 50%, then 50% alpha eraser over the same source;
    // the outside blue stays opaque. Feather transitions between both.
    let full = pixel(&pixels, 20, 1, 6);
    let feather = pixel(&pixels, 20, 5, 6);
    let middle = pixel(&pixels, 20, 10, 6);
    assert!(middle[0] < feather[0] && feather[0] < full[0]);
    assert!(full[0].abs_diff(128) <= 1 && middle[0].abs_diff(64) <= 1);
    for (x, y) in [(1, 6), (10, 6), (10, 10)] {
        let actual = pixel(&pixels, 20, x, y);
        let expected = pixel(&png, 20, x, y);
        assert_eq!(actual[3], 255);
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
            "{actual:?} vs {expected:?}"
        );
    }
}

#[test]
fn svg_multiple_markers_act_on_the_composited_prefix_in_paint_order() {
    let erase = |x, w| Item::Group(knockout(rect(x, 0., w, 8., Color::rgba(0, 0, 0, 128))));
    let mut dl = DisplayList::default();
    dl.root.items = vec![
        rect(0., 0., 18., 8., WATER),
        Item::Group(Group {
            transform: [1., 0., 0., 1., 2., 0.],
            items: vec![
                rect(0., 0., 12., 8., Color::WHITE),
                erase(0., 10.),
                erase(2., 6.),
                rect(6., 0., 4., 8., GREEN),
            ],
            ..Default::default()
        }),
        erase(10., 4.),
    ];
    let svg = write_svg(&dl, 18, 8, None, &Default::default())
        .unwrap()
        .svg;
    let pixels = render(&svg, 18, 8);
    let expected = crate::raster::render_rgba(&dl, 18, 8, None).unwrap();
    // Two adjacent 50% erasers combine to 75% removal. A later paint
    // restores full opacity before a separate eraser cuts it back again.
    for (x, alpha) in [(1, 255), (3, 127), (5, 63), (9, 255), (11, 127), (13, 127)] {
        let actual = pixel(&pixels, 18, x, 3);
        assert!(actual[3].abs_diff(alpha) <= 1, "x={x}: {actual:?}");
        assert!(
            actual
                .iter()
                .zip(pixel(&expected, 18, x, 3))
                .all(|(a, b)| a.abs_diff(b) <= 2),
            "x={x}"
        );
    }
}

#[test]
fn svg_stream_knockout_erases_earlier_terrain_and_keeps_the_following_feature() {
    let mut scene = page();
    scene.root.items[0] = Item::Group(Group {
        id: Some("streamed-terrain".into()),
        ..Default::default()
    });
    let control = carto_terrain::TerrainReadControl::new(32 << 20).unwrap();
    let admission = std::sync::Arc::new(crate::export_admission::ExportSceneAdmission::new(
        control.clone(),
        8 << 20,
    ));
    let mut body = Vec::new();
    let mut seen = 0;
    let mut svg = write_svg_stream_header(
        &scene,
        [48., 32.],
        None,
        &Default::default(),
        SvgStream {
            body: &mut body,
            image: &mut |_| Ok(()),
            check: &mut || Ok(()),
            terrain: &mut |group, emit| {
                if group.id.as_deref() == Some("streamed-terrain") {
                    seen += 1;
                    emit(&rect(0., 0., 48., 32., WATER))?;
                }
                Ok(())
            },
            control,
            admission,
        },
    )
    .unwrap();
    assert_eq!(seen, 1);
    svg.push_str(std::str::from_utf8(&body).unwrap());
    svg.push_str("</svg>");
    let expected = write_svg(&page(), 48, 32, None, &Default::default())
        .unwrap()
        .svg;
    assert_eq!(render(&svg, 48, 32), render(&expected, 48, 32));
}

#[test]
fn svg_reader_rejects_unbounded_nesting_of_vector_erasers() {
    // Model the exact prefix wrappers that an alternating feature stack would
    // generate without admission. Give usvg room for its recursive depth check.
    let xml = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><defs><mask id="cut"><rect width="4" height="4" fill="white"/></mask></defs>{}<rect width="4" height="4"/>{}</svg>"##,
        r##"<g mask="url(#cut)">"##.repeat(2048),
        "</g>".repeat(2048)
    );
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let error = usvg::Tree::from_str(&xml, &Default::default())
                .err()
                .unwrap();
            assert!(matches!(error, usvg::Error::ParsingFailed(_)), "{error}");
            assert!(error.to_string().contains("nodes limit"), "{error}");
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn svg_dense_road_layer_refuses_deep_feature_order_and_renders_with_symbol_levels() {
    use crate::scene::{Viewport, build_scene};
    use carto_core::{Bbox, Crs, Layer, LayerKind, Project, VectorSource, VectorStyle};
    use serde_json::json;
    let db = carto_data::Database::open_in_memory().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let roads = tmp.path().join("roads.geojson");
    let mut features = Vec::new();
    for row in 0..32 {
        for column in 0..64 {
            let x = f64::from(column * 8);
            let y = f64::from(row * 8 + 4) / 512.;
            features.push(
                json!({"type":"Feature","properties":{},"geometry":{"type":"LineString",
                "coordinates":[[(x + 1.) / 512., y], [(x + 7.) / 512., y]]}}),
            );
        }
    }
    std::fs::write(
        &roads,
        serde_json::to_vec(&json!({"type":"FeatureCollection","features":features})).unwrap(),
    )
    .unwrap();
    db.import_vector(&roads, "roads").unwrap();
    let style = VectorStyle::from_json(r##"{"rules":[{"name":"road casing","symbol":{"layers":[
            {"type":"knockout","width_pt":6,"feather_pt":0},{"type":"stroke","color":"#18aa50","width":2}
        ]}}]}"##).unwrap();
    let mut project = Project::new("Dense road network");
    project.crs = Crs::WGS84;
    project.layers.push(Layer::vector(
        "Roads",
        VectorSource::Table {
            table: "roads".into(),
            geometry_column: "geom".into(),
            crs: Crs::WGS84,
            derived: None,
        },
        style,
    ));
    let vp = Viewport::fit(Bbox::new(0., 0., 1., 0.5), 512, 256);
    let scene = |p: &Project| {
        let mut dl = build_scene(&db, p, &vp).unwrap();
        dl.root.items.insert(0, rect(0., 0., 512., 256., WATER));
        dl
    };
    let err = write_svg(&scene(&project), 512, 256, None, &Default::default())
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("nested knockout masks") && err.contains("Symbol Levels"),
        "{err}"
    );
    let LayerKind::Vector { style, .. } = &mut project.layers[0].kind else {
        unreachable!()
    };
    assert!(
        !style.symbol_levels,
        "refusal did not change the road symbol"
    );
    style.symbol_levels = true;
    let dl = scene(&project);
    let svg = write_svg(&dl, 512, 256, None, &Default::default())
        .unwrap()
        .svg;
    let tree = roxmltree::Document::parse(&svg).unwrap();
    assert_eq!(
        tree.descendants()
            .filter(|n| n.has_tag_name("mask"))
            .count(),
        1
    );
    assert_eq!(
        tree.descendants()
            .filter(|n| n.has_tag_name("path"))
            .count(),
        4097
    );
    assert!(
        !svg.contains("<image"),
        "the 2,048 roads and casings remain vectors"
    );
    let out = render(&svg, 512, 256);
    let png = crate::raster::render_rgba(&dl, 512, 256, None).unwrap();
    for y in (4..256).step_by(8) {
        for x in (4..512).step_by(8) {
            for (sample_y, rgba) in [
                (y, [24, 170, 80, 255]),
                (y + 1, [0; 4]),
                (y + 3, [0, 85, 204, 255]),
            ] {
                assert_eq!(pixel(&out, 512, x, sample_y), rgba, "SVG at {x},{sample_y}");
                assert_eq!(pixel(&png, 512, x, sample_y), rgba, "PNG at {x},{sample_y}");
            }
        }
    }
}
