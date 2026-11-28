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
            mask: None,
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

// ---- Masked groups (#882) ----

use carto_core::art::{FontSpec, GroupMask, MaskKind};
use carto_core::display_list::{
    DisplayList, Gradient, GradientStop, Group, Mask, Paint as IrPaint, PathItem,
};

#[path = "../../../tests/fixtures/terrain_image.rs"]
mod terrain_image;

/// `dl` drawn by the raster backend at one pixel per point on white, as
/// RGBA.
fn raster_dl(dl: &DisplayList, size: (u32, u32)) -> Vec<u8> {
    let mut rgba = Vec::new();
    crate::render_tiled(dl, 1.0, size, Some(Color::WHITE), 4096, &mut |s| {
        rgba.extend_from_slice(&s.rgba);
        Ok(true)
    })
    .unwrap();
    rgba
}

/// `dl` written as SVG, text outlined so resvg draws the glyphs the raster
/// backend does without the fonts, then drawn by resvg on white.
fn svg_dl(dl: &DisplayList, size: (u32, u32)) -> (String, Vec<u8>) {
    let opts = crate::svg::SvgOptions {
        outline_text: true,
        ..Default::default()
    };
    let page = [f64::from(size.0), f64::from(size.1)];
    let svg = crate::svg::write_svg_page(dl, page, Some(Color::WHITE), &opts)
        .unwrap()
        .svg;
    let rgba = resvg_sized(&svg, size);
    (svg, rgba)
}

fn resvg_sized(svg: &str, (w, h): (u32, u32)) -> Vec<u8> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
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

fn at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

/// How many pixels of two same-sized RGBA images differ by more than
/// `tolerance` in a channel.
fn differing(a: &[u8], b: &[u8], tolerance: u8) -> usize {
    a.chunks(4)
        .zip(b.chunks(4))
        .filter(|(p, q)| {
            p.iter()
                .zip(q.iter())
                .take(3)
                .any(|(x, y)| x.abs_diff(*y) > tolerance)
        })
        .count()
}

