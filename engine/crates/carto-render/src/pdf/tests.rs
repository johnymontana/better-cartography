//! The PDF writer's operators, boxes, groups and refusals, and two of the
//! raster backend's compositing tests (`raster::tests`) mirrored through
//! poppler's `pdftoppm` where it is installed.
use std::process::Command;

use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Gradient, GradientStop, Group, ImageItem, Item, LineCap,
    LineJoin, Paint, Path, PathItem, Stroke, TextItem,
};
use carto_core::style::Color;

use super::*;

const GREY: Color = Color::rgb(128, 128, 128);

fn square(side: f32) -> Path {
    Path::polygon(&[[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]])
}

fn filled(path: Path, color: Color) -> Item {
    Item::Path(PathItem {
        path,
        fill: Some(color.into()),
        stroke: None,
        feature: None,
    })
}

fn list(items: Vec<Item>) -> DisplayList {
    DisplayList {
        root: Group {
            items,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn plain() -> PdfOptions {
    PdfOptions {
        title: None,
        compress: false,
    }
}

/// The uncompressed PDF of `dl` on a page of `size`, as text.
fn text(dl: &DisplayList, page: &PdfPage) -> String {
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
    };
    let a = write_pdf_page(&dl, &page, &opts).unwrap();
    let b = write_pdf_page(&dl, &page, &opts).unwrap();
    assert_eq!(a, b);
    let a = String::from_utf8_lossy(&a);
    assert!(a.contains("/Filter /FlateDecode"), "{a}");
}

#[test]
fn text_images_gradients_and_patterns_are_refused_naming_their_slice() {
    let refused = |dl: &DisplayList| {
        let found = unsupported(dl).expect("refused");
        let Err(PdfError::Unsupported(u)) =
            write_pdf_page(dl, &PdfPage::trimmed([10.0, 10.0]), &plain())
        else {
            panic!("written");
        };
        assert_eq!(u, found);
        (u.kind, u.slice, u.message())
    };
    let mut nested = Group::default();
    nested.push(Item::Text(TextItem::new(
        "A",
        [0.0, 0.0],
        12.0,
        Color::BLACK,
    )));
    assert_eq!(
        refused(&list(vec![
            filled(square(1.0), Color::BLACK),
            Item::Group(nested)
        ])),
        (
            UnsupportedKind::Text,
            "#857",
            "text in PDF arrives with #857".into()
        )
    );
    let image = Item::Image(ImageItem {
        width: 1,
        height: 1,
        rgba: std::sync::Arc::new(vec![0u8; 4]).into(),
        dest: [0.0, 0.0, 1.0, 1.0],
    });
    assert_eq!(
        refused(&list(vec![image])),
        (
            UnsupportedKind::Image,
            "#863",
            "images in PDF arrive with #863".into()
        )
    );
    let gradient = Paint {
        color: Color::BLACK,
        gradient: Some(Gradient::linear_at_angle(
            0.0,
            vec![
                GradientStop {
                    offset: 0.0,
                    color: Color::BLACK,
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::WHITE,
                },
            ],
        )),
        pattern: None,
    };
    let stroked = |paint: Paint, width: f32| {
        Item::Path(PathItem {
            path: square(1.0),
            fill: None,
            stroke: Some(Stroke {
                paint,
                ..Stroke::new(Color::BLACK, width)
            }),
            feature: None,
        })
    };
    assert_eq!(
        refused(&list(vec![stroked(gradient.clone(), 1.0)])),
        (
            UnsupportedKind::Gradient,
            "#875",
            "gradients and patterns in PDF arrive with #875".into()
        )
    );
    // A stroke that draws nothing paints no gradient.
    assert_eq!(unsupported(&list(vec![stroked(gradient, 0.0)])), None);
    assert_eq!(
        unsupported(&list(vec![filled(square(1.0), Color::BLACK)])),
        None
    );
    assert!(matches!(
        write_pdf_page(&list(vec![]), &PdfPage::trimmed([0.0, 10.0]), &plain()),
        Err(PdfError::Page(_))
    ));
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

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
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
