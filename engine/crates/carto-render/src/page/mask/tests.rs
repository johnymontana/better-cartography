//! A clipping group compiled and drawn: the raster and SVG backends clip it
//! to the same ellipse, the SVG with a `<clipPath>`.
use carto_core::Project;
use carto_core::art::path::parse_svg_d;
use carto_core::art::transform::translate;
use carto_core::art::{
    Appearance, ArtKind, ArtNode, FillRule, IDENTITY, Page, PageId, Paint, Stroke,
};
use carto_core::display_list::Item;
use carto_core::style::Color;

use crate::page::{PageCompileOptions, compile_page};

const RED: Color = Color::rgb(0xcc, 0x33, 0x33);
const BLUE: Color = Color::rgb(0x33, 0x66, 0x99);

/// An ellipse of radii 50 × 30 centred on (50, 30), as four cubic arcs.
const ELLIPSE: &str = "M 100 30 C 100 46.57 77.61 60 50 60 C 22.39 60 0 46.57 0 30 \
                       C 0 13.43 22.39 0 50 0 C 77.61 0 100 13.43 100 30 Z";

fn rect(name: &str, x: f64, color: Color) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Rect {
            w: 60.0,
            h: 80.0,
            corner: 0.0,
        },
    );
    node.transform = translate(&IDENTITY, x, 0.0);
    node.appearance = Appearance::fill(Paint::solid(color));
    node
}

/// A 200 × 120 pt page with group “G” at (40, 20) of a red and a blue
/// rectangle side by side over (0, 0)–(120, 80), clipped by the ellipse at
/// (10, 10) in its space (on the page centred on (100, 60), radii 50 × 30).
fn page(clipped: bool) -> (Project, PageId) {
    let mut e = ArtNode::new(
        "Ellipse",
        ArtKind::Path {
            subpaths: parse_svg_d(ELLIPSE).unwrap(),
            fill_rule: FillRule::Nonzero,
        },
    );
    e.transform = translate(&IDENTITY, 10.0, 10.0);
    e.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 2.0)));
    let clip = clipped.then_some(e.id);
    let mut g = ArtNode::new(
        "G",
        ArtKind::Group {
            children: vec![rect("Red", 0.0, RED), rect("Blue", 60.0, BLUE), e],
            clip,
        },
    );
    g.transform = translate(&IDENTITY, 40.0, 20.0);
    let mut page = Page::new("Sheet", [200.0, 120.0]);
    page.items.push(g);
    let id = page.id;
    let mut project = Project::new("Clip");
    project.pages.push(page);
    (project, id)
}

fn raster(project: &Project, id: PageId) -> Vec<u8> {
    let dl = compile_page(project, None, id, &PageCompileOptions::default()).unwrap();
    let mut rgba = Vec::new();
    crate::render_tiled(&dl, 1.0, (200, 120), Some(Color::WHITE), 4096, &mut |s| {
        rgba.extend_from_slice(&s.rgba);
        Ok(true)
    })
    .unwrap();
    rgba
}

fn svg(project: &Project, id: PageId) -> String {
    let dl = compile_page(project, None, id, &PageCompileOptions::default()).unwrap();
    crate::svg::write_svg_page(&dl, [200.0, 120.0], Some(Color::WHITE), &Default::default())
        .unwrap()
        .svg
}

/// `svg` drawn by resvg at one pixel per point, as unpremultiplied RGBA.
fn resvg_rgba(svg: &str) -> Vec<u8> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(200, 120).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * 200 + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn close(a: [u8; 3], b: Color) -> bool {
    a.iter()
        .zip([b.r, b.g, b.b])
        .all(|(x, y)| x.abs_diff(y) <= 8)
}

