//! The PDF writer's operators, boxes, groups and refusals, and the raster
//! backend's compositing tests (`raster::tests`) mirrored through poppler's
//! `pdftoppm` where it is installed: group opacity, a clipped group, a
//! clipped group in an opacity group and every blend mode (#875).
use std::process::Command;

use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Gradient, GradientStop, Group, Item, LineCap, LineJoin,
    Paint, Path, PathItem, Stroke, TextItem,
};
use carto_core::style::Color;

use super::*;

const GREY: Color = Color::rgb(128, 128, 128);

pub(super) fn square(side: f32) -> Path {
    Path::polygon(&[[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]])
}

pub(super) fn filled(path: Path, color: Color) -> Item {
    Item::Path(PathItem {
        path,
        fill: Some(color.into()),
        stroke: None,
        feature: None,
    })
}

pub(super) fn list(items: Vec<Item>) -> DisplayList {
    DisplayList {
        root: Group {
            items,
            ..Default::default()
        },
        ..Default::default()
    }
}

pub(super) fn plain() -> PdfOptions {
    PdfOptions {
        title: None,
        compress: false,
        fonts: FontPolicy::Embed,
        effect_dpi: 300.,
    }
}

/// The uncompressed PDF of `dl` on a page of `size`, as text.
pub(super) fn text(dl: &DisplayList, page: &PdfPage) -> String {
    String::from_utf8_lossy(&write_pdf_page(dl, page, &plain()).unwrap()).into_owned()
}

#[test]
fn the_page_is_flipped_into_pdf_space_with_its_boxes() {
    let dl = list(vec![filled(square(10.0), Color::BLACK)]);
    let pdf = text(&dl, &PdfPage::trimmed([200.0, 100.0]));
    assert!(pdf.starts_with("%PDF-1.7"), "{pdf}");
    assert!(pdf.contains("1 0 0 -1 0 100 cm"), "{pdf}");
    assert!(pdf.contains("/MediaBox [0 0 200 100]"), "{pdf}");
    assert!(pdf.contains("/BleedBox [0 0 200 100]"), "{pdf}");
    assert!(pdf.contains("/TrimBox [0 0 200 100]"), "{pdf}");
    assert!(pdf.contains("1 0 obj\n<<\n  /Type /Catalog"), "{pdf}");
    assert!(pdf.contains("2 0 obj\n<<\n  /Type /Pages"), "{pdf}");
    assert!(pdf.contains("3 0 obj\n<<\n  /Type /Page\n"), "{pdf}");
    assert!(pdf.contains("/Contents 4 0 R"), "{pdf}");
    // The page's transparency group, even with nothing translucent on it.
    assert!(
        pdf.contains(
            "/Group <<\n    /Type /Group\n    /S /Transparency\n    /I true\n    /CS /DeviceRGB"
        ),
        "{pdf}"
    );
    assert!(pdf.contains("/Producer (Better Cartography)"), "{pdf}");
    assert!(
        !pdf.contains("/CreationDate") && !pdf.contains("/ID"),
        "{pdf}"
    );
    // No background: the only fill is the square.
    assert_eq!(pdf.matches("\nf\n").count(), 1, "{pdf}");

    // 3 pt bleed around 100 × 50: the trim box is inset by it, in PDF's
    // y-up space.
    let pdf = text(&dl, &PdfPage::with_bleed([100.0, 50.0], 3.0));
    assert!(pdf.contains("1 0 0 -1 0 56 cm"), "{pdf}");
    assert!(pdf.contains("/MediaBox [0 0 106 56]"), "{pdf}");
    assert!(pdf.contains("/BleedBox [0 0 106 56]"), "{pdf}");
    assert!(pdf.contains("/TrimBox [3 3 103 53]"), "{pdf}");
}

#[test]
fn a_title_is_the_document_title() {
    let dl = list(vec![]);
    let pdf = write_pdf_page(
        &dl,
        &PdfPage::trimmed([10.0, 10.0]),
        &PdfOptions {
            title: Some("Sheet 1".into()),
            compress: false,
            fonts: FontPolicy::Embed,
            effect_dpi: 300.,
        },
    )
    .unwrap();
    assert!(String::from_utf8_lossy(&pdf).contains("/Title (Sheet 1)"));
}

#[test]
fn fill_rules_and_path_operators() {
    let mut ring = Path::polygon(&[[0.0, 0.0], [20.0, 0.0], [20.0, 20.0]]);
    ring.fill_rule = FillRule::EvenOdd;
    let mut curve = Path::new();
    curve
        .move_to([0.0, 0.0])
        .quad_to([3.0, 6.0], [9.0, 0.0])
        .cubic_to([1.0, 2.0], [3.0, 4.0], [5.0, 6.0]);
    let dl = list(vec![
        filled(square(10.0), Color::BLACK),
        filled(ring, Color::BLACK),
        Item::Path(PathItem {
            path: curve,
            fill: None,
            stroke: Some(Stroke::new(Color::BLACK, 1.0)),
            feature: None,
        }),
    ]);
    let pdf = text(&dl, &PdfPage::trimmed([50.0, 50.0]));
    assert!(
        pdf.contains("0 0 m\n10 0 l\n10 10 l\n0 10 l\nh\nf\n"),
        "{pdf}"
    );
    assert!(pdf.contains("20 20 l\nh\nf*\n"), "{pdf}");
    // The quadratic as the cubic it equals: (0,0) + 2/3 (3,6) and
    // (9,0) + 2/3 (−6,6).
    assert!(
        pdf.contains("0 0 m\n2 4 5 4 9 0 c\n1 2 3 4 5 6 c\nS\n"),
        "{pdf}"
    );
}

#[test]
fn strokes_set_width_caps_joins_miter_limit_and_dashes() {
    let line = |cap, join, dash: Option<Vec<f32>>| {
        Item::Path(PathItem {
            path: Path::polyline(&[[0.0, 0.0], [10.0, 10.0], [20.0, 0.0]]),
            fill: None,
            stroke: Some(Stroke {
                cap,
                join,
                dash,
                ..Stroke::new(Color::rgb(255, 0, 0), 2.5)
            }),
            feature: None,
        })
    };
    let dl = list(vec![
        line(LineCap::Butt, LineJoin::Miter, None),
        line(LineCap::Round, LineJoin::Round, Some(vec![4.0, 2.0])),
        line(LineCap::Square, LineJoin::Bevel, Some(vec![4.0])),
        // Draws nothing.
        Item::Path(PathItem {
            path: Path::polyline(&[[0.0, 0.0], [5.0, 5.0]]),
            fill: None,
            stroke: Some(Stroke::new(Color::BLACK, 0.0)),
            feature: None,
        }),
    ]);
    let pdf = text(&dl, &PdfPage::trimmed([50.0, 50.0]));
    assert!(pdf.contains("q\n2.5 w\n0 J\n0 j\n4 M\n1 0 0 RG\n"), "{pdf}");
    assert!(
        pdf.contains("q\n2.5 w\n1 J\n1 j\n4 M\n[4 2] 0 d\n1 0 0 RG\n"),
        "{pdf}"
    );
    // An odd dash draws solid, as Skia and the SVG writer do.
    assert!(pdf.contains("q\n2.5 w\n2 J\n2 j\n4 M\n1 0 0 RG\n"), "{pdf}");
    assert_eq!(pdf.matches("\nS\n").count(), 3, "{pdf}");
    assert!(!pdf.contains("0 w"), "{pdf}");
}

