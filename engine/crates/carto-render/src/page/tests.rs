//! The page compiler against ADR 0015: positions, transforms, bleed and
//! order, and the same physical rectangle drawn by the raster and SVG
//! backends at any DPI.
use carto_core::Project;
use carto_core::art::{
    Appearance, ArtKind, ArtNode, IDENTITY, PT_PER_MM, Page, PageId, PageSize, Paint, Stroke,
};
use carto_core::display_list::{IDENTITY_TRANSFORM, Item, PathCmd};
use carto_core::style::Color;

use super::*;

const RED: Color = Color::rgb(0xcc, 0x33, 0x33);

/// #837's acceptance rectangle: 50 × 30 mm at (20 mm, 20 mm), filled red.
fn rect_at(x_mm: f64, y_mm: f64) -> ArtNode {
    let mut node = ArtNode::new(
        "Box",
        ArtKind::Rect {
            w: 50.0 * PT_PER_MM,
            h: 30.0 * PT_PER_MM,
            corner: 0.0,
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, x_mm * PT_PER_MM, y_mm * PT_PER_MM];
    node.appearance = Appearance::fill(Paint::solid(RED));
    node
}

fn project_with(page: Page) -> (Project, PageId) {
    let mut project = Project::new("Pages");
    let id = page.id;
    project.pages.push(page);
    (project, id)
}

fn a4_with(items: Vec<ArtNode>) -> (Project, PageId) {
    let mut page = Page::new("Sheet", PageSize::A4.size_pt(false));
    page.items = items;
    project_with(page)
}

fn groups(dl: &DisplayList) -> Vec<&Group> {
    dl.root
        .items
        .iter()
        .map(|i| match i {
            Item::Group(g) => g,
            other => panic!("not a group: {other:?}"),
        })
        .collect()
}

#[test]
fn each_visible_node_is_a_group_under_its_transform_bottom_first() {
    let mut hidden = rect_at(0.0, 0.0);
    hidden.visible = false;
    let mut bare = rect_at(1.0, 1.0);
    bare.appearance = Appearance::none();
    let mut top = rect_at(100.0, 150.0);
    top.name = "Top".into();
    let (project, page) = a4_with(vec![rect_at(20.0, 20.0), hidden, bare, top]);
    let dl = compile_page(&project, None, page, &PageCompileOptions::default()).unwrap();
    assert_eq!(dl.root.transform, IDENTITY_TRANSFORM);
    let g = groups(&dl);
    assert_eq!(g.len(), 2, "hidden and unpainted nodes are left out");
    assert_eq!(g[0].name.as_deref(), Some("Box"));
    assert_eq!(g[1].name.as_deref(), Some("Top"));
    let e = (20.0 * PT_PER_MM) as f32;
    assert_eq!(g[0].transform, [1.0, 0.0, 0.0, 1.0, e, e]);
    let Item::Path(path) = &g[0].items[0] else {
        panic!("not a path");
    };
    // The geometry stays in the node's own space.
    let [_, _, w, h] = path.path.bounds().unwrap();
    assert!((f64::from(w) - 50.0 * PT_PER_MM).abs() < 1e-4);
    assert!((f64::from(h) - 30.0 * PT_PER_MM).abs() < 1e-4);
    assert_eq!(path.path.commands[0], PathCmd::MoveTo([0.0, 0.0]));
}

#[test]
fn a_blank_page_is_an_empty_list_and_a_missing_page_is_refused() {
    let (project, page) = a4_with(Vec::new());
    let dl = compile_page(&project, None, page, &PageCompileOptions::default()).unwrap();
    assert!(dl.root.items.is_empty());
    let missing = PageId::new();
    assert_eq!(
        compile_page(&project, None, missing, &PageCompileOptions::default()),
        Err(PageCompileError::PageNotFound(missing))
    );
}

#[test]
fn bleed_moves_the_page_into_the_media_box() {
    let mut page = Page::new("Sheet", [600.0, 800.0]);
    page.bleed_pt = 9.0;
    page.items.push(rect_at(0.0, 0.0));
    let (project, id) = project_with(page.clone());
    assert_eq!(output_box(&page, false), [0.0, 0.0, 600.0, 800.0]);
    assert_eq!(output_box(&page, true), [-9.0, -9.0, 609.0, 809.0]);
    assert_eq!(output_size(&page, true), [618.0, 818.0]);
    let trim = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
    assert_eq!(trim.root.transform, IDENTITY_TRANSFORM);
    let media = compile_page(
        &project,
        None,
        id,
        &PageCompileOptions {
            include_bleed: true,
        },
    )
    .unwrap();
    assert_eq!(media.root.transform, [1.0, 0.0, 0.0, 1.0, 9.0, 9.0]);
    assert_eq!(media.root.items, trim.root.items);
}

#[test]
fn an_undrawable_node_names_itself_and_its_field() {
    // Built past validation, as a hand-edited file or a future command
    // could: #922's review gap, a linear part that overflows f32.
    let mut node = rect_at(0.0, 0.0);
    node.transform = [1e150, 0.0, 0.0, 1e-150, 0.0, 0.0];
    let id = node.id;
    let (project, page) = a4_with(vec![node]);
    let error = compile_page(&project, None, page, &PageCompileOptions::default()).unwrap_err();
    let PageCompileError::Art {
        id: refused,
        name,
        field,
        message,
    } = &error
    else {
        panic!("{error}");
    };
    assert_eq!((*refused, name.as_str(), *field), (id, "Box", "transform"));
    assert!(message.contains("scales"), "{message}");
    assert!(error.to_string().contains(&id.to_string()), "{error}");
    // A hidden node is not drawn, so it does not stop the page.
    let mut project = project;
    project.pages[0].items[0].visible = false;
    assert!(compile_page(&project, None, page, &PageCompileOptions::default()).is_ok());
}

/// The rectangle's pixel columns and rows that are mostly red: its extent in
/// device pixels, `[x0, y0, x1, y1)`.
fn red_extent(rgba: &[u8], width: u32, height: u32) -> [u32; 4] {
    let red = |x: u32, y: u32| {
        let i = ((y * width + x) * 4) as usize;
        rgba[i] > 150 && rgba[i + 1] < 120 && rgba[i + 2] < 120
    };
    let mut extent = [u32::MAX, u32::MAX, 0, 0];
    for y in 0..height {
        for x in 0..width {
            if red(x, y) {
                extent = [
                    extent[0].min(x),
                    extent[1].min(y),
                    extent[2].max(x + 1),
                    extent[3].max(y + 1),
                ];
            }
        }
    }
    extent
}

#[test]
fn the_rectangle_keeps_its_physical_size_and_position_at_every_dpi() {
    // A page 60 × 40 mm keeps the test small; the rect is 50 × 30 mm at
    // (5 mm, 5 mm), so its edges fall on whole pixels at none of the DPIs.
    let mut page = Page::new("Small", [60.0 * PT_PER_MM, 40.0 * PT_PER_MM]);
    page.items.push(rect_at(5.0, 5.0));
    let (project, id) = project_with(page.clone());
    let dl = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
    let [w_pt, h_pt] = output_size(&page, false);
    for dpi in [72.0, 150.0, 300.0, 600.0] {
        let scale = dpi / 72.0;
        let (w, h) = ((w_pt * scale).round() as u32, (h_pt * scale).round() as u32);
        let mut rgba = Vec::new();
        crate::render_tiled(&dl, scale, (w, h), Some(Color::WHITE), 4096, &mut |s| {
            rgba.extend_from_slice(&s.rgba);
            Ok(true)
        })
        .unwrap();
        let [x0, y0, x1, y1] = red_extent(&rgba, w, h);
        // Pixel edges are within one pixel of the exact physical edges, so
        // the extent in points converges as the pixels get smaller.
        let px = |mm: f64| mm * PT_PER_MM * scale;
        for (got, want) in [(x0, px(5.0)), (y0, px(5.0)), (x1, px(55.0)), (y1, px(35.0))] {
            assert!(
                (f64::from(got) - want).abs() <= 1.0,
                "{dpi} dpi: edge at {got} px, expected {want:.3} px"
            );
        }
    }
}

#[test]
fn the_svg_is_in_points_and_identical_at_any_dpi() {
    let mut node = rect_at(20.0, 20.0);
    node.appearance = node
        .appearance
        .with_stroke(Some(Stroke::solid(Color::BLACK, 0.5)));
    let (project, id) = a4_with(vec![node]);
    let dl = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
    let [w, h] = output_size(project.page(id).unwrap(), false);
    let opts = crate::SvgOptions {
        unit: crate::SvgUnit::Mm,
        precision: 4,
        ..Default::default()
    };
    let svg = crate::svg::write_svg_page(&dl, [w, h], Some(Color::WHITE), &opts)
        .unwrap()
        .svg;
    assert!(
        svg.contains("width=\"210mm\" height=\"297mm\" viewBox=\"0 0 595.2756 841.8898\""),
        "{svg}"
    );
    assert!(
        svg.contains("transform=\"matrix(1 0 0 1 56.6929 56.6929)\""),
        "{svg}"
    );
    assert!(
        svg.contains("d=\"M0 0L141.7323 0L141.7323 85.0394L0 85.0394Z\""),
        "{svg}"
    );
    assert!(svg.contains("stroke-width=\"0.5\""), "{svg}");
    // Nothing in the SVG depends on a resolution.
    assert!(!svg.contains("dpi"));
    assert_eq!(IDENTITY, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
}

#[test]
fn artwork_gradient_and_pattern_remain_in_page_space_under_a_scaled_node() {
    use carto_core::art::surface_paint::SurfacePaint;
    use carto_core::display_list::{PaintTransform, PatternOrigin};
    use serde_json::json;

    let mut node = ArtNode::new(
        "Bank",
        ArtKind::Rect {
            w: 40.,
            h: 30.,
            corner: 0.,
        },
    );
    node.transform = [1.5, 0., 0., 0.75, 10., 5.];
    let mut assets = carto_core::Assets::new();
    assets.add("stripe.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#fff"/><rect width="2" height="4" fill="#000"/></svg>"##.to_vec()).unwrap();
    let gradient = json!({"type":"gradient","shape":"linear","units":"page","start":[10,5],"end":[70,5],"stops":[{"offset":0,"color":"#000000"},{"offset":1,"color":"#ffffff"}]});
    let pattern = json!({"type":"pattern","asset":"stripe.svg","scale":2,"origin_pt":[10,5],"rotation_deg":90});
    let mut warnings = vec![];
    for (source, test_gradient) in [(gradient, true), (pattern, false)] {
        let surface: SurfacePaint = serde_json::from_value(source).unwrap();
        surface.validate().unwrap();
        node.appearance = Appearance::fill(Paint::from_surface(surface));
        let g = shape_group(&node, &node.transform, &assets, &mut warnings).unwrap();
        let Item::Path(path) = &g.items[0] else {
            panic!("shape path")
        };
        let fill = path.fill.as_ref().unwrap();
        if test_gradient {
            assert!(matches!(
                fill.gradient.as_ref().unwrap().units,
                carto_core::display_list::GradientUnits::TransformedPoints(_)
            ));
        } else {
            let placed = fill.pattern.as_ref().unwrap();
            let PatternOrigin::Placed(t) = placed.origin else {
                panic!("pattern has no placement")
            };
            // +90° in page space, hence the x-axis of the tile points down.
            let m = t.matrix();
            assert!(m[0].abs() < 1e-6 && (m[1] - 1. / 0.75).abs() < 1e-6);
            assert_ne!(t, PaintTransform::new(IDENTITY_TRANSFORM));
        }
        let mut dl = DisplayList::default();
        dl.root.push(Item::Group(g));
        let rgba = crate::raster::render_rgba(&dl, 80, 40, Some(Color::WHITE)).unwrap();
        let at = |x: usize, y: usize| rgba[(y * 80 + x) * 4];
        let svg = crate::svg::write_svg(&dl, 80, 40, None, &Default::default())
            .unwrap()
            .svg;
        if let Some((pdf, _)) =
            crate::pdf::tests::poppler_and_raster("artwork_paint_placement", &dl, [80, 40])
        {
            let controls = if test_gradient {
                [(11, 12), (40, 12), (68, 12)]
            } else {
                [(24, 7), (24, 11), (36, 11)]
            };
            for (x, y) in controls {
                assert!(
                    at(x, y).abs_diff(pdf[(y * 80 + x) * 4]) < 12,
                    "PDF placement at ({x},{y}) differs from Skia"
                );
            }
        }
        if test_gradient {
            assert!(at(11, 12) < 14 && (121..136).contains(&at(40, 12)) && at(68, 12) > 237);
            assert!(svg.contains("gradientTransform="));
        } else {
            assert!(svg.contains("patternTransform="));
            assert!(
                at(24, 7) < 20 && at(24, 11) > 235,
                "the 4 pt stripes repeat vertically"
            );
            assert_eq!(at(24, 11), at(36, 11));
        }
    }
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn artwork_gradient_uses_tight_cubic_bounds_for_linear_and_radial_paint() {
    use carto_core::art::path::parse_svg_d;
    use resvg::{tiny_skia, usvg};
    let mut node = ArtNode::new(
        "Cubic arch",
        ArtKind::Path {
            subpaths: parse_svg_d("M0 0 C0 100 100 100 100 0 Z").unwrap(),
            fill_rule: Default::default(),
        },
    );
    assert_eq!(node.object_paint_to_local(), [100., 0., 0., 75., 0., 0.]);
    for shape in ["linear", "radial"] {
        let start = if shape == "linear" {
            [0.5, 0.]
        } else {
            [0.5, 0.5]
        };
        let surface = serde_json::from_value(serde_json::json!({
            "type":"gradient","shape":shape,"units":"object","start":start,"end":[0.5,1.0],
            "stops":[{"offset":0,"color":"#ffffff"},{"offset":1,"color":"#000000"}]
        }))
        .unwrap();
        node.appearance = Appearance::fill(Paint::from_surface(surface));
        let group = shape_group(&node, &IDENTITY, &Default::default(), &mut Vec::new()).unwrap();
        let mut list = DisplayList::default();
        list.root.push(Item::Group(group));
        let raster = crate::raster::render_rgba(&list, 100, 80, Some(Color::WHITE)).unwrap();
        let svg = crate::svg::write_svg(&list, 100, 80, None, &Default::default())
            .unwrap()
            .svg;
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
        let mut svg_pixels = tiny_skia::Pixmap::new(100, 80).unwrap();
        resvg::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut svg_pixels.as_mut(),
        );
        let pdf = crate::pdf::tests::poppler_and_raster("cubic_artwork_paint", &list, [100, 80]);
        for (x, y) in [(50usize, 70usize), (85, 37), (50, 38)] {
            let fraction = [(x as f64 + 0.5) / 100., (y as f64 + 0.5) / 75.];
            let t = if shape == "linear" {
                fraction[1]
            } else {
                2. * (fraction[0] - 0.5).hypot(fraction[1] - 0.5)
            };
            let expected = (255. * (1. - t.clamp(0., 1.))).round() as u8;
            let i = (y * 100 + x) * 4;
            for (backend, v) in [("Skia", raster[i]), ("SVG", svg_pixels.data()[i])] {
                assert!(
                    v.abs_diff(expected) <= 4,
                    "{backend} {shape} ({x},{y}) expected {expected}, got {v}"
                );
            }
            if let Some((pixels, _)) = &pdf {
                assert!(
                    pixels[i].abs_diff(expected) <= 6,
                    "PDF {shape} ({x},{y}) expected {expected}, got {}",
                    pixels[i]
                );
            }
        }
    }
}

#[test]
fn artwork_fractional_svg_tile_uses_the_exact_rotated_period() {
    use carto_core::display_list::PatternOrigin;
    let mut assets = carto_core::Assets::new();
    assets.add("tile.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" width="10.5" height="7"><rect width="10.5" height="7" fill="#ffffff"/><rect width="5.25" height="7" fill="#000000"/></svg>"##.to_vec()).unwrap();
    let surface=serde_json::from_value(serde_json::json!({"type":"pattern","asset":"tile.svg","scale":0.15,"origin_pt":[2,3],"rotation_deg":90})).unwrap();
    let mut node = rect_at(0., 0.);
    node.appearance = Appearance::fill(Paint::from_surface(surface));
    let g = shape_group(&node, &IDENTITY, &assets, &mut Vec::new()).unwrap();
    let Item::Path(item) = &g.items[0] else {
        panic!("shape path")
    };
    let pattern = item.fill.as_ref().unwrap().pattern.as_ref().unwrap();
    let PatternOrigin::Placed(placement) = pattern.origin else {
        panic!("missing placement")
    };
    let [a, b, c, d, tx, ty] = placement.matrix();
    assert!(a.abs() < 1e-6 && d.abs() < 1e-6 && tx == 2. && ty == 3.);
    assert!((b * pattern.image.width as f32 - 1.575).abs() < 1e-6);
    assert!((c * pattern.image.height as f32 + 1.05).abs() < 1e-6);
    assert!(
        pattern.image.rgba.chunks_exact(4).all(|p| p[3] == 255),
        "fractional dimensions must not leave a transparent gutter"
    );
    // Ten display pixels per page point expose both halves of the physical tile.
    let mut list = DisplayList::default();
    list.root.transform = [10., 0., 0., 10., 0., 0.];
    list.root.push(Item::Group(g));
    let raster = crate::raster::render_rgba(&list, 80, 100, Some(Color::WHITE)).unwrap();
    let svg = crate::svg::write_svg(&list, 80, 100, None, &Default::default())
        .unwrap()
        .svg;
    let tree = resvg::usvg::Tree::from_str(&svg, &Default::default()).unwrap();
    let mut svg_pixels = resvg::tiny_skia::Pixmap::new(80, 100).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut svg_pixels.as_mut(),
    );
    let pdf = crate::pdf::tests::poppler_and_raster("fractional_artwork_pattern", &list, [80, 100]);
    for (y, expected) in [
        (33usize, 0u8),
        (41, 255),
        (49, 0),
        (57, 255),
        (65, 0),
        (73, 255),
        (81, 0),
        (89, 255),
    ] {
        let i = (y * 80 + 40) * 4;
        assert!(
            raster[i].abs_diff(expected) < 30,
            "Skia at {y}: {}",
            raster[i]
        );
        assert!(
            svg_pixels.data()[i].abs_diff(expected) < 30,
            "SVG at {y}: {}",
            svg_pixels.data()[i]
        );
        if let Some((pixels, _)) = &pdf {
            assert!(
                pixels[i].abs_diff(expected) < 30,
                "PDF at {y}: {}",
                pixels[i]
            );
        }
    }
}

#[test]
fn tapered_gradient_stroke_keeps_the_original_objects_paint_coordinates() {
    use carto_core::art::{AppearanceSlot, SlotId, SlotKind, path::parse_svg_d};
    use resvg::{tiny_skia, usvg};
    let mut node = ArtNode::new(
        "Taper",
        ArtKind::Path {
            subpaths: parse_svg_d("M10 10 L110 30").unwrap(),
            fill_rule: Default::default(),
        },
    );
    let surface = serde_json::from_value(serde_json::json!({
        "type":"gradient","shape":"linear","units":"object","start":[0.,0.],"end":[0.,1.],
        "stops":[{"offset":0,"color":"#000000"},{"offset":1,"color":"#ff0000"}]
    }))
    .unwrap();
    let mut kind = SlotKind::stroke(2.);
    if let SlotKind::Stroke { width_profile, .. } = &mut kind {
        *width_profile = vec![[0., 2.], [0.5, 28.], [1., 2.]];
    }
    node.appearance = Appearance::from_slots(vec![AppearanceSlot::new(
        SlotId::new(),
        kind,
        Paint::from_surface(surface),
    )]);
    let mut list = DisplayList::default();
    let group = shape_group(&node, &IDENTITY, &Default::default(), &mut Vec::new()).unwrap();
    list.root.push(Item::Group(group));
    let raster = crate::raster::render_rgba(&list, 120, 50, Some(Color::WHITE)).unwrap();
    let svg = crate::svg::write_svg(&list, 120, 50, Some(Color::WHITE), &Default::default())
        .unwrap()
        .svg;
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
    let mut pixels = tiny_skia::Pixmap::new(120, 50).unwrap();
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixels.as_mut(),
    );
    let pdf = crate::pdf::tests::poppler_and_raster("taper_with_object_gradient", &list, [120, 50]);
    let mut backends = vec![("Skia", raster.as_slice()), ("SVG", pixels.data())];
    if let Some((pdf_pixels, _)) = &pdf {
        backends.push(("PDF", pdf_pixels.as_slice()));
    }
    for (name, rgba) in backends {
        for (x, y, red) in [(60usize, 15usize, 70u8), (60, 25, 198), (60, 31, 255)] {
            let i = 4 * (120 * y + x);
            assert!(
                rgba[i].abs_diff(red) < 12 && rgba[i + 1] < 12,
                "{name} at {x},{y}: {:?}",
                &rgba[i..i + 3]
            );
        }
        // Farther towards the thin start, this offset is outside the taper.
        let outside = 4 * (120 * 24 + 22);
        assert!(
            rgba[outside + 1] > 240,
            "{name}: stroke stayed wide near its start"
        );
    }
}

#[test]
fn parametric_artwork_and_expanded_paths_have_identical_svg_and_pixels() {
    let mut page = Page::new("Primitives", [320., 90.]);
    for (i, kind) in [
        ArtKind::Ellipse { w: 56., h: 48. },
        ArtKind::Star {
            w: 48.,
            h: 60.,
            points: 5,
            inner: 0.4,
        },
        ArtKind::Polygon {
            w: 50.,
            h: 48.,
            sides: 6,
        },
        ArtKind::Line { w: 44., h: 34. },
    ]
    .into_iter()
    .enumerate()
    {
        let mut node = ArtNode::new(kind.noun(), kind);
        node.transform[4] = 10. + 80. * i as f64;
        node.transform[5] = 12.;
        node.appearance =
            Appearance::fill(Paint::solid(RED)).with_stroke(Some(Stroke::solid(RED, 2.)));
        page.items.push(node);
    }
    let (mut project, page) = project_with(page);
    let render = |p: &Project| {
        let dl = compile_page(p, None, page, &PageCompileOptions::default()).unwrap();
        let rgba = crate::raster::render_rgba(&dl, 320, 90, Some(Color::WHITE)).unwrap();
        let svg = crate::svg::write_svg_page(
            &dl,
            [320., 90.],
            Some(Color::WHITE),
            &crate::SvgOptions::default(),
        )
        .unwrap()
        .svg;
        (rgba, svg)
    };
    project.refresh_schema_version();
    let (before, svg) = render(&project);
    for i in 0..4 {
        assert!(
            (0..90).any(|y| (i * 80..(i + 1) * 80).any(|x| before[(y * 320 + x) * 4 + 1] < 100)),
            "shape {i} left no ink"
        );
    }
    assert!(svg.matches("<path ").count() >= 4);
    for node in &mut project.pages[0].items {
        node.kind = node.kind.expanded_shape().unwrap();
    }
    project.refresh_schema_version();
    let (after, expanded) = render(&project);
    assert_eq!(svg, expanded);
    assert!(
        before == after,
        "expanding a primitive changed the rendered pixels"
    );
}
