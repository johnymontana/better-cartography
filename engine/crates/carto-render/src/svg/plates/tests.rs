use super::*;
use crate::svg::{SvgUnit, write_svg_page};
use carto_core::display_list::{Halo, ImageItem, Path, PathItem, Stroke, TextItem};
use resvg::{tiny_skia, usvg};

const PAGE: [f64; 2] = [128.25, 128.75];
const FILM: [u32; 2] = [96, 192];
const PIXEL: [u8; 4] = [33, 133, 177, 255];

fn fixture() -> (DisplayList, u64) {
    let rgba: ImagePixels = vec![0; 4].into();
    let key = rgba.cache_identity();
    let image = ImageItem {
        width: 1,
        height: 1,
        rgba,
        dest: [0., 0., 48.125, 96.375],
    };
    let line = Item::Path(PathItem {
        path: Path::polyline(&[[7., 8.], [9., 46.], [7., 77.]]),
        fill: None,
        stroke: Some(Stroke::new(Color::BLACK, 1.5)),
        feature: None,
    });
    let mut text = TextItem::new("Lake", [12., 20.], 9., Color::BLACK);
    text.halo = Some(Halo {
        color: Color::WHITE,
        width: 1.3,
    });
    let inside = Group {
        clip: Some(Path::polygon(&[
            [0., 0.],
            [40.125, 0.],
            [40.125, 96.375],
            [0., 96.375],
        ])),
        items: vec![Item::Image(image), line, Item::Text(text)],
        ..Group::default()
    };
    let frame = Group {
        id: Some("terrain-frame-private-document-id".into()),
        name: Some("Private site name".into()),
        transform: [0.8, 0.6, -0.6, 0.8, 69.125, 4.375],
        items: vec![Item::Group(inside)],
        ..Group::default()
    };
    let mut page = DisplayList::default();
    page.root.push(Item::Group(frame));
    page.root.push(Item::Path(PathItem {
        path: Path::polygon(&[[2., 2.], [9., 2.], [6., 9.]]),
        fill: Some(Color::BLACK.into()),
        stroke: None,
        feature: None,
    }));
    (page, key)
}

fn options(outline_text: bool) -> SvgOptions {
    SvgOptions {
        unit: SvgUnit::Pt,
        outline_text,
        precision: 6,
        ..SvgOptions::default()
    }
}

fn draw(dl: &DisplayList, key: u64, outline: bool) -> String {
    let control = TerrainReadControl::new(64 << 20).unwrap();
    let mut first = 0;
    let mut file = Vec::new();
    let bytes = write_svg_plates(
        dl,
        PAGE,
        None,
        &options(outline),
        &mut file,
        SvgPlateSource {
            films: &BTreeMap::from([(key, FILM)]),
            read: &mut |id, y, h| {
                assert_eq!((id, y), (key, first));
                assert!(h <= 64);
                first += h;
                Ok(PIXEL.repeat((FILM[0] * h) as usize).into())
            },
            control: control.clone(),
            max_bytes: 1 << 20,
        },
    )
    .unwrap();
    assert_eq!(control.used_bytes(), 0);
    assert_eq!(bytes, file.len() as u64);
    assert_eq!(first, FILM[1]);
    String::from_utf8(file).unwrap()
}