#[test]
fn fill_and_stroke_are_one_operator_when_opaque_and_two_passes_otherwise() {
    let item = |fill: Color, stroke: Color| {
        Item::Path(PathItem {
            path: square(10.0),
            fill: Some(fill.into()),
            stroke: Some(Stroke::new(stroke, 1.0)),
            feature: None,
        })
    };
    let pdf = text(
        &list(vec![item(Color::BLACK, Color::WHITE)]),
        &PdfPage::trimmed([20.0, 20.0]),
    );
    assert!(pdf.contains("h\nB\n"), "{pdf}");
    let half = Color::rgba(0, 0, 255, 128);
    let pdf = text(
        &list(vec![item(half, Color::BLACK), item(half, Color::BLACK)]),
        &PdfPage::trimmed([20.0, 20.0]),
    );
    assert!(!pdf.contains("\nB\n"), "{pdf}");
    assert!(pdf.contains("0 0 1 rg\n/GS5 gs\n"), "{pdf}");
    assert!(pdf.contains("h\nf\n0 0 0 RG\n0 0 m"), "{pdf}");
    // The alpha's ExtGState is written once and shared.
    assert_eq!(pdf.matches("/Type /ExtGState").count(), 1, "{pdf}");
    assert!(pdf.contains("/ca 0.5019608"), "{pdf}");
    assert!(pdf.contains("/ExtGState <<\n      /GS5 5 0 R"), "{pdf}");
}

#[test]
fn an_isolated_group_is_a_transparency_group_form_under_its_ext_g_state() {
    let mut g = Group {
        opacity: 0.5,
        blend: BlendMode::Multiply,
        transform: [2.0, 0.0, 0.0, 2.0, 10.0, 20.0],
        clip: Some(square(4.0)),
        ..Default::default()
    };
    g.push(filled(square(8.0), Color::BLACK));
    let dl = list(vec![Item::Group(g)]);
    let pdf = text(&dl, &PdfPage::trimmed([40.0, 40.0]));
    // Form 5, ExtGState 6, the document information 7.
    assert!(pdf.contains("q\n/GS6 gs\n/Fx5 Do\nQ"), "{pdf}");
    let form = &pdf[pdf.find("5 0 obj").unwrap()..];
    let form = &form[..form.find("endobj").unwrap()];
    assert!(form.contains("/Type /XObject\n  /Subtype /Form"), "{pdf}");
    assert!(pdf.contains("/BBox [-57600 -57600 57600 57600]"), "{pdf}");
    assert_eq!(
        pdf.matches("/S /Transparency\n    /I true\n    /CS /DeviceRGB")
            .count(),
        2,
        "the page's and the form's: {pdf}"
    );
    assert!(
        pdf.contains("/CA 0.5\n  /ca 0.5") || pdf.contains("/ca 0.5\n  /CA 0.5"),
        "{pdf}"
    );
    assert!(pdf.contains("/BM /Multiply"), "{pdf}");
    // The form opens with the group's transform, then its clip.
    assert!(
        pdf.contains("stream\n2 0 0 2 10 20 cm\n0 0 m\n4 0 l\n4 4 l\n0 4 l\nh\nW\nn\nq\n0 0 0 rg\n0 0 m\n8 0 l"),
        "{pdf}"
    );
    assert!(pdf.contains("/XObject <<\n      /Fx5 5 0 R"), "{pdf}");
    assert!(pdf.contains("7 0 obj\n<<\n  /Producer"), "{pdf}");

    // An even-odd clip is `W*`; a transformed group alone is `q cm … Q`.
    let mut clip = square(4.0);
    clip.fill_rule = FillRule::EvenOdd;
    let mut clipped = Group {
        clip: Some(clip),
        ..Default::default()
    };
    clipped.push(filled(square(8.0), Color::BLACK));
    let mut moved = Group {
        transform: [1.0, 0.0, 0.0, 1.0, 3.0, 4.0],
        ..Default::default()
    };
    moved.push(filled(square(8.0), Color::BLACK));
    let pdf = text(
        &list(vec![Item::Group(clipped), Item::Group(moved)]),
        &PdfPage::trimmed([40.0, 40.0]),
    );
    assert!(pdf.contains("h\nW*\nn\n"), "{pdf}");
    assert!(
        pdf.contains("Q\nq\n1 0 0 1 3 4 cm\nq\n0 0 0 rg\n0 0 m\n8 0 l"),
        "{pdf}"
    );
    assert_eq!(pdf.matches("/Subtype /Form").count(), 1, "{pdf}");
}

#[test]
fn nested_forms_have_their_own_resources() {
    let mut inner = Group {
        opacity: 0.25,
        ..Default::default()
    };
    inner.push(filled(square(8.0), Color::rgba(0, 0, 0, 128)));
    let mut outer = Group {
        blend: BlendMode::Screen,
        ..Default::default()
    };
    outer.push(Item::Group(inner));
    let pdf = text(
        &list(vec![Item::Group(outer)]),
        &PdfPage::trimmed([40.0, 40.0]),
    );
    // Outer form 5 (ExtGState 6) holds inner form 7 (ExtGState 8), which
    // holds the fill's ExtGState 9.
    assert!(pdf.contains("/Fx7 7 0 R"), "{pdf}");
    assert!(pdf.contains("/GS8 8 0 R"), "{pdf}");
    assert!(pdf.contains("/GS9 9 0 R"), "{pdf}");
    assert!(pdf.contains("/BM /Screen"), "{pdf}");
    assert_eq!(pdf.matches("/Subtype /Form").count(), 2, "{pdf}");
}

#[test]
fn the_same_list_writes_the_same_bytes() {
    let mut g = Group {
        opacity: 0.5,
        clip: Some(square(5.0)),
        ..Default::default()
    };
    g.push(filled(square(8.0), Color::rgba(10, 20, 30, 40)));
    let dl = list(vec![Item::Group(g), filled(square(3.0), Color::BLACK)]);
    let page = PdfPage::with_bleed([30.0, 30.0], 2.0);
    let opts = PdfOptions {
        title: Some("Same".into()),
        compress: true,
        fonts: FontPolicy::Embed,
        effect_dpi: 300.,
    };
    let a = write_pdf_page(&dl, &page, &opts).unwrap();
    let b = write_pdf_page(&dl, &page, &opts).unwrap();
    assert_eq!(a, b);
    let a = String::from_utf8_lossy(&a);
    assert!(a.contains("/Filter /FlateDecode"), "{a}");
}

fn two_stops(from: Color, to: Color) -> Vec<GradientStop> {
    vec![
        GradientStop {
            offset: 0.0,
            color: from,
        },
        GradientStop {
            offset: 1.0,
            color: to,
        },
    ]
}