#[test]
fn a_clipping_group_carries_its_clip_child_outline_and_leaves_the_child_out() {
    let (project, id) = page(true);
    let dl = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
    let [Item::Group(g)] = dl.root.items.as_slice() else {
        panic!("{:?}", dl.root.items);
    };
    assert_eq!(g.name.as_deref(), Some("G"));
    assert_eq!(g.transform, [1.0, 0.0, 0.0, 1.0, 40.0, 20.0]);
    // The ellipse in the group's space, after its own (10, 10).
    assert_eq!(
        g.clip.as_ref().and_then(|c| c.bounds()),
        Some([10.0, 10.0, 110.0, 70.0])
    );
    let names: Vec<_> = g
        .items
        .iter()
        .map(|i| match i {
            Item::Group(c) => c.name.clone().unwrap(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(names, ["Red", "Blue"]);
    // Unclipped, the ellipse draws and nothing is clipped.
    let (plain, id) = page(false);
    let dl = compile_page(&plain, None, id, &PageCompileOptions::default()).unwrap();
    let Item::Group(g) = &dl.root.items[0] else {
        panic!()
    };
    assert!(g.clip.is_none());
    assert_eq!(g.items.len(), 3);
}

#[test]
fn png_and_svg_clip_to_the_same_ellipse() {
    let (project, id) = page(true);
    let png = raster(&project, id);
    let svg = svg(&project, id);
    assert!(svg.contains("<clipPath"), "{svg}");
    assert!(svg.contains("clip-path=\"url(#"), "{svg}");
    let from_svg = resvg_rgba(&svg);
    // The ellipse is centred on (100, 60) with radii 50 × 30; the red
    // rectangle covers x 40–100 and the blue 100–160, y 20–100.
    for (x, y, want) in [
        (70, 60, RED),           // inside, red half
        (130, 60, BLUE),         // inside, blue half
        (95, 35, RED),           // just inside the top of the ellipse
        (45, 25, Color::WHITE),  // on the red rectangle, outside the ellipse
        (155, 95, Color::WHITE), // on the blue rectangle, outside the ellipse
        (100, 95, Color::WHITE), // below the ellipse
        (10, 10, Color::WHITE),  // off the group
    ] {
        let (a, b) = (pixel(&png, x, y), pixel(&from_svg, x, y));
        assert!(
            close(a, want),
            "PNG at ({x}, {y}): {a:?}, expected {want:?}"
        );
        assert!(
            close(b, want),
            "SVG at ({x}, {y}): {b:?}, expected {want:?}"
        );
    }
    // Everywhere else they agree too, but for antialiased edge pixels.
    let differ = (0..120)
        .flat_map(|y| (0..200).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let (a, b) = (pixel(&png, x, y), pixel(&from_svg, x, y));
            a.iter().zip(b).any(|(p, q)| p.abs_diff(q) > 48)
        })
        .count();
    assert!(differ < 60, "{differ} pixels differ");
    // The clip child's black stroke (2 pt, centred on x = 50 there) is not
    // drawn: the edge pixel is part red, part white, never dark.
    let edge = pixel(&png, 50, 60);
    assert!(edge[0] > 150, "{edge:?}");
    // Unclipped, the rectangle corners draw.
    let (plain, id) = page(false);
    assert!(close(pixel(&raster(&plain, id), 45, 25), RED));
}

#[test]
fn the_pdf_draws_a_clipping_group_as_an_isolated_form_clipped_by_w_n() {
    let pdf_of = |clipped: bool| {
        let (project, id) = page(clipped);
        let dl = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
        let bytes = crate::pdf::write_pdf_page(
            &dl,
            &crate::pdf::PdfPage::trimmed([200.0, 120.0]),
            &crate::pdf::PdfOptions {
                title: None,
                compress: false,
                ..Default::default()
            },
        )
        .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    // Unclipped, the ellipse's stroke draws (`S`).
    assert!(pdf_of(false).contains("\nS\n"));
    let pdf = pdf_of(true);
    // The ellipse in the group's space, then `W n`.
    assert!(
        pdf.contains("1 0 0 1 40 20 cm\n110 40 m\n110 56.57 87.61 70 60 70 c\n"),
        "{pdf}"
    );
    assert!(pdf.contains("h\nW\nn\n"), "{pdf}");
    assert!(pdf.contains("/I true"), "{pdf}");
    // The ellipse's black stroke is not drawn: no stroke at all.
    assert!(!pdf.contains("\nS\n"), "{pdf}");
}
