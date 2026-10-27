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