/// A paint of `gradient` over a black fallback.
pub(super) fn graded(gradient: Gradient) -> Paint {
    Paint {
        tagged: None,
        overprint: false,
        color: Color::BLACK,
        gradient: Some(Box::new(gradient)),
        pattern: None,
    }
}

/// Gradients and patterns are written (#875), no longer refused: a linear
/// gradient as an axial shading, a radial one as a radial shading, an
/// image pattern as a coloured tiling pattern; each written once however
/// many items paint it, the same bytes every time. Text with a gradient is
/// painted in its colour, as the raster backend paints it.
#[test]
fn gradients_and_patterns_are_shadings_and_tiling_patterns_written_once() {
    let linear = graded(Gradient::linear_at_angle(
        0.0,
        two_stops(Color::BLACK, Color::WHITE),
    ));
    let radial = graded(Gradient::radial_in_bounds(two_stops(
        Color::rgb(255, 0, 0),
        Color::rgb(0, 0, 255),
    )));
    let tile = carto_core::display_list::ImageData {
        width: 2,
        height: 2,
        rgba: std::sync::Arc::new(vec![255; 16]),
    };
    let patterned = Paint {
        tagged: None,
        overprint: false,
        color: Color::WHITE,
        gradient: None,
        pattern: Some(carto_core::display_list::Pattern {
            image: std::sync::Arc::new(tile),
            scale: 1.0,
            origin: carto_core::display_list::PatternOrigin::Page,
        }),
    };
    let fill = |paint: &Paint| {
        Item::Path(PathItem {
            path: square(10.0),
            fill: Some(paint.clone()),
            stroke: None,
            feature: None,
        })
    };
    let stroked = |paint: Paint, width: f32| {
        Item::Path(PathItem {
            path: square(10.0),
            fill: None,
            stroke: Some(Stroke {
                paint,
                ..Stroke::new(Color::BLACK, width)
            }),
            feature: None,
        })
    };
    let mut text = TextItem::new("A", [0.0, 0.0], 12.0, Color::rgb(0, 128, 0));
    text.paint.gradient = linear.gradient.clone();
    let dl = list(vec![
        fill(&linear),
        fill(&linear),
        fill(&radial),
        fill(&patterned),
        fill(&patterned),
        stroked(linear.clone(), 2.0),
        // A stroke that draws nothing paints no gradient.
        stroked(radial.clone(), 0.0),
    ]);
    assert!(check(&dl).is_ok());
    assert!(check(&list(vec![Item::Text(text)])).is_ok());
    let pdf = String::from_utf8_lossy(
        &write_pdf_page(&dl, &PdfPage::trimmed([20.0, 20.0]), &plain()).unwrap(),
    )
    .into_owned();
    assert_eq!(pdf.matches("/ShadingType 2").count(), 1, "{pdf}");
    assert_eq!(pdf.matches("/ShadingType 3").count(), 1, "{pdf}");
    // The two squares and the stroke share one box: one axial pattern.
    assert_eq!(pdf.matches("/PatternType 2").count(), 2, "{pdf}");
    assert_eq!(pdf.matches("/PatternType 1").count(), 1, "{pdf}");
    assert!(pdf.contains("/PaintType 1"), "{pdf}");
    assert!(pdf.contains("/TilingType 1"), "{pdf}");
    assert!(pdf.contains("/Extend [true true]"), "{pdf}");
    assert!(pdf.contains("/Interpolate false"), "{pdf}");
    assert!(pdf.contains("/Pattern cs\n"), "{pdf}");
    assert!(pdf.contains("/Pattern CS\n"), "{pdf}");
    assert!(pdf.contains("/Pattern <<"), "{pdf}");
    // No `B` with a pattern.
    assert!(!pdf.contains("\nB\n"), "{pdf}");
    assert_eq!(pdf.matches("\nS\n").count(), 1, "{pdf}");
    let page = PdfPage::trimmed([20.0, 20.0]);
    assert_eq!(
        write_pdf_page(&dl, &page, &PdfOptions::default()).unwrap(),
        write_pdf_page(&dl, &page, &PdfOptions::default()).unwrap()
    );
    assert!(matches!(
        write_pdf_page(&list(vec![]), &PdfPage::trimmed([0.0, 10.0]), &plain()),
        Err(PdfError::Page(_))
    ));
}

/// `dl` on a page of `size` points drawn by poppler at 72 dpi and by the
/// raster backend on white, a pixel a point: (poppler's, the raster's)
/// RGBA, or `None` (and a skip notice) without poppler.
pub(crate) fn poppler_and_raster(
    test: &str,
    dl: &DisplayList,
    size: [u32; 2],
) -> Option<(Vec<u8>, Vec<u8>)> {
    let pdf = write_pdf_page(
        dl,
        &PdfPage::trimmed([f64::from(size[0]), f64::from(size[1])]),
        &PdfOptions::default(),
    )
    .unwrap();
    let (width, pixels) = poppler(test, &pdf)?;
    assert_eq!(width, size[0], "{test}");
    assert_eq!(pixels.len(), (size[0] * size[1] * 4) as usize, "{test}");
    let raster = crate::render_rgba(dl, size[0], size[1], Some(Color::WHITE)).unwrap();
    Some((pixels, raster))
}

/// Assert that poppler draws `dl` within the golden DSSIM of the raster
/// backend (see [`poppler_and_raster`]); skips without poppler.
pub(crate) fn assert_poppler_matches_raster(test: &str, dl: &DisplayList, size: [u32; 2]) {
    let Some((pdf, raster)) = poppler_and_raster(test, dl, size) else {
        return;
    };
    let score = carto_testkit::golden::dssim(&raster, &pdf, size[0], size[1]);
    eprintln!("{test}: poppler against the raster backend, DSSIM {score:e}");
    assert!(
        score < carto_testkit::golden::THRESHOLD,
        "{test}: DSSIM {score} against the raster backend"
    );
}

/// Every blend mode over a coloured base, a group of two colours (one of
/// them translucent) blended onto two base colours: poppler's pixel is
/// the raster backend's.
#[test]
fn every_blend_mode_matches_the_raster() {
    for mode in BlendMode::ALL {
        let mut g = Group {
            blend: mode,
            ..Default::default()
        };
        g.push(filled(
            Path::polygon(&[[8.0, 0.0], [24.0, 0.0], [24.0, 8.0], [8.0, 8.0]]),
            Color::rgb(100, 180, 90),
        ));
        g.push(filled(
            Path::polygon(&[[8.0, 8.0], [24.0, 8.0], [24.0, 16.0], [8.0, 16.0]]),
            Color::rgba(230, 40, 160, 160),
        ));
        let dl = list(vec![
            filled(
                Path::polygon(&[[0.0, 0.0], [16.0, 0.0], [16.0, 16.0], [0.0, 16.0]]),
                Color::rgb(200, 80, 40),
            ),
            filled(
                Path::polygon(&[[16.0, 0.0], [32.0, 0.0], [32.0, 16.0], [16.0, 16.0]]),
                Color::rgb(40, 120, 200),
            ),
            Item::Group(g),
        ]);
        let test = format!("every_blend_mode_matches_the_raster ({mode})");
        let Some((pdf, raster)) = poppler_and_raster(&test, &dl, [32, 16]) else {
            return;
        };
        for (x, y) in [(4, 4), (12, 4), (20, 4), (28, 4), (12, 12), (20, 12)] {
            let (p, r) = (pixel(&pdf, 32, x, y), pixel(&raster, 32, x, y));
            assert!(
                p.iter().zip(r).all(|(a, b)| a.abs_diff(b) <= 3),
                "{mode} at ({x}, {y}): poppler {p:?}, raster {r:?}"
            );
        }
    }
}