fn rect_path(x0: f32, y0: f32, x1: f32, y1: f32) -> carto_core::display_list::Path {
    carto_core::display_list::Path::polygon(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
}

fn filled(path: carto_core::display_list::Path, paint: IrPaint) -> Item {
    Item::Path(PathItem {
        path,
        fill: Some(paint),
        stroke: None,
        feature: None,
    })
}

/// The terrain fixture's scene, its root masked by a rectangle over the
/// whole image filled with a white-to-black gradient left to right: the
/// relief and contour fade out to the right.
fn faded_terrain(invert: bool) -> DisplayList {
    let [w, h] = terrain_image::SIZE.map(|v| v as f32);
    let mut dl = terrain_image::scene();
    let stops = vec![
        GradientStop {
            offset: 0.0,
            color: Color::WHITE,
        },
        GradientStop {
            offset: 1.0,
            color: Color::BLACK,
        },
    ];
    let gradient = IrPaint {
        gradient: Some(Box::new(Gradient::linear_at_angle(0.0, stops))),
        ..IrPaint::from(Color::WHITE)
    };
    let content = std::mem::take(&mut dl.root);
    dl.root = Group {
        items: vec![Item::Group(Group {
            name: Some("Faded".into()),
            mask: Some(Mask {
                kind: carto_core::display_list::MaskKind::Luminance,
                invert,
                clip: true,
                items: vec![filled(rect_path(0.0, 0.0, w, h), gradient)],
            }),
            ..content
        })],
        ..Group::default()
    };
    dl
}

#[test]
fn png_and_svg_fade_terrain_through_a_gradient_luminance_mask() {
    let size = (terrain_image::SIZE[0], terrain_image::SIZE[1]);
    let plain = raster_dl(&terrain_image::scene(), size);
    let dl = faded_terrain(false);
    let png = raster_dl(&dl, size);
    let (svg, from_svg) = svg_dl(&dl, size);
    assert!(
        svg.contains("<mask id=\"mask-1\" maskUnits=\"userSpaceOnUse\""),
        "{svg}"
    );
    assert!(svg.contains("mask=\"url(#mask-1)\""), "{svg}");
    // The mask's gradient rectangle is in the defs, not drawn on the page.
    let body = svg.split("</defs>").nth(1).unwrap();
    assert!(!body.contains("linearGradient"), "{svg}");
    // The opaque grey quadrant (x 32–56, y 24–40 under the relief's 0.5
    // opacity) and the contour (y 32): unmasked on the left, faded to the
    // background on the right.
    let mean = |rgba: &[u8], x: u32, y: u32| {
        at(rgba, size.0, x, y)
            .iter()
            .map(|&v| u32::from(v))
            .sum::<u32>()
            / 3
    };
    // The contour's black line at x 6 is nearly black in all three (the
    // mask is ~0.9 there), and gone at x 62 (the mask is ~0.03).
    assert!(mean(&plain, 6, 32) < 30);
    assert!(mean(&png, 6, 32) < 60, "{}", mean(&png, 6, 32));
    assert!(mean(&png, 58, 32) > 200, "{}", mean(&png, 58, 32));
    // Halfway the line is about half black.
    let mid = mean(&png, 32, 32);
    assert!((100..=160).contains(&mid), "{mid}");
    for (x, y) in [(6, 32), (32, 32), (58, 32), (40, 30), (20, 12), (50, 12)] {
        let (a, b) = (mean(&png, x, y), mean(&from_svg, x, y));
        assert!(a.abs_diff(b) <= 12, "({x}, {y}): PNG {a}, SVG {b}");
    }
    assert!(differing(&png, &from_svg, 24) < 40, "PNG and SVG differ");
    within_m5_tolerance(&png, &from_svg, size, "faded terrain");
    // Inverted: the fade runs the other way, so the left is faded out.
    let dl = faded_terrain(true);
    let png = raster_dl(&dl, size);
    let (svg, from_svg) = svg_dl(&dl, size);
    assert!(
        svg.contains("color-interpolation-filters=\"sRGB\""),
        "{svg}"
    );
    assert!(mean(&png, 6, 32) > 200, "{}", mean(&png, 6, 32));
    assert!(mean(&png, 58, 32) < 60, "{}", mean(&png, 58, 32));
    assert!(
        differing(&png, &from_svg, 24) < 40,
        "inverted PNG and SVG differ"
    );
    within_m5_tolerance(&png, &from_svg, size, "inverted faded terrain");
}

/// The SVG's rendering against the PNG's within #839's frozen raster
/// tolerances (M5-03: DSSIM and hard-edge alpha).
fn within_m5_tolerance(png: &[u8], from_svg: &[u8], (width, height): (u32, u32), what: &str) {
    use carto_testkit::golden::Image;
    let image = |rgba: &[u8]| Image {
        width,
        height,
        rgba: rgba.to_vec(),
    };
    carto_testkit::tolerance::raster(&image(png), &image(from_svg)).assert(what);
}

const W: u32 = 200;
const H: u32 = 120;

/// A 200 × 120 pt page with group “G” of a red rectangle over the whole
/// page and `by`, masked by `by` as `kind`, inverted when `invert`.
fn masked_page(by: ArtNode, kind: MaskKind, invert: bool) -> (Project, PageId) {
    let mut red = ArtNode::new(
        "Red",
        ArtKind::Rect {
            w: 200.0,
            h: 120.0,
            corner: 0.0,
        },
    );
    red.appearance = Appearance::fill(Paint::solid(RED));
    let mask = GroupMask::new(by.id, kind, invert);
    let g = ArtNode::new(
        "G",
        ArtKind::Group {
            children: vec![red, by],
            clip: None,
            mask: Some(mask),
        },
    );
    let mut page = Page::new("Sheet", [200.0, 120.0]);
    page.items.push(g);
    let id = page.id;
    let mut project = Project::new("Mask");
    project.pages.push(page);
    (project, id)
}

fn compiled(project: &Project, id: PageId) -> DisplayList {
    compile_page(project, None, id, &PageCompileOptions::default()).unwrap()
}

/// “MASK” in 60 pt Helvetica on its baseline at (10, 85), filled with
/// `color`.
fn words(color: Color) -> ArtNode {
    let mut text = ArtNode::new(
        "Knockout",
        ArtKind::Text {
            content: "MASK".into(),
            font: FontSpec::new("Helvetica", 60.0),
            align: Default::default(),
            tracking_pt: 0.0,
            anchor: [10.0, 85.0],
            frame: Default::default(),
            paragraph_style: None,
            overrides: Vec::new(),
            runs: Vec::new(),
            leading_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            indent_pt: 0.0,
        },
    );
    text.appearance = Appearance::fill(Paint::solid(color));
    text
}

fn count(rgba: &[u8], keep: impl Fn(&[u8]) -> bool) -> usize {
    rgba.chunks(4).filter(|p| keep(p)).count()
}

fn whitish(p: &[u8]) -> bool {
    p[0] > 200 && p[1] > 200 && p[2] > 200
}

#[test]
fn an_inverted_text_mask_knocks_the_letters_out_in_png_and_svg() {
    // Black letters as an inverted alpha mask: their coverage hides.
    let (project, id) = masked_page(words(Color::BLACK), MaskKind::Alpha, true);
    let dl = compiled(&project, id);
    let [Item::Group(g)] = dl.root.items.as_slice() else {
        panic!("{:?}", dl.root.items);
    };
    // The red rectangle draws; the text is the mask.
    assert_eq!(g.items.len(), 1);
    assert!(g.mask.as_ref().unwrap().invert);
    let png = raster_dl(&dl, (W, H));
    let (svg, from_svg) = svg_dl(&dl, (W, H));
    // The white backdrop of an inverted mask covers the region.
    assert!(svg.contains("<rect x=\"-57600\" y=\"-57600\""), "{svg}");
    // The letters (white where the page shows through) cover a good part
    // of the rectangle; everything else is red, as below the baseline.
    let knocked = count(&png, whitish);
    assert!(knocked > 2000, "{knocked} white pixels");
    for (x, y) in [(3, 3), (196, 116), (100, 105), (100, 10)] {
        assert!(close(at(&png, W, x, y), RED), "PNG ({x}, {y})");
        assert!(close(at(&from_svg, W, x, y), RED), "SVG ({x}, {y})");
    }
    // Each backend knocks out what it covers drawing the letters black on
    // white: the pixels three quarters covered or more. (Skia rasterizes
    // glyphs through Core Text, a little heavier than resvg fills their
    // outlines, so the two backends differ by that.)
    let (plain, plain_id) = {
        let mut page = Page::new("Sheet", [200.0, 120.0]);
        page.items.push(words(Color::BLACK));
        let id = page.id;
        let mut project = Project::new("Words");
        project.pages.push(page);
        (project, id)
    };
    let plain = compiled(&plain, plain_id);
    let dark = |p: &[u8]| p[1] < 64;
    let png_letters = count(&raster_dl(&plain, (W, H)), dark);
    let svg_letters = count(&svg_dl(&plain, (W, H)).1, dark);
    let in_svg = count(&from_svg, whitish);
    assert!(
        knocked.abs_diff(png_letters) * 50 < knocked,
        "PNG {knocked} of {png_letters}"
    );
    assert!(
        in_svg.abs_diff(svg_letters) * 50 < in_svg,
        "SVG {in_svg} of {svg_letters}"
    );
    assert!(
        knocked.abs_diff(in_svg) * 6 < knocked,
        "PNG {knocked}, SVG {in_svg}"
    );
    // Not inverted, only the letters show, red.
    let (project, id) = masked_page(words(Color::BLACK), MaskKind::Alpha, false);
    let png = raster_dl(&compiled(&project, id), (W, H));
    let red = count(&png, |p| p[0] > 150 && p[1] < 100);
    assert!(knocked.abs_diff(red) * 10 < knocked, "{knocked} vs {red}");
    assert!(close(at(&png, W, 3, 3), Color::WHITE));
    // White letters as an inverted luminance mask, Illustrator's usual
    // knockout. Skia sets light glyphs heavier still (as white text on the
    // page), so the PNG knocks out up to a quarter more than the SVG.
    let (project, id) = masked_page(words(Color::WHITE), MaskKind::Luminance, true);
    let dl = compiled(&project, id);
    let png = raster_dl(&dl, (W, H));
    let (_, from_svg) = svg_dl(&dl, (W, H));
    let (a, b) = (count(&png, whitish), count(&from_svg, whitish));
    assert!(b.abs_diff(in_svg) * 50 < in_svg, "SVG {b} of {in_svg}");
    assert!(a >= b && (a - b) * 4 < b, "PNG {a}, SVG {b}");
    for (x, y) in [(3, 3), (196, 116), (100, 105)] {
        assert!(close(at(&png, W, x, y), RED), "PNG ({x}, {y})");
        assert!(close(at(&from_svg, W, x, y), RED), "SVG ({x}, {y})");
    }
}

/// A rectangle node filled with `color` over `[x, y, w, h]`.
fn box_node(name: &str, [x, y, w, h]: [f64; 4], color: Color) -> ArtNode {
    let mut node = ArtNode::new(name, ArtKind::Rect { w, h, corner: 0.0 });
    node.transform = translate(&IDENTITY, x, y);
    node.appearance = Appearance::fill(Paint::solid(color));
    node
}

#[test]
fn nested_masks_multiply_in_png_and_svg() {
    // The mask is group “M” of a white left half, itself masked (alpha) by
    // a black top half: white only in the top-left quarter.
    let left = box_node("Left", [0.0, 0.0, 100.0, 120.0], Color::WHITE);
    let top = box_node("Top", [0.0, 0.0, 200.0, 60.0], Color::BLACK);
    let top_id = top.id;
    let m = ArtNode::new(
        "M",
        ArtKind::Group {
            children: vec![left, top],
            clip: None,
            mask: Some(GroupMask::new(top_id, MaskKind::Alpha, false)),
        },
    );
    let (project, id) = masked_page(m, MaskKind::Luminance, false);
    let dl = compiled(&project, id);
    let png = raster_dl(&dl, (W, H));
    let (svg, from_svg) = svg_dl(&dl, (W, H));
    assert!(svg.contains("mask-2"), "{svg}");
    for (x, y, want) in [
        (50, 30, RED),
        (150, 30, Color::WHITE),
        (50, 90, Color::WHITE),
        (150, 90, Color::WHITE),
    ] {
        assert!(close(at(&png, W, x, y), want), "PNG ({x}, {y})");
        assert!(close(at(&from_svg, W, x, y), want), "SVG ({x}, {y})");
    }
    assert!(differing(&png, &from_svg, 48) < 60);
}

#[test]
fn a_semi_transparent_mask_keeps_luminance_times_alpha() {
    let half = |kind: MaskKind, color: Color| {
        let by = box_node("Half", [0.0, 0.0, 200.0, 120.0], color);
        let (project, id) = masked_page(by, kind, false);
        let dl = compiled(&project, id);
        (raster_dl(&dl, (W, H)), svg_dl(&dl, (W, H)).1)
    };
    // Red at half strength over white: (255 + 0xcc) / 2 and so on.
    let want = [0xe6, 0x99, 0x99];
    let near = |p: [u8; 3]| p.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 10);
    for (kind, color) in [
        // White at half alpha: luminance 1 × alpha 0.5.
        (MaskKind::Luminance, Color::rgba(255, 255, 255, 128)),
        // Mid grey, opaque: luminance 0.5, of the sRGB values as both
        // backends take it.
        (MaskKind::Luminance, Color::rgb(128, 128, 128)),
        // Black at half alpha: alpha 0.5, whatever the colour.
        (MaskKind::Alpha, Color::rgba(0, 0, 0, 128)),
    ] {
        let (png, from_svg) = half(kind, color);
        let (a, b) = (at(&png, W, 100, 60), at(&from_svg, W, 100, 60));
        assert!(near(a), "{kind:?} {color:?}: PNG {a:?}");
        assert!(near(b), "{kind:?} {color:?}: SVG {b:?}");
    }
    // Opaque black hides as luminance and keeps as alpha.
    let (png, from_svg) = half(MaskKind::Luminance, Color::BLACK);
    assert!(close(at(&png, W, 100, 60), Color::WHITE));
    assert!(close(at(&from_svg, W, 100, 60), Color::WHITE));
    let (png, from_svg) = half(MaskKind::Alpha, Color::BLACK);
    assert!(close(at(&png, W, 100, 60), RED));
    assert!(close(at(&from_svg, W, 100, 60), RED));
    // Inverted alpha: opaque black hides.
    let by = box_node("Black", [0.0, 0.0, 100.0, 120.0], Color::BLACK);
    let (project, id) = masked_page(by, MaskKind::Alpha, true);
    let dl = compiled(&project, id);
    let png = raster_dl(&dl, (W, H));
    let from_svg = svg_dl(&dl, (W, H)).1;
    for (x, want) in [(50, Color::WHITE), (150, RED)] {
        assert!(close(at(&png, W, x, 60), want), "PNG {x}");
        assert!(close(at(&from_svg, W, x, 60), want), "SVG {x}");
    }
}

