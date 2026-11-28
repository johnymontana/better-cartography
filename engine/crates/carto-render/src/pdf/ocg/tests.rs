//! Optional content (#863): one OCG per frame layer, named and numbered in
//! document order, the same twice; layer groups and their labels wrapped
//! in their OCGs; the Layers panel's order nesting group layers under
//! their frame.
use carto_core::art::ArtId;
use carto_core::display_list::{DisplayList, Group, Item, PathItem, TextItem};
use carto_core::style::Color;

use super::super::{
    FontPolicy, PdfFrame, PdfOptions, PdfPage, PdfPageLayers, optional_content_names,
    write_pdf_document, write_pdf_page,
};

fn square() -> Item {
    Item::Path(PathItem {
        path: carto_core::display_list::Path::polygon(&[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]]),
        fill: Some(Color::BLACK.into()),
        stroke: None,
        feature: None,
    })
}

fn layer(id: &str, name: &str, items: Vec<Item>) -> Item {
    Item::Group(Group {
        id: Some(id.into()),
        name: Some(name.into()),
        items,
        ..Group::default()
    })
}

/// A frame's group as `page::frame` makes it: a fill, its map (clipped)
/// holding `layers` and a `"labels"` group, then a neatline.
fn frame(name: &str, layers: Vec<Item>, labels: Vec<Item>) -> Item {
    let mut map = Group::named("map");
    map.clip = Some(carto_core::display_list::Path::polygon(&[
        [0.0, 0.0],
        [50.0, 0.0],
        [50.0, 50.0],
    ]));
    map.items = layers;
    if !labels.is_empty() {
        let mut group = Group::named("labels");
        group.items = labels;
        map.push(Item::Group(group));
    }
    Item::Group(Group {
        name: Some(name.into()),
        items: vec![square(), Item::Group(map), square()],
        ..Group::default()
    })
}

fn label_group(layer_id: &str) -> Item {
    Item::Group(Group {
        id: Some(format!("{layer_id}-labels")),
        name: Some("labels of".into()),
        items: vec![Item::Text(TextItem::new(
            "A",
            [1.0, 1.0],
            8.0,
            Color::BLACK,
        ))],
        ..Group::default()
    })
}

/// A page with two frames: "Main" with a countries layer and a group
/// layer holding rivers (labelled), "Inset" with the countries alone, in a
/// group of artwork; a rectangle between them.
fn page() -> (DisplayList, PdfPageLayers) {
    let main = frame(
        "Main",
        vec![
            layer("countries", "Countries", vec![square()]),
            layer(
                "water",
                "Water",
                vec![layer("rivers", "Rivers", vec![square()])],
            ),
        ],
        vec![label_group("rivers")],
    );
    let inset = frame(
        "Inset",
        vec![layer("countries", "Countries", vec![square()])],
        vec![],
    );
    let dl = DisplayList {
        root: Group {
            // The inset in a group of artwork (#855).
            items: vec![
                main,
                square(),
                Item::Group(Group {
                    name: Some("Group 1".into()),
                    items: vec![inset],
                    ..Group::default()
                }),
            ],
            ..Group::default()
        },
        ..Default::default()
    };
    let frames = PdfPageLayers {
        frames: vec![
            PdfFrame {
                id: ArtId::new(),
                name: "Main".into(),
            },
            PdfFrame {
                id: ArtId::new(),
                name: "Inset".into(),
            },
        ],
    };
    (dl, frames)
}

fn plain() -> PdfOptions {
    PdfOptions {
        title: None,
        compress: false,
        fonts: FontPolicy::Embed,
        effect_dpi: 300.,
    }
}

#[test]
fn each_frame_layer_is_an_ocg_named_after_its_frame_in_document_order() {
    let (dl, frames) = page();
    assert_eq!(
        optional_content_names(&dl, &frames),
        [
            "Main / Countries",
            "Main / Water",
            "Main / Rivers",
            "Inset / Countries"
        ]
    );
    let page = PdfPage::trimmed([100.0, 100.0]);
    let a = write_pdf_document(&[(&dl, page, frames.clone())], &plain()).unwrap();
    let b = write_pdf_document(&[(&dl, page, frames.clone())], &plain()).unwrap();
    assert_eq!(a, b, "the same bytes twice");
    let pdf = String::from_utf8_lossy(&a);
    // Objects 3 and 4 are the page, the OCGs 5 to 8, in order.
    for (n, name) in [
        (5, "Main / Countries"),
        (6, "Main / Water"),
        (7, "Main / Rivers"),
        (8, "Inset / Countries"),
    ] {
        assert!(
            pdf.contains(&format!(
                "{n} 0 obj\n<<\n  /Type /OCG\n  /Name ({name})\n>>"
            )),
            "{name}: {pdf}"
        );
    }
    // Every OCG on; the Layers panel nests the rivers under the water
    // group, each frame's layers under its name.
    assert!(
        pdf.contains(
            "/OCProperties <<\n    /OCGs [5 0 R 6 0 R 7 0 R 8 0 R]\n    /D <<\n      /ON [5 0 R 6 0 R \
             7 0 R 8 0 R]\n      /Order [[(Main) 5 0 R 6 0 R [7 0 R]] [(Inset) 8 0 R]]"
        ),
        "{pdf}"
    );
    // The layer groups are wrapped in their OCGs, the group layer around
    // its child; the rivers' labels in both.
    let lines = |op: &str| pdf.lines().filter(|l| l.ends_with(op)).count();
    assert_eq!((lines(" BDC"), lines("EMC")), (6, 6), "{pdf}");
    assert!(pdf.contains("/OC /oc2 BDC\n/OC /oc3 BDC\n"), "{pdf}");
    for oc in 1..=4 {
        assert!(pdf.contains(&format!("/oc{oc} {} 0 R", oc + 4)), "{pdf}");
    }
}

/// A frame the list has no map for (its map was not drawn) has no OCGs,
/// and the next frame still gets its own; a page without frames has no
/// optional content and is written as before.
#[test]
fn frames_are_matched_by_name_in_order_and_a_page_without_frames_has_none() {
    let (dl, mut frames) = page();
    frames.frames.insert(
        0,
        PdfFrame {
            id: ArtId::new(),
            name: "Unmapped".into(),
        },
    );
    assert_eq!(optional_content_names(&dl, &frames).len(), 4);
    assert_eq!(
        optional_content_names(&dl, &PdfPageLayers::default()),
        Vec::<String>::new()
    );
    let page = PdfPage::trimmed([100.0, 100.0]);
    let plain_page = write_pdf_page(&dl, &page, &plain()).unwrap();
    let pdf = String::from_utf8_lossy(&plain_page);
    assert!(
        !pdf.contains("/OCProperties") && !pdf.contains("BDC"),
        "{pdf}"
    );
    assert_eq!(
        write_pdf_document(&[(&dl, page, PdfPageLayers::default())], &plain()).unwrap(),
        plain_page
    );
}