/// #875's acceptance: a clipped group inside a group at half opacity, as
/// `a_clipped_group_is_isolated` with an outer group around it. Both
/// groups are isolated, so the multiply group blends with nothing but the
/// clipped group's own items, and the grey is composited at half its
/// alpha over the red, as the raster backend composites it.
#[test]
fn a_clipped_group_inside_an_opacity_group_matches_the_raster() {
    let render = |clip: Option<Path>| {
        let mut multiply = Group {
            blend: BlendMode::Multiply,
            ..Default::default()
        };
        multiply.push(filled(square(16.0), GREY));
        let mut clipped = Group {
            clip,
            ..Default::default()
        };
        clipped.push(Item::Group(multiply));
        let mut outer = Group {
            opacity: 0.5,
            ..Default::default()
        };
        outer.push(Item::Group(clipped));
        let dl = list(vec![
            filled(square(16.0), Color::rgb(255, 0, 0)),
            Item::Group(outer),
        ]);
        poppler_and_raster(
            "a_clipped_group_inside_an_opacity_group_matches_the_raster",
            &dl,
            [16, 16],
        )
        .map(|(pdf, raster)| (pixel(&pdf, 16, 8, 8), pixel(&raster, 16, 8, 8)))
    };
    let near =
        |p: [u8; 4], expected: [u8; 4]| p.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2);
    for clip in [Some(square(16.0)), Some(square(8.0)), None] {
        let Some((pdf, raster)) = render(clip.clone()) else {
            return;
        };
        assert!(
            near(pdf, raster),
            "{clip:?}: poppler {pdf:?}, raster {raster:?}"
        );
    }
    let (pdf, _) = render(Some(square(16.0))).unwrap();
    assert!(
        near(pdf, [192, 64, 64, 255]),
        "half the grey over the red, got {pdf:?}"
    );
    // Outside a smaller clip, only the red.
    let mut multiply = Group {
        blend: BlendMode::Multiply,
        ..Default::default()
    };
    multiply.push(filled(square(16.0), GREY));
    let mut clipped = Group {
        clip: Some(square(4.0)),
        ..Default::default()
    };
    clipped.push(Item::Group(multiply));
    let mut outer = Group {
        opacity: 0.5,
        ..Default::default()
    };
    outer.push(Item::Group(clipped));
    let dl = list(vec![
        filled(square(16.0), Color::rgb(255, 0, 0)),
        Item::Group(outer),
    ]);
    let (pdf, raster) = poppler_and_raster(
        "a_clipped_group_inside_an_opacity_group_matches_the_raster",
        &dl,
        [16, 16],
    )
    .unwrap();
    for (x, y) in [(2, 2), (12, 12)] {
        assert!(near(pixel(&pdf, 16, x, y), pixel(&raster, 16, x, y)));
    }
    assert!(near(pixel(&pdf, 16, 12, 12), [255, 0, 0, 255]));
}

/// `pdf` rendered by poppler at 72 dpi as RGB rows, or `None` (and a
/// skip notice) when `pdftoppm` is not installed.
fn poppler(test: &str, pdf: &[u8]) -> Option<(u32, Vec<u8>)> {
    if Command::new("pdftoppm").arg("-v").output().is_err() {
        eprintln!("skipped {test}: no poppler/qpdf");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.pdf");
    std::fs::write(&file, pdf).unwrap();
    let out = dir.path().join("p");
    let status = Command::new("pdftoppm")
        .args(["-r", "72", "-png", "-singlefile"])
        .arg(&file)
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let png = carto_testkit::golden::read_png(&out.with_extension("png")).unwrap();
    Some((png.width, png.rgba))
}

pub(super) fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

/// `raster::tests::group_opacity_blends_with_background` through poppler.
#[test]
fn group_opacity_blends_with_background() {
    let mut g = Group {
        opacity: 0.5,
        ..Default::default()
    };
    g.push(filled(square(16.0), Color::BLACK));
    let dl = list(vec![Item::Group(g)]);
    let pdf = write_pdf_page(&dl, &PdfPage::trimmed([16.0, 16.0]), &PdfOptions::default()).unwrap();
    let Some((w, rgba)) = poppler("group_opacity_blends_with_background", &pdf) else {
        return;
    };
    let p = pixel(&rgba, w, 8, 8);
    assert!(
        (120..=136).contains(&p[0]),
        "half-transparent black over white ≈ mid grey, got {p:?}"
    );
}

/// `raster::tests::a_clipped_group_is_isolated` through poppler: a clip
/// isolates its group, so a multiply group inside blends with the clipped
/// group's own items, not with the red under it. The paper is white, so
/// the red is an item of the list.
#[test]
fn a_clipped_group_is_isolated() {
    let render = |clip: Option<Path>| {
        let mut multiply = Group {
            blend: BlendMode::Multiply,
            ..Default::default()
        };
        multiply.push(filled(square(16.0), GREY));
        let mut clipped = Group {
            clip,
            ..Default::default()
        };
        clipped.push(Item::Group(multiply));
        let dl = list(vec![
            filled(square(16.0), Color::rgb(255, 0, 0)),
            Item::Group(clipped),
        ]);
        let pdf =
            write_pdf_page(&dl, &PdfPage::trimmed([16.0, 16.0]), &PdfOptions::default()).unwrap();
        poppler("a_clipped_group_is_isolated", &pdf).map(|(w, rgba)| pixel(&rgba, w, 8, 8))
    };
    let near =
        |p: [u8; 4], expected: [u8; 4]| p.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1);
    let Some(unclipped) = render(None) else {
        return;
    };
    assert!(
        near(unclipped, [128, 0, 0, 255]),
        "grey multiplies the red under it, got {unclipped:?}"
    );
    let clipped = render(Some(square(16.0))).unwrap();
    assert!(
        near(clipped, [128, 128, 128, 255]),
        "inside the clip the grey has nothing to multiply, got {clipped:?}"
    );
}

/// The glyph origins a content stream shows, in the page's y-down points:
/// each `Tj`'s text matrix translation under the `cm`s in force (the
/// writer shows one glyph a `Tj`). Forms are not entered.
fn shown_origins(content: &str) -> Vec<[f64; 2]> {
    let mul = |m: [f64; 6], n: [f64; 6]| {
        // m then n: x' = n(m(x)).
        [
            m[0] * n[0] + m[1] * n[2],
            m[0] * n[1] + m[1] * n[3],
            m[2] * n[0] + m[3] * n[2],
            m[2] * n[1] + m[3] * n[3],
            m[4] * n[0] + m[5] * n[2] + n[4],
            m[4] * n[1] + m[5] * n[3] + n[5],
        ]
    };
    let mut ctm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut stack = Vec::new();
    let mut tm = [0.0; 6];
    let mut out = Vec::new();
    for line in content.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let nums = || -> [f64; 6] {
            let v: Vec<f64> = words[..6].iter().map(|w| w.parse().unwrap()).collect();
            [v[0], v[1], v[2], v[3], v[4], v[5]]
        };
        match words.last().copied() {
            Some("q") => stack.push(ctm),
            Some("Q") => ctm = stack.pop().unwrap(),
            Some("cm") => ctm = mul(nums(), ctm),
            Some("Tm") => tm = nums(),
            Some("Tj") => {
                let m = mul(tm, ctm);
                out.push([m[4], m[5]]);
            }
            _ => {}
        }
    }
    out
}

