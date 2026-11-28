//! Several pages in one PDF (#863): each its own size and boxes, in order,
//! fonts and ExtGStates shared; a one-page document is the page.
use carto_core::display_list::{DisplayList, Group, Item, PathItem, TextItem};
use carto_core::style::Color;

use super::*;

fn list(items: Vec<Item>) -> DisplayList {
    DisplayList {
        root: Group {
            items,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn translucent() -> Item {
    Item::Path(PathItem {
        path: Path::polygon(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]),
        fill: Some(Color::rgba(10, 20, 30, 128).into()),
        stroke: None,
        feature: None,
    })
}

fn plain() -> PdfOptions {
    PdfOptions {
        title: Some("Atlas".into()),
        compress: false,
        fonts: FontPolicy::Embed,
        effect_dpi: 300.,
    }
}

/// An A2 page and an A4 page with 3 pt of bleed: page objects 3 and 5,
/// their contents 4 and 6, each with its own MediaBox, BleedBox and
/// TrimBox; the ExtGState and the font both pages use are written once.
#[test]
fn pages_keep_their_own_boxes_and_share_fonts_and_states() {
    let a2 = list(vec![
        translucent(),
        Item::Text(TextItem::new("Atlas", [20.0, 40.0], 24.0, Color::BLACK)),
    ]);
    let a4 = list(vec![
        translucent(),
        Item::Text(TextItem::new("Atlas", [20.0, 40.0], 12.0, Color::BLACK)),
    ]);
    let pages = [
        (
            &a2,
            PdfPage::trimmed([1190.55, 1683.78]),
            PdfPageLayers::default(),
        ),
        (
            &a4,
            PdfPage::with_bleed([595.0, 842.0], 3.0),
            PdfPageLayers::default(),
        ),
    ];
    let bytes = write_pdf_document(&pages, &plain()).unwrap();
    assert_eq!(bytes, write_pdf_document(&pages, &plain()).unwrap());
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/Kids [3 0 R 5 0 R]\n  /Count 2"), "{pdf}");
    let page = |n: i32| {
        let start = pdf
            .find(&format!("\n{n} 0 obj\n<<\n  /Type /Page\n"))
            .unwrap();
        let end = start + pdf[start..].find("endobj").unwrap();
        pdf[start..end].to_string()
    };
    let (first, second) = (page(3), page(5));
    assert!(first.contains("/MediaBox [0 0 1190.55 1683.78]"), "{first}");
    assert!(first.contains("/TrimBox [0 0 1190.55 1683.78]"), "{first}");
    assert!(first.contains("/Contents 4 0 R"), "{first}");
    assert!(second.contains("/MediaBox [0 0 601 848]"), "{second}");
    assert!(second.contains("/BleedBox [0 0 601 848]"), "{second}");
    assert!(second.contains("/TrimBox [3 3 598 845]"), "{second}");
    assert!(second.contains("/Contents 6 0 R"), "{second}");
    assert!(pdf.contains("1 0 0 -1 0 1683.78 cm"), "{pdf}");
    assert!(pdf.contains("1 0 0 -1 0 848 cm"), "{pdf}");
    assert_eq!(pdf.matches("/Type /ExtGState").count(), 1, "{pdf}");
    assert_eq!(pdf.matches("/Subtype /Type0").count(), 1, "{pdf}");
    assert_eq!(pdf.matches("/Title (Atlas)").count(), 1, "{pdf}");
}

/// The one-page document is `write_pdf_page`'s page; no pages, or a page
/// of no size, is refused.
#[test]
fn a_one_page_document_is_the_page_and_no_pages_is_refused() {
    let dl = list(vec![translucent()]);
    let page = PdfPage::with_bleed([30.0, 30.0], 2.0);
    assert_eq!(
        write_pdf_document(&[(&dl, page, PdfPageLayers::default())], &plain()).unwrap(),
        write_pdf_page(&dl, &page, &plain()).unwrap()
    );
    assert!(matches!(
        write_pdf_document(&[], &plain()),
        Err(PdfError::NoPages)
    ));
    assert!(matches!(
        write_pdf_document(
            &[
                (&dl, page, PdfPageLayers::default()),
                (&dl, PdfPage::trimmed([0.0, 1.0]), PdfPageLayers::default())
            ],
            &plain()
        ),
        Err(PdfError::Page(_))
    ));
}