#[test]
fn pdf_compositor_masks_follow_clip_invert_and_alpha_without_rasterizing() {
    for kind in [MaskKind::Luminance, MaskKind::Alpha] {
        for invert in [false, true] {
            let by = box_node("Half", [0., 0., 100., 120.], Color::WHITE);
            let (project, id) = masked_page(by, kind, invert);
            let dl = compiled(&project, id);
            let page = crate::pdf::PdfPage::trimmed([f64::from(W), f64::from(H)]);
            let pdf = crate::pdf::write_pdf_page(&dl, &page, &Default::default()).unwrap();
            let bytes = String::from_utf8_lossy(&pdf);
            assert!(bytes.contains("/SMask") && !bytes.contains("/Subtype /Image"));
            crate::pdf::tests::assert_poppler_matches_raster("soft-mask", &dl, [W, H]);
        }
    }
}

#[test]
fn pdf_compositor_uses_png_luminance_for_colored_vector_masks() {
    use carto_core::display_list::BlendMode;
    let color = |rgb| IrPaint::from(rgb);
    let mut dl = DisplayList::default();
    for blend in [BlendMode::Normal, BlendMode::Multiply] {
        let red = filled(rect_path(0., 0., 75., 120.), color(Color::rgb(255, 0, 0)));
        let green = filled(
            rect_path(50., 0., 100., 120.),
            color(Color::rgba(0, 255, 0, 192)),
        );
        let gradient = IrPaint {
            gradient: Some(Box::new(Gradient::linear_at_angle(
                0.,
                vec![
                    GradientStop {
                        offset: 0.,
                        color: Color::rgb(0, 0, 255),
                    },
                    GradientStop {
                        offset: 1.,
                        color: Color::rgb(255, 0, 255),
                    },
                ],
            ))),
            ..color(Color::WHITE)
        };
        dl.root.items = vec![Item::Group(Group {
            items: vec![filled(rect_path(0., 0., 200., 120.), color(Color::BLACK))],
            mask: Some(Mask {
                kind: carto_core::display_list::MaskKind::Luminance,
                items: vec![
                    red,
                    Item::Group(Group {
                        items: vec![green],
                        blend,
                        mask: Some(Mask {
                            kind: carto_core::display_list::MaskKind::Alpha,
                            items: vec![filled(
                                rect_path(0., 0., 200., 120.),
                                color(Color::rgba(255, 255, 255, 224)),
                            )],
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    filled(rect_path(100., 0., 150., 120.), gradient),
                ],
                ..Default::default()
            }),
            ..Default::default()
        })];
        let page = crate::pdf::PdfPage::trimmed([f64::from(W), f64::from(H)]);
        let pdf = crate::pdf::write_pdf_page(&dl, &page, &Default::default()).unwrap();
        let bytes = String::from_utf8_lossy(&pdf);
        assert!(bytes.contains("/SMask") && !bytes.contains("/Subtype /Image"));
        assert_eq!(bytes.matches("/S /Alpha").count(), 1, "{blend:?}");
        if let Some((pdf, raster)) =
            crate::pdf::tests::poppler_and_raster("colored soft mask", &dl, [W, H])
        {
            for x in [20, 60, 80, 110, 130, 180] {
                let a = at(&pdf, W, x, 60);
                let b = at(&raster, W, x, 60);
                assert!(
                    a.into_iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4),
                    "{blend:?} x={x}: Poppler {a:?} vs Skia {b:?}"
                );
            }
        }
    }
}

#[test]
fn an_unclipped_luminance_mask_keeps_what_it_does_not_cover_in_png_and_svg() {
    // A black box over the left half: hides there; unclipped, the right
    // half, which it does not cover, keeps (Illustrator's Clip unchecked).
    // Inverted, the other way round.
    for (invert, left, right) in [(false, Color::WHITE, RED), (true, RED, Color::WHITE)] {
        let by = box_node("Black", [0.0, 0.0, 100.0, 120.0], Color::BLACK);
        let (mut project, id) = masked_page(by, MaskKind::Luminance, invert);
        if let ArtKind::Group {
            mask: Some(mask), ..
        } = &mut project.pages[0].items[0].kind
        {
            mask.clip = false;
        }
        project.pages[0].validate().unwrap();
        let dl = compiled(&project, id);
        let [Item::Group(g)] = dl.root.items.as_slice() else {
            panic!("{:?}", dl.root.items);
        };
        assert!(!g.mask.as_ref().unwrap().clip);
        let png = raster_dl(&dl, (W, H));
        let (svg, from_svg) = svg_dl(&dl, (W, H));
        // The white backdrop is there exactly when it is not inverted.
        assert_eq!(
            svg.contains("<rect x=\"-57600\" y=\"-57600\""),
            !invert,
            "{svg}"
        );
        for (x, want) in [(50, left), (150, right)] {
            assert!(close(at(&png, W, x, 60), want), "PNG {invert} {x}");
            assert!(close(at(&from_svg, W, x, 60), want), "SVG {invert} {x}");
        }
    }
    // An alpha mask always clips: the page refuses one that does not.
    let by = box_node("Black", [0.0, 0.0, 100.0, 120.0], Color::BLACK);
    let (mut project, _) = masked_page(by, MaskKind::Alpha, false);
    if let ArtKind::Group {
        mask: Some(mask), ..
    } = &mut project.pages[0].items[0].kind
    {
        mask.clip = false;
    }
    let error = project.pages[0].validate().unwrap_err();
    assert!(error.message.contains("always clips"), "{error}");
}

#[test]
fn a_hidden_mask_child_still_masks() {
    // Hiding the mask child does not release the mask: it is never drawn
    // while it masks, hidden or not, and masks the same.
    let mut by = box_node("White", [0.0, 0.0, 100.0, 120.0], Color::WHITE);
    by.visible = false;
    let (project, id) = masked_page(by, MaskKind::Luminance, false);
    let dl = compiled(&project, id);
    let png = raster_dl(&dl, (W, H));
    let from_svg = svg_dl(&dl, (W, H)).1;
    for (x, want) in [(50, RED), (150, Color::WHITE)] {
        assert!(close(at(&png, W, x, 60), want), "PNG {x}");
        assert!(close(at(&from_svg, W, x, 60), want), "SVG {x}");
    }
}

/// A group with a drop shadow (#885) and a mask (#882): the shadow is part
/// of what the mask keeps, so a mask the size of the square cuts the
/// shadow off outside it, in PNG as in SVG (whose `filter` applies before
/// its `mask`).
#[test]
fn a_mask_cuts_its_groups_drop_shadow_in_png_and_svg() {
    let (w, h) = (100, 60);
    let square = || rect_path(10.0, 10.0, 40.0, 40.0);
    let shadowed = Group {
        name: Some("Shadowed".into()),
        effects: vec![carto_core::display_list::Effect::DropShadow {
            offset: [30.0, 0.0],
            sigma: 0.5,
            color: Color::BLACK,
        }],
        mask: Some(Mask {
            kind: carto_core::display_list::MaskKind::Alpha,
            invert: false,
            clip: true,
            items: vec![filled(square(), IrPaint::from(Color::WHITE))],
        }),
        items: vec![filled(square(), IrPaint::from(RED))],
        ..Group::default()
    };
    let dl = DisplayList {
        root: Group {
            items: vec![Item::Group(shadowed)],
            ..Group::default()
        },
        warnings: Vec::new(),
    };
    let png = raster_dl(&dl, (w, h));
    let (svg, from_svg) = svg_dl(&dl, (w, h));
    assert!(svg.contains("filter=") && svg.contains("mask="), "{svg}");
    // In the square, red; where the shadow would fall outside it, white.
    for (x, y, want) in [(25, 25, RED), (60, 25, Color::WHITE)] {
        assert!(close(at(&png, w, x, y), want), "PNG ({x}, {y})");
        assert!(close(at(&from_svg, w, x, y), want), "SVG ({x}, {y})");
    }
    assert!(differing(&png, &from_svg, 48) < 60);
}