/// The page content stream (object 4) of an uncompressed PDF.
pub(super) fn page_content(pdf: &str) -> &str {
    let obj = &pdf[pdf.find("\n4 0 obj").unwrap()..];
    let start = obj.find("stream\n").unwrap() + "stream\n".len();
    &obj[start..obj.find("\nendstream").unwrap()]
}

/// Glyph origins of every `<text>` in `svg` as usvg lays them out, in
/// document order: the translation of each positioned glyph's transform,
/// with the PostScript name of the face usvg set it in.
fn usvg_origins(svg: &str) -> Vec<([f64; 2], String)> {
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_str(svg, &options).unwrap();
    let mut out = Vec::new();
    let mut stack = vec![tree.root()];
    while let Some(g) = stack.pop() {
        for node in g.children().iter().rev() {
            match node {
                usvg::Node::Group(child) => stack.push(child),
                usvg::Node::Text(t) => {
                    let abs = t.abs_transform();
                    for span in t.layouted() {
                        for glyph in &span.positioned_glyphs {
                            let m = abs.pre_concat(glyph.transform());
                            let face = (tree.fontdb().face(glyph.font))
                                .map(|f| f.post_script_name.clone())
                                .unwrap_or_default();
                            out.push(([f64::from(m.tx), f64::from(m.ty)], face));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// `family` at `size`, or `None` (and a skip notice for `test`) when the
/// shaper sets `sample` in another face.
fn installed(test: &str, family: &str, weight: u16, sample: &str) -> Option<TextItem> {
    let mut t = TextItem::new(sample, [20.0, 60.0], 24.0, Color::rgb(0x1a, 0x2b, 0x3c));
    t.font.family = Some(family.into());
    t.font.weight = weight;
    let shaped = crate::text::shape(&t);
    if shaped.is_empty()
        || shaped
            .iter()
            .any(|r| r.font.typeface().family_name() != family)
    {
        eprintln!("skipped {test}: {family} is not installed");
        return None;
    }
    Some(t)
}

/// The uncompressed object `n` of `pdf`, up to its `endobj`.
pub(super) fn object(pdf: &str, n: i32) -> &str {
    let obj = &pdf[pdf.find(&format!("\n{n} 0 obj")).unwrap()..];
    &obj[..obj.find("endobj").unwrap()]
}

#[test]
fn text_is_shown_glyph_by_glyph_in_an_embedded_subset_font_with_to_unicode() {
    let test = "text_is_shown_glyph_by_glyph_in_an_embedded_subset_font_with_to_unicode";
    let Some(t) = installed(test, "Georgia", 400, "Larkspur") else {
        return;
    };
    let pdf = text(
        &list(vec![Item::Text(t)]),
        &PdfPage::trimmed([300.0, 100.0]),
    );
    let content = page_content(&pdf);
    // One text object, the colour, the font at its size and each glyph
    // under its own matrix, flipped back up: 8 glyphs, two-byte CIDs 1 to
    // 7 (L a r k s p u r: the second r is CID 3 again).
    assert!(
        content.starts_with(
            "1 0 0 -1 0 100 cm\nq\n0.101960786 0.16862746 0.23529412 rg\nBT\n/F5 24 Tf\n1 0 0 \
             -1 20 60 Tm\n(\\000\\001) Tj\n1 0 0 -1 "
        ),
        "{content}"
    );
    assert_eq!(content.matches(" Tj\n").count(), 8, "{content}");
    assert!(content.ends_with("(\\000\\003) Tj\nET\nQ"), "{content}");
    // Type0 font 5: Identity-H over a CIDFontType2 with its subset as
    // FontFile2, a W array and a ToUnicode CMap.
    let type0 = object(&pdf, 5);
    assert!(type0.contains("/Subtype /Type0"), "{type0}");
    assert!(type0.contains("/Encoding /Identity-H"), "{type0}");
    let base = type0
        .split("/BaseFont /")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let (tag, name) = base.split_once('+').unwrap();
    assert_eq!(name, "Georgia");
    assert!(
        tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()),
        "{tag}"
    );
    assert!(pdf.contains("/Subtype /CIDFontType2"), "{pdf}");
    assert!(pdf.contains("/CIDToGIDMap /Identity"), "{pdf}");
    assert!(pdf.contains("/Ordering (Identity)"), "{pdf}");
    assert!(pdf.contains("/W [0 ["), "{pdf}");
    assert!(pdf.contains("/FontFile2 "), "{pdf}");
    assert!(pdf.contains("/Length1 "), "{pdf}");
    assert!(pdf.contains("/Type /FontDescriptor"), "{pdf}");
    assert!(
        pdf.contains("/Resources <<\n    /Font <<\n      /F5 5 0 R"),
        "{pdf}"
    );
    // ToUnicode: L a r k s p u.
    for (cid, unicode) in [
        (1, 'L'),
        (2, 'a'),
        (3, 'r'),
        (4, 'k'),
        (5, 's'),
        (6, 'p'),
        (7, 'u'),
    ] {
        let pair = format!("<{cid:04X}> <{:04X}>", unicode as u32);
        assert!(pdf.contains(&pair), "{pair} in {pdf}");
    }
    assert!(pdf.contains("7 beginbfchar"), "{pdf}");
    // The info dictionary is still last.
    let info = pdf.rfind("/Producer").unwrap();
    assert!(pdf[..info].contains("/FontFile2"), "{pdf}");
}

/// A ligature's glyph maps to every character it joins; a glyph shown
/// again keeps its first mapping.
#[test]
fn a_ligature_maps_to_the_characters_it_joins() {
    let Some(t) = installed(
        "a_ligature_maps_to_the_characters_it_joins",
        "Helvetica",
        400,
        "fi ffi",
    ) else {
        return;
    };
    let glyphs: usize = crate::text::shape(&t).iter().map(|r| r.glyphs.len()).sum();
    if glyphs == 6 {
        eprintln!(
            "skipped a_ligature_maps_to_the_characters_it_joins: Helvetica sets no fi ligature"
        );
        return;
    }
    let pdf = text(&list(vec![Item::Text(t)]), &PdfPage::trimmed([100.0, 50.0]));
    // fi, space, f, fi again: three CIDs.
    assert!(pdf.contains("<0001> <00660069>"), "{pdf}");
    assert!(pdf.contains("<0002> <0020>"), "{pdf}");
    assert!(pdf.contains("<0003> <0066>"), "{pdf}");
    assert!(pdf.contains("3 beginbfchar"), "{pdf}");
}

#[test]
fn text_in_an_isolated_group_has_its_font_in_the_form_resources_and_is_deterministic() {
    let test = "text_in_an_isolated_group_has_its_font_in_the_form_resources_and_is_deterministic";
    let Some(mut t) = installed(test, "Georgia", 400, "Ab") else {
        return;
    };
    t.paint = Color::rgba(0, 0, 0, 128).into();
    let mut g = Group {
        opacity: 0.5,
        clip: Some(square(100.0)),
        ..Default::default()
    };
    g.push(Item::Text(t));
    let dl = list(vec![Item::Group(g)]);
    let pdf = text(&dl, &PdfPage::trimmed([100.0, 100.0]));
    let form = object(&pdf, 5);
    assert!(form.contains("/Subtype /Form"), "{pdf}");
    // The form's font and the text's alpha are the form's resources.
    assert!(form.contains("/Font <<\n      /F8 8 0 R"), "{form}");
    assert!(form.contains("/GS7 7 0 R"), "{form}");
    assert!(!object(&pdf, 3).contains("/Font"), "{pdf}");
    let opts = PdfOptions {
        title: None,
        compress: true,
        fonts: FontPolicy::Embed,
        effect_dpi: 300.,
    };
    let page = PdfPage::trimmed([100.0, 100.0]);
    assert_eq!(
        write_pdf_page(&dl, &page, &opts).unwrap(),
        write_pdf_page(&dl, &page, &opts).unwrap()
    );
}

#[test]
fn a_halo_is_stroked_outlines_under_the_text_and_text_on_a_path_turns_each_glyph() {
    let test = "a_halo_is_stroked_outlines_under_the_text_and_text_on_a_path_turns_each_glyph";
    let Some(mut t) = installed(test, "Georgia", 400, "Ab") else {
        return;
    };
    t.halo = Some(carto_core::display_list::Halo {
        color: Color::WHITE,
        width: 1.5,
    });
    let pdf = text(
        &list(vec![Item::Text(t.clone())]),
        &PdfPage::trimmed([100.0, 100.0]),
    );
    let content = page_content(&pdf);
    // The halo: the outlines stroked 3 pt wide with round joins, then the
    // text, shown once.
    let halo = content
        .find("q\n3 w\n0 J\n1 j\n4 M\n1 1 1 RG\n")
        .expect(content);
    assert!(halo < content.find("BT").unwrap(), "{content}");
    assert_eq!(content.matches(" Tj\n").count(), 2, "{content}");
    assert_eq!(pdf.matches("/Subtype /Type0").count(), 1, "{pdf}");

    // Along a path going down: each glyph's matrix turns it a quarter.
    t.halo = None;
    t.path = Some(Path::polyline(&[[50.0, 0.0], [50.0, 100.0]]));
    t.origin = [10.0, 0.0];
    let pdf = text(
        &list(vec![Item::Text(t)]),
        &PdfPage::trimmed([100.0, 100.0]),
    );
    let origins = shown_origins(page_content(&pdf));
    assert_eq!(origins.len(), 2);
    let tm = page_content(&pdf)
        .lines()
        .find(|l| l.ends_with(" Tm"))
        .unwrap()
        .to_string();
    let m: Vec<f32> = tm
        .split_whitespace()
        .take(6)
        .map(|v| v.parse().unwrap())
        .collect();
    assert!(m[0].abs() < 1e-5 && (m[1] - 1.0).abs() < 1e-5, "{tm}");
    assert!((m[2] - 1.0).abs() < 1e-5 && m[3].abs() < 1e-5, "{tm}");
    assert!((m[4] - 50.0).abs() < 1e-3, "on the path: {tm}");
}

#[test]
fn a_synthetic_bold_is_filled_and_stroked() {
    // Georgia has no face at 900: Skia emboldens its bold.
    let Some(t) = installed(
        "a_synthetic_bold_is_filled_and_stroked",
        "Georgia",
        900,
        "A",
    ) else {
        return;
    };
    if !crate::text::shape(&t)[0].font.is_embolden() {
        eprintln!("skipped a_synthetic_bold_is_filled_and_stroked: Georgia has a face at 900");
        return;
    }
    let content = text(&list(vec![Item::Text(t)]), &PdfPage::trimmed([50.0, 50.0]));
    // 24 pt: 1/24 at 9 pt to 1/32 at 36 pt, linear between.
    let width = 24.0 * (1.0 / 24.0 + (1.0 / 32.0 - 1.0 / 24.0) * (24.0 - 9.0) / 27.0);
    assert!(content.contains("2 Tr\n"), "{content}");
    let w = content
        .lines()
        .find(|l| l.ends_with(" w"))
        .and_then(|l| l.split_whitespace().next()?.parse::<f32>().ok())
        .unwrap();
    assert!((w - width).abs() < 1e-4, "{w} {width}");
}

#[test]
fn a_restricted_font_and_a_colour_font_are_refused_naming_them() {
    // Ayuthaya's fsType is 2, restricted licence embedding.
    if let Some(t) = installed(
        "a_restricted_font_and_a_colour_font_are_refused_naming_them",
        "Ayuthaya",
        400,
        "Bangkok",
    ) {
        let dl = list(vec![filled(square(1.0), Color::BLACK), Item::Text(t)]);
        let Err(PdfError::Font(refusal)) =
            write_pdf_page(&dl, &PdfPage::trimmed([10.0, 10.0]), &plain())
        else {
            panic!("written");
        };
        assert_eq!(
            refusal,
            FontRefusal {
                family: "Ayuthaya".into(),
                reason: FontRefusalReason::Restricted
            }
        );
        assert_eq!(
            refusal.message(),
            "the font “Ayuthaya” cannot be embedded in a PDF: its licence does not permit \
             embedding; export with --fonts outline or outline the text (art.text_outline.add)"
        );
        assert!(matches!(check(&dl), Err(PdfError::Font(_))));
    }
    if let Some(t) = installed(
        "a_restricted_font_and_a_colour_font_are_refused_naming_them",
        "Apple Color Emoji",
        400,
        "\u{1F600}",
    ) {
        let Err(PdfError::Font(refusal)) = check(&list(vec![Item::Text(t)])) else {
            panic!("an emoji face is not refused");
        };
        assert_eq!(refusal.reason, FontRefusalReason::NoOutlines);
        let message = refusal.message();
        assert!(
            message.starts_with(
                "the font “Apple Color Emoji” cannot be embedded in a PDF: its glyphs are \
                 colour images"
            ) && message.contains("such as emoji")
                && !message.contains("#862"),
            "{message}"
        );
    }
}

/// A cluster whose glyphs are reordered (the Devanagari i-matra is drawn
/// before its consonant) is extracted as its text: one glyph cannot map
/// to "नि" in one label and "न" in another, so the cluster carries
/// `/ActualText`, and `pdftotext` prints both labels exactly.
#[test]
fn a_reordered_cluster_is_extracted_as_its_text() {
    let test = "a_reordered_cluster_is_extracted_as_its_text";
    let (Some(mut river), Some(mut city)) = (
        installed(test, "Kohinoor Devanagari", 400, "नदी"),
        installed(test, "Kohinoor Devanagari", 400, "दिल्ली"),
    ) else {
        return;
    };
    river.origin = [20.0, 40.0];
    city.origin = [20.0, 100.0];
    let dl = list(vec![Item::Text(river), Item::Text(city)]);
    let page = PdfPage::trimmed([200.0, 140.0]);
    let pdf = text(&dl, &page);
    assert!(
        pdf.contains("/Span <<\n  /ActualText <FEFF0926093F>"),
        "{pdf}"
    );
    assert_eq!(pdf.matches(" BDC\n").count(), pdf.matches("EMC\n").count());
    if Command::new("pdftotext").arg("-v").output().is_err() {
        eprintln!("skipped {test}: no poppler/qpdf");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.pdf");
    std::fs::write(&file, write_pdf_page(&dl, &page, &plain()).unwrap()).unwrap();
    let out = Command::new("pdftotext")
        .arg(&file)
        .arg("-")
        .output()
        .unwrap();
    assert!(out.status.success());
    let lines: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    assert_eq!(lines, ["नदी", "दिल्ली"]);
}

/// The text fixture's page (#845) compiled: (list, page size).
fn text_page() -> (DisplayList, [f64; 2]) {
    let (_, bytes) = carto_testkit::m5::read("page.text-a4");
    let page: carto_core::art::Page = serde_json::from_slice(&bytes).unwrap();
    let id = page.id;
    let mut project = carto_core::Project::new("Text");
    project.pages.push(page);
    let dl = crate::page::compile_page(&project, None, id, &Default::default()).unwrap();
    let size = crate::page::output_size(project.page(id).unwrap(), false);
    (dl, size)
}

/// #857's acceptance: the glyph origins the PDF shows are where usvg lays
/// out the SVG export's `<text>`, within #839's 0.1 pt. usvg resolves a
/// family by itself: a glyph the family the SVG names lacks may fall back
/// to another face than Skia's (槍 to Arial Unicode MS where Skia takes
/// PingFang), so the glyphs usvg sets in the named faces are compared, and
/// those are all the Latin and Greek ones.
#[test]
fn glyph_positions_match_the_svg_export_within_a_tenth_of_a_point() {
    let test = "glyph_positions_match_the_svg_export_within_a_tenth_of_a_point";
    if installed(test, "Georgia", 400, "L").is_none()
        || installed(test, "Helvetica", 400, "L").is_none()
    {
        return;
    }
    let (dl, size) = text_page();
    let pdf = text(&dl, &PdfPage::trimmed(size));
    let shown: Vec<[f64; 2]> = shown_origins(page_content(&pdf))
        .into_iter()
        .map(|[x, y]| [x, size[1] - y])
        .collect();
    // In CSS px, one a point, so usvg's coordinates are the page's points.
    let svg = crate::svg::write_svg_page(
        &dl,
        size,
        None,
        &crate::SvgOptions {
            unit: crate::SvgUnit::Px,
            precision: 6,
            ..Default::default()
        },
    )
    .unwrap()
    .svg;
    let laid_out = usvg_origins(&svg);
    assert_eq!(
        shown.len(),
        laid_out.len(),
        "one origin a glyph: {laid_out:?}"
    );
    let (expected, actual): (Vec<[f64; 2]>, Vec<[f64; 2]>) = (laid_out.iter().zip(&shown))
        .filter(|((_, face), _)| face == "Georgia" || face == "Helvetica")
        .map(|((svg, _), pdf)| (*svg, *pdf))
        .unzip();
    // "Larkspur Range" and "Ålesund · Ὄλυμπος".
    assert!(expected.len() >= 14 + 15, "{laid_out:?}");
    carto_testkit::tolerance::text_positions(&expected, &actual)
        .assert("PDF glyph origins against the SVG export's");
}

#[test]
fn the_text_page_is_written_the_same_way_twice() {
    let test = "the_text_page_is_written_the_same_way_twice";
    if installed(test, "Georgia", 400, "L").is_none() {
        return;
    }
    let (dl, size) = text_page();
    let opts = PdfOptions::default();
    let a = write_pdf_page(&dl, &PdfPage::trimmed(size), &opts).unwrap();
    let b = write_pdf_page(&dl, &PdfPage::trimmed(size), &opts).unwrap();
    assert_eq!(a, b);
}

/// `pdf` rendered by poppler's Cairo backend (`pdftocairo`) at `dpi` as
/// RGBA rows, or `None` (and a skip notice) when it is not installed.
pub(crate) fn cairo(test: &str, pdf: &[u8], dpi: u32) -> Option<carto_testkit::golden::Image> {
    if Command::new("pdftocairo").arg("-v").output().is_err() {
        eprintln!("skipped {test}: no poppler/qpdf");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.pdf");
    std::fs::write(&file, pdf).unwrap();
    let out = dir.path().join("p");
    let status = Command::new("pdftocairo")
        .args(["-png", "-singlefile", "-r", &dpi.to_string()])
        .arg(&file)
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    Some(carto_testkit::golden::read_png(&out.with_extension("png")).unwrap())
}

fn with_fonts(fonts: FontPolicy) -> PdfOptions {
    PdfOptions { fonts, ..plain() }
}

/// #862: under `OutlineAll` the text page has no font, only the glyphs'
/// outlines filled in the text's colour, and Cairo draws it as it draws
/// the page with its fonts embedded, within 0.02 DSSIM.
#[test]
fn outlined_text_has_no_font_and_draws_as_the_embedded_text_does() {
    let test = "outlined_text_has_no_font_and_draws_as_the_embedded_text_does";
    if installed(test, "Georgia", 400, "L").is_none()
        || installed(test, "Helvetica", 400, "L").is_none()
    {
        return;
    }
    let (dl, size) = text_page();
    let page = PdfPage::trimmed(size);
    let outlined = write_pdf_page(&dl, &page, &with_fonts(FontPolicy::OutlineAll)).unwrap();
    let embedded = write_pdf_page(&dl, &page, &with_fonts(FontPolicy::Embed)).unwrap();
    let text = String::from_utf8_lossy(&outlined);
    for absent in ["/Font", "/FontFile", "BT", "Tj"] {
        assert!(!text.contains(absent), "{absent} in the outlined PDF");
    }
    // The glyphs are filled paths, one a glyph run (a face of a text).
    assert!(
        page_content(&text).matches("\nh\nf\n").count() >= 3,
        "{text}"
    );
    assert!(String::from_utf8_lossy(&embedded).contains("/FontFile"));
    // The same bytes each time.
    assert_eq!(
        outlined,
        write_pdf_page(&dl, &page, &with_fonts(FontPolicy::OutlineAll)).unwrap()
    );
    let (Some(a), Some(b)) = (cairo(test, &embedded, 150), cairo(test, &outlined, 150)) else {
        return;
    };
    assert_eq!((a.width, a.height), (b.width, b.height));
    let d = carto_testkit::golden::dssim(&a.rgba, &b.rgba, a.width, a.height);
    eprintln!("outlined against embedded, pdftocairo at 150 dpi: DSSIM {d:e}");
    assert!(d <= 0.02, "outlined against embedded: DSSIM {d}");
    // Something is drawn: the page is not blank.
    assert!(b.rgba.chunks_exact(4).any(|p| p[0] < 128), "a blank page");
}

/// #862: a font whose licence forbids embedding exports under
/// `OutlineAll`, and a face without outlines (emoji) is still refused.
#[test]
fn outlining_exports_a_restricted_font_but_not_colour_glyphs() {
    let test = "outlining_exports_a_restricted_font_but_not_colour_glyphs";
    if let Some(t) = installed(test, "Ayuthaya", 400, "Bangkok") {
        let dl = list(vec![Item::Text(t)]);
        let page = PdfPage::trimmed([200.0, 100.0]);
        assert!(matches!(
            write_pdf_page(&dl, &page, &with_fonts(FontPolicy::Embed)),
            Err(PdfError::Font(_))
        ));
        assert!(check_with(&dl, FontPolicy::OutlineAll).is_ok());
        let pdf = write_pdf_page(&dl, &page, &with_fonts(FontPolicy::OutlineAll)).unwrap();
        assert!(!String::from_utf8_lossy(&pdf).contains("/Font"));
        // Refuse refuses it as Embed does.
        assert!(matches!(
            check_with(&dl, FontPolicy::Refuse),
            Err(PdfError::Font(_))
        ));
    }
    if let Some(t) = installed(test, "Apple Color Emoji", 400, "\u{1F600}") {
        let Err(PdfError::Font(refusal)) =
            check_with(&list(vec![Item::Text(t)]), FontPolicy::OutlineAll)
        else {
            panic!("colour glyphs are outlined to nothing");
        };
        assert_eq!(refusal.reason, FontRefusalReason::NoOutlines);
    }
}

/// #862: `Refuse` refuses a substituted family and a character no font
/// has before anything is written; `Embed` writes both.
#[test]
fn the_refuse_policy_refuses_substitutions_and_missing_glyphs() {
    let mut aventa = TextItem::new("Larkspur Range", [10.0, 40.0], 24.0, Color::BLACK);
    aventa.font.family = Some("Aventa Next".into());
    let dl = list(vec![filled(square(1.0), Color::BLACK), Item::Text(aventa)]);
    let page = PdfPage::trimmed([300.0, 100.0]);
    let Err(PdfError::FontPolicy(issue)) =
        write_pdf_page(&dl, &page, &with_fonts(FontPolicy::Refuse))
    else {
        panic!("a substitution is written");
    };
    assert_eq!(issue.code(), "font_substituted");
    assert!(
        issue.message().contains("“Aventa Next”"),
        "{}",
        issue.message()
    );
    assert!(write_pdf_page(&dl, &page, &with_fonts(FontPolicy::Embed)).is_ok());
    // Nested in a group, as a map frame's labels are.
    let Some(peak) = installed(
        "the_refuse_policy_refuses_substitutions_and_missing_glyphs",
        "Helvetica",
        400,
        "Peak",
    ) else {
        return;
    };
    let missing = TextItem {
        text: "Peak \u{10FFFD}".into(),
        ..peak
    };
    let mut group = Group::default();
    group.push(Item::Text(missing));
    let dl = list(vec![Item::Group(group)]);
    let Err(PdfError::FontPolicy(issue)) = check_with(&dl, FontPolicy::Refuse) else {
        panic!("a missing glyph is written");
    };
    assert_eq!(issue.code(), "missing_glyphs");
    assert!(check_with(&dl, FontPolicy::Embed).is_ok());
}

/// #862: a map frame's label is refused with its frame and layer, and a
/// remedy for a label (its layer's label style), not for artwork text.
#[test]
fn the_refuse_policy_names_a_map_label_with_its_frame_and_layer() {
    let mut label = TextItem::new("Larkspur Range", [10.0, 40.0], 12.0, Color::BLACK);
    label.font.family = Some("Aventa Next".into());
    let mut layer = Group::named("Roads");
    layer.id = Some("roads-labels".into());
    layer.push(Item::Text(label.clone()));
    let mut labels = Group::named("labels");
    labels.push(Item::Group(layer));
    let mut map = Group::named("map");
    map.push(Item::Group(labels));
    let mut frame = Group::named("Main map");
    frame.push(Item::Group(map));
    let Err(PdfError::FontPolicy(issue)) =
        check_with(&list(vec![Item::Group(frame)]), FontPolicy::Refuse)
    else {
        panic!("a substituted label is written");
    };
    assert_eq!(issue.code(), "font_substituted");
    let message = issue.message();
    assert!(
        message.starts_with(
            "map labels of layer “roads” in map frame “Main map” ask for the font “Aventa Next”"
        ),
        "{message}"
    );
    assert!(message.contains("layer.style.set_patch"), "{message}");
    assert!(!message.contains("art.text.set_family"), "{message}");
    // The same text as artwork: the artwork remedy.
    let Err(PdfError::FontPolicy(issue)) =
        check_with(&list(vec![Item::Text(label)]), FontPolicy::Refuse)
    else {
        panic!("a substituted text is written");
    };
    assert_eq!(issue.map_text, None);
    assert!(issue.message().contains("art.text.set_family"));
}

#[test]
fn pdf_compositor_keeps_later_text_after_transformed_erasure_and_effects() {
    use carto_core::display_list::Effect;
    let title = "FIRE LOOKOUT";
    let Some(mut text_item) = installed("vector title", "Helvetica", 400, title) else {
        return;
    };
    text_item.origin = [18., 39.];
    let group = |x, erase, color| Group {
        transform: [1., 0., 0., 1., x, 8.],
        knockout: erase,
        items: vec![filled(square(42.), color)],
        ..Default::default()
    };
    let glow = Group {
        name: Some("Lookout boundary".into()),
        effects: vec![Effect::Blur { sigma: 1.5 }],
        ..group(4., false, Color::rgb(124, 184, 160))
    };
    let through = Group {
        transform: [1., 0., 0., 1., 4., 0.],
        items: vec![Item::Group(group(10., true, Color::rgb(160, 0, 0)))],
        ..Default::default()
    };
    let dl = list(vec![
        Item::Group(glow),
        Item::Group(through),
        Item::Group(group(46., false, Color::rgb(225, 184, 53))),
        Item::Text(text_item),
    ]);
    let pdf = write_pdf_page(&dl, &PdfPage::trimmed([210., 70.]), &plain()).unwrap();
    let stream = String::from_utf8_lossy(&pdf);
    assert!(stream.contains("/SMask") && stream.contains("/Luminosity") && stream.contains("/TR "));
    assert!(stream.contains("/Subtype /Image") && stream.contains("BT") && stream.contains(" l"));
    assert_poppler_matches_raster("effect-cutout-text", &dl, [210, 70]);
    if Command::new("pdftotext").arg("-v").output().is_ok() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lookout.pdf");
        std::fs::write(&path, pdf).unwrap();
        let result = Command::new("pdftotext")
            .arg(path)
            .arg("-")
            .output()
            .unwrap();
        assert!(result.status.success());
        let printed = String::from_utf8_lossy(&result.stdout);
        assert!(printed.contains(title), "{printed:?}");
    }
}
