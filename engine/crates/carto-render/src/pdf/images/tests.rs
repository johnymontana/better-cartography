//! Image XObjects (#863): native pixel size, the flip into the destination
//! rectangle, the soft mask only for translucent pixels, sharing by pixel
//! identity, and the pixels poppler draws.
use std::process::Command;

use carto_core::display_list::{DisplayList, Group, ImageItem, ImagePixels, Item};

use super::super::{FontPolicy, PdfOptions, PdfPage, write_pdf_page};

fn image(width: u32, height: u32, rgba: Vec<u8>, dest: [f32; 4]) -> ImageItem {
    ImageItem {
        width,
        height,
        rgba: rgba.into(),
        dest,
    }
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

/// The uncompressed PDF of `dl` on a `size` page, as Latin-1 text (image
/// samples are binary).
fn written(dl: &DisplayList, size: [f64; 2]) -> String {
    let bytes = write_pdf_page(
        dl,
        &PdfPage::trimmed(size),
        &PdfOptions {
            title: None,
            compress: false,
            fonts: FontPolicy::Embed,
            effect_dpi: 300.,
        },
    )
    .unwrap();
    bytes.iter().map(|b| char::from(*b)).collect()
}

/// The dictionary and the inflated data of stream object `n` of `pdf`.
fn stream(pdf: &str, n: i32) -> (String, Vec<u8>) {
    let start = pdf
        .find(&format!("\n{n} 0 obj\n"))
        .unwrap_or_else(|| panic!("no object {n}"));
    let rest = &pdf[start..];
    let open = rest.find("stream\n").unwrap();
    let close = rest.find("\nendstream").unwrap();
    let data: Vec<u8> = rest[open + 7..close].chars().map(|c| c as u8).collect();
    let inflated = miniz_oxide::inflate::decompress_to_vec_zlib(&data).unwrap();
    (rest[..open].to_string(), inflated)
}

/// A 3 × 2 opaque image is one XObject of 3 × 2 samples whatever the size
/// it is drawn at: DeviceRGB, 8 bits, Flate, interpolated, no soft mask;
/// placed by `[w 0 0 −h x y+h] cm`, its first row at the rectangle's top.
#[test]
fn an_image_is_an_xobject_at_its_pixel_size_placed_in_its_rectangle() {
    let rgba: Vec<u8> = (0..6u8)
        .flat_map(|i| [i * 10, i * 20, i * 30, 255])
        .collect();
    let dl = list(vec![Item::Image(image(
        3,
        2,
        rgba,
        [10.0, 20.0, 300.0, 40.0],
    ))]);
    let pdf = written(&dl, [400.0, 100.0]);
    // Objects 3 and 4 are the page and its content, the image 5.
    assert!(pdf.contains("q\n300 0 0 -40 10 60 cm\n/Im5 Do\nQ"), "{pdf}");
    assert!(pdf.contains("/XObject <<\n      /Im5 5 0 R"), "{pdf}");
    let (dict, samples) = stream(&pdf, 5);
    for entry in [
        "/Subtype /Image",
        "/Width 3",
        "/Height 2",
        "/BitsPerComponent 8",
        "/Interpolate true",
        "/Filter /FlateDecode",
        "/ColorSpace /DeviceRGB",
    ] {
        assert!(dict.contains(entry), "{entry}: {dict}");
    }
    assert!(!pdf.contains("/SMask"), "an opaque image has no soft mask");
    let rgb: Vec<u8> = (0..6u8).flat_map(|i| [i * 10, i * 20, i * 30]).collect();
    assert_eq!(samples, rgb);
}

/// An image with a pixel that is not opaque has its alpha as a DeviceGray
/// soft mask of the same size; its colour samples are the unpremultiplied
/// RGB as the item has them.
#[test]
fn a_translucent_image_has_its_alpha_as_a_soft_mask() {
    let rgba = vec![200, 100, 50, 255, 200, 100, 50, 128, 0, 0, 0, 0, 9, 9, 9, 1];
    let dl = list(vec![Item::Image(image(2, 2, rgba, [0.0, 0.0, 10.0, 10.0]))]);
    let pdf = written(&dl, [10.0, 10.0]);
    let (dict, samples) = stream(&pdf, 5);
    assert!(dict.contains("/SMask 6 0 R"), "{dict}");
    assert_eq!(samples, [200, 100, 50, 200, 100, 50, 0, 0, 0, 9, 9, 9]);
    let (mask, alpha) = stream(&pdf, 6);
    for entry in [
        "/Subtype /Image",
        "/Width 2",
        "/Height 2",
        "/BitsPerComponent 8",
        "/ColorSpace /DeviceGray",
    ] {
        assert!(mask.contains(entry), "{entry}: {mask}");
    }
    assert_eq!(alpha, [255, 128, 0, 1]);
}

/// Items showing the same pixels share one XObject; other pixels with the
/// same bytes are another image. An item whose pixels do not form an
/// image, or whose rectangle is empty, draws nothing.
#[test]
fn items_with_the_same_pixels_share_one_image() {
    let pixels: ImagePixels = vec![1u8, 2, 3, 255].into();
    let shown = |dest| {
        Item::Image(ImageItem {
            width: 1,
            height: 1,
            rgba: pixels.clone(),
            dest,
        })
    };
    let mut nested = Group {
        opacity: 0.5,
        ..Group::default()
    };
    nested.push(shown([5.0, 5.0, 2.0, 2.0]));
    let dl = list(vec![
        shown([0.0, 0.0, 1.0, 1.0]),
        Item::Group(nested),
        Item::Image(image(1, 1, vec![1, 2, 3, 255], [0.0, 0.0, 1.0, 1.0])),
        Item::Image(image(2, 2, vec![1, 2, 3, 255], [0.0, 0.0, 1.0, 1.0])),
        Item::Image(image(0, 1, vec![], [0.0, 0.0, 1.0, 1.0])),
        shown([0.0, 0.0, 0.0, 1.0]),
        shown([0.0, 0.0, f32::NAN, 1.0]),
    ]);
    let pdf = written(&dl, [20.0, 20.0]);
    assert_eq!(pdf.matches("/Subtype /Image").count(), 2, "{pdf}");
    assert_eq!(pdf.matches("/Im5 Do").count(), 2, "{pdf}");
    assert_eq!(pdf.matches(" Do\n").count(), 4, "{pdf}");
    // The shared image is in the form's resources too.
    assert_eq!(pdf.matches("/Im5 5 0 R").count(), 2, "{pdf}");
}

/// `pdf` rendered by poppler at `dpi` as RGBA rows, or `None` (and a skip
/// notice) when `pdftoppm` is not installed.
fn poppler(test: &str, pdf: &[u8], dpi: u32) -> Option<(u32, Vec<u8>)> {
    if Command::new("pdftoppm").arg("-v").output().is_err() {
        eprintln!("skipped {test}: no poppler/qpdf");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.pdf");
    std::fs::write(&file, pdf).unwrap();
    let out = dir.path().join("p");
    let status = Command::new("pdftoppm")
        .args(["-r", &dpi.to_string(), "-png", "-singlefile"])
        .arg(&file)
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let png = carto_testkit::golden::read_png(&out.with_extension("png")).unwrap();
    Some((png.width, png.rgba))
}

/// Through poppler, a 2 × 2 image drawn over a 32 pt square keeps its
/// orientation (its first row at the top), and a transparent pixel shows
/// the paper.
#[test]
fn poppler_draws_the_image_the_right_way_up_with_its_mask() {
    let rgba = vec![
        255, 0, 0, 255, // top left: red
        0, 255, 0, 255, // top right: green
        0, 0, 255, 255, // bottom left: blue
        0, 0, 0, 0, // bottom right: transparent
    ];
    let dl = list(vec![Item::Image(image(2, 2, rgba, [0.0, 0.0, 32.0, 32.0]))]);
    let pdf = write_pdf_page(&dl, &PdfPage::trimmed([32.0, 32.0]), &PdfOptions::default()).unwrap();
    let test = "poppler_draws_the_image_the_right_way_up_with_its_mask";
    let Some((w, rgba)) = poppler(test, &pdf, 72) else {
        return;
    };
    let at = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    // Interpolated, so each corner is its pixel's colour mixed with a
    // little of its neighbours': the pixel's channel dominates.
    let dominant = |p: [u8; 3], channel: usize| {
        (0..3).all(|c| c == channel || p[channel] > p[c].saturating_add(100))
    };
    assert!(dominant(at(2, 2), 0), "top left {:?}", at(2, 2));
    assert!(dominant(at(29, 2), 1), "top right {:?}", at(29, 2));
    assert!(dominant(at(2, 29), 2), "bottom left {:?}", at(2, 29));
    assert!(
        at(29, 29).iter().all(|v| *v > 200),
        "bottom right shows the paper: {:?}",
        at(29, 29)
    );
}