#[test]
fn physical_svg_is_offline_deterministic_and_keeps_the_page_editable() {
    let (dl, key) = fixture();
    let original = dl.clone();
    let xml = draw(&dl, key, false);
    assert_eq!(dl, original);
    let (again, other_key) = fixture();
    assert_eq!(xml, draw(&again, other_key, false));
    assert!(!xml.to_lowercase().contains("private"));
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let root = doc.root_element();
    assert_eq!(root.attribute("width"), Some("128.25pt"));
    assert_eq!(root.attribute("viewBox"), Some("0 0 128.25 128.75"));
    for name in [
        "Terrain Frame 1",
        "Terrain plate",
        "Routes and leaders",
        "Lettering",
    ] {
        assert!(
            root.descendants()
                .any(|n| n.attribute("data-layer") == Some(name))
        );
    }
    let count = |tag: &str| root.descendants().filter(|n| n.has_tag_name(tag)).count();
    assert_eq!(count("clipPath"), 1);
    assert_eq!(count("image"), 1);
    assert_eq!(count("path"), 3); // clip, leader and independent artwork
    assert_eq!(count("text"), 2); // a single halo and its fill
    let image = root
        .descendants()
        .find(|n| n.has_tag_name("image"))
        .unwrap();
    assert_eq!(image.attribute("width"), Some("48.125"));
    assert!(
        image
            .ancestors()
            .any(|n| n.attribute("clip-path") == Some("url(#clip-1)"))
    );
    for node in root.descendants() {
        for attr in node.attributes().filter(|a| a.name() == "href") {
            assert!(attr.value().starts_with("data:image/png;base64,"));
        }
    }
    let outlined = draw(&dl, key, true);
    assert!(!outlined.contains("<text"));
    assert!(outlined.contains(r#"data-text="Lake""#));
}

fn raster(xml: &str, side: u32) -> Vec<u8> {
    let tree = usvg::Tree::from_str(xml, &Default::default()).unwrap();
    let mut pixels = tiny_skia::Pixmap::new(side, side).unwrap();
    let transform = tiny_skia::Transform::from_scale(
        side as f32 / tree.size().width(),
        side as f32 / tree.size().height(),
    );
    resvg::render(&tree, transform, &mut pixels.as_mut());
    pixels.take()
}

#[test]
fn resvg_matches_one_dense_rotated_image_across_every_strip_and_halo() {
    let (mut dl, key) = fixture();
    let xml = draw(&dl, key, true);
    let Item::Group(frame) = &mut dl.root.items[0] else {
        unreachable!()
    };
    let Item::Group(group) = &mut frame.items[0] else {
        unreachable!()
    };
    let Item::Image(image) = &mut group.items[0] else {
        unreachable!()
    };
    image.width = FILM[0];
    image.height = FILM[1];
    image.rgba = PIXEL.repeat((FILM[0] * FILM[1]) as usize).into();
    let dense = write_svg_page(&dl, PAGE, None, &options(true)).unwrap().svg;
    for side in [256, 783] {
        let pixels = raster(&xml, side);
        assert!(pixels.chunks_exact(4).any(|v| v == PIXEL));
        assert!(pixels == raster(&dense, side), "different pixels at {side}");
    }
}

#[test]
fn stop_bad_rows_and_excess_payload_refuse_a_partial_svg() {
    let (dl, key) = fixture();
    let control = TerrainReadControl::new(64 << 20).unwrap();
    let size = draw(&dl, key, false).len() as u64;
    for reason in ["payload", "incomplete", "stop"] {
        let mut calls = 0;
        let mut bytes = Vec::new();
        let result = write_svg_plates(
            &dl,
            PAGE,
            None,
            &options(false),
            &mut bytes,
            SvgPlateSource {
                films: &BTreeMap::from([(key, FILM)]),
                read: &mut |_, _, h| {
                    calls += 1;
                    if calls == 2 {
                        if reason == "stop" {
                            control.cancel();
                        }
                        if reason == "incomplete" {
                            return Ok(vec![0; 12].into());
                        }
                    }
                    Ok(PIXEL.repeat((FILM[0] * h) as usize).into())
                },
                control: control.clone(),
                max_bytes: if reason == "payload" { size - 1 } else { size },
            },
        );
        let message = result.unwrap_err().to_string();
        assert!(message.contains("Terrain frame 1"), "{message}");
        if reason != "payload" {
            assert_eq!(calls, 2);
        }
        assert!(!bytes.ends_with(b"</svg>\n"));
        assert_eq!(control.used_bytes(), 0);
    }
}

#[test]
fn links_and_insufficient_memory_are_refused_before_reading_or_writing() {
    let (dl, key) = fixture();
    for linked in [true, false] {
        let mut opts = options(false);
        if linked {
            opts.images = SvgImages::Link {
                prefix: "external-".into(),
            };
        }
        let control = TerrainReadControl::new(if linked { 64 << 20 } else { 32 << 10 }).unwrap();
        let mut file = Vec::new();
        let result = write_svg_plates(
            &dl,
            PAGE,
            None,
            &opts,
            &mut file,
            SvgPlateSource {
                films: &BTreeMap::from([(key, FILM)]),
                read: &mut |_, _, _| panic!("read before admission"),
                control: control.clone(),
                max_bytes: 1 << 20,
            },
        );
        let message = result.unwrap_err().to_string();
        assert_eq!(
            message.contains("Choose embedded images"),
            linked,
            "{message}"
        );
        assert!(file.is_empty());
        assert_eq!(control.used_bytes(), 0);
    }
}

#[test]
fn unsupported_inks_and_missing_or_repeated_placeholders_fail_before_output() {
    let (mut dl, key) = fixture();
    let check = |dl: &DisplayList, id| {
        let mut out = Vec::new();
        let result = write_svg_plates(
            dl,
            PAGE,
            None,
            &options(false),
            &mut out,
            SvgPlateSource {
                films: &BTreeMap::from([(id, FILM)]),
                read: &mut |_, _, _| panic!("no source read before admission"),
                control: TerrainReadControl::new(64 << 20).unwrap(),
                max_bytes: 1 << 20,
            },
        );
        assert!(out.is_empty());
        result.unwrap_err().to_string()
    };
    assert!(check(&dl, key + 1).contains("Private site name"));
    let mut duplicate = dl.clone();
    duplicate.root.push(dl.root.items[0].clone());
    assert!(check(&duplicate, key).contains("duplicated"));
    let Item::Group(frame) = &mut dl.root.items[0] else {
        unreachable!()
    };
    let Item::Group(group) = &mut frame.items[0] else {
        unreachable!()
    };
    let Item::Path(line) = &mut group.items[1] else {
        unreachable!()
    };
    line.stroke.as_mut().unwrap().paint.overprint = true;
    let e = check(&dl, key);
    assert!(
        e.contains("Private site name") && e.contains("RGB") && e.contains("overprint"),
        "{e}"
    );
}
