//! PDF/X-4 (#899): a fixture page meets the internal checklist
//! (`carto_testkit::pdfx`, ADR 0016's appendix) under a CMYK output
//! intent and under an RGB one; files broken on purpose fail it for the
//! intended reason; what PDF/X-4 cannot carry is refused before anything
//! is written; the same input writes the same bytes.
//!
//! The CMYK output intent is macOS's "Generic CMYK Profile", read at run
//! time and never committed (D-1); the RGB one is Little CMS's sRGB made an
//! output profile. The checklist needs `qpdf`. Each test prints `skipped …`
//! and passes where what it needs is absent.

use std::sync::Arc;

use carto_core::art::ArtId;
use carto_core::color::ColorValue;
use carto_core::display_list::{
    DisplayList, Gradient, GradientStop, Group, ImageItem, Item, Paint, Path, PathItem, TextItem,
};
use carto_core::style::Color;
use lcms2::{Profile, ProfileClassSignature};

use super::*;
use crate::pdf::{
    IccProfiles, PdfError, PdfFrame, PdfOptions, PdfPage, PdfPageLayers, write_pdf_document_with,
    write_pdfx_document,
};

const MM: f64 = 72.0 / 25.4;
/// A4 in points.
const A4: [f64; 2] = [210.0 * MM, 297.0 * MM];
/// 2026-11-01T12:03:04Z.
const DATE: PdfxDate = PdfxDate {
    unix_seconds: 1_793_534_584,
};

fn generic_cmyk(test: &str) -> Option<Arc<[u8]>> {
    let path = "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc";
    match std::fs::read(path) {
        Ok(bytes) => Some(bytes.into()),
        Err(_) => {
            eprintln!("skipped {test}: no {path}");
            None
        }
    }
}

/// Little CMS's sRGB as an output ('prtr') profile: an RGB press.
fn rgb_press() -> Arc<[u8]> {
    let mut p = Profile::new_srgb();
    p.set_device_class(ProfileClassSignature::OutputClass);
    p.icc().unwrap().into()
}

fn intent(icc: Arc<[u8]>) -> PdfxProfile {
    let read = read_output_profile(&icc).unwrap();
    let name = read.description.unwrap_or_else(|| "Custom".into());
    PdfxProfile {
        icc,
        components: read.components,
        output_condition_identifier: name.clone(),
        info: name,
        created: DATE,
    }
}

fn square(at: [f32; 2], side: f32, fill: Paint) -> Item {
    let [x, y] = at;
    Item::Path(PathItem {
        path: Path::polygon(&[[x, y], [x + side, y], [x + side, y + side], [x, y + side]]),
        fill: Some(fill),
        stroke: None,
        feature: None,
    })
}

fn tagged(value: ColorValue) -> Paint {
    Paint::tagged(Color::from(&value), &value)
}

fn press_cmyk(c: f64, m: f64, y: f64, k: f64) -> ColorValue {
    ColorValue::Cmyk {
        c,
        m,
        y,
        k,
        profile: Some("asset:press.icc".into()),
    }
}

fn reflex_blue(tint: f64) -> ColorValue {
    ColorValue::spot("Reflex Blue", tint, press_cmyk(100.0, 73.0, 0.0, 2.0))
}

/// The fixture page: process CMYK read in the press profile, Reflex Blue
/// at two tints, an sRGB fill, a translucent group, a gradient, an image,
/// text and a map frame whose layer is optional content.
fn fixture(spot: bool) -> (DisplayList, PdfPageLayers) {
    let mut items = vec![
        square(
            [30.0, 30.0],
            80.0,
            tagged(press_cmyk(0.0, 60.0, 100.0, 0.0)),
        ),
        square([130.0, 30.0], 80.0, Color::rgb(0x2a, 0x7f, 0x62).into()),
    ];
    if spot {
        items.push(square([230.0, 30.0], 80.0, tagged(reflex_blue(100.0))));
        items.push(square([330.0, 30.0], 80.0, tagged(reflex_blue(40.0))));
    }
    let mut faded = Group {
        opacity: 0.6,
        ..Group::named("Veil")
    };
    faded.push(square(
        [60.0, 60.0],
        120.0,
        tagged(press_cmyk(80.0, 0.0, 20.0, 0.0)),
    ));
    items.push(Item::Group(faded));
    let gradient = Gradient::linear_at_angle(
        0.0,
        vec![
            GradientStop {
                offset: 0.0,
                color: Color::rgb(255, 255, 255),
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(20, 60, 140),
            },
        ],
    );
    items.push(square(
        [30.0, 160.0],
        100.0,
        Paint {
            gradient: Some(Box::new(gradient)),
            ..Paint::from(Color::BLACK)
        },
    ));
    items.push(Item::Image(ImageItem {
        width: 2,
        height: 2,
        rgba: vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
        ]
        .into(),
        dest: [150.0, 160.0, 60.0, 60.0],
    }));
    items.push(Item::Text(TextItem::new(
        "Larkspur Lake",
        [40.0, 320.0],
        24.0,
        Color::rgb(0x1a, 0x2b, 0x3c),
    )));
    // A map frame (`page::frame`): its "map" group holds a layer.
    let mut map = Group::named("map");
    map.push(Item::Group(Group {
        id: Some("lakes".into()),
        name: Some("Lakes".into()),
        items: vec![square(
            [60.0, 420.0],
            50.0,
            tagged(press_cmyk(60.0, 0.0, 0.0, 0.0)),
        )],
        ..Group::default()
    }));
    items.push(Item::Group(Group {
        name: Some("Main map".into()),
        items: vec![Item::Group(map)],
        ..Group::default()
    }));
    let layers = PdfPageLayers {
        frames: vec![PdfFrame {
            id: ArtId::new(),
            name: "Main map".into(),
        }],
    };
    let dl = DisplayList {
        root: Group {
            items,
            ..Default::default()
        },
        ..Default::default()
    };
    (dl, layers)
}

fn options(compress: bool) -> PdfOptions {
    PdfOptions {
        title: Some("Tetons".into()),
        compress,
        ..PdfOptions::default()
    }
}

/// The fixture on an A4 page with 3 mm bleed as PDF/X-4 for `press`.
fn write_fixture(press: &Arc<[u8]>, spot: bool, compress: bool) -> Result<Vec<u8>, PdfError> {
    let (dl, layers) = fixture(spot);
    let mut profiles = IccProfiles::default();
    if let Some(cmyk) = generic_cmyk_bytes() {
        profiles.insert("asset:press.icc", cmyk);
    }
    write_pdfx_document(
        &[(&dl, PdfPage::with_bleed(A4, 3.0 * MM), layers)],
        &options(compress),
        &profiles,
        &intent(press.clone()),
    )
}

fn generic_cmyk_bytes() -> Option<Arc<[u8]>> {
    std::fs::read("/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc")
        .ok()
        .map(Into::into)
}

/// `pdf` through the checklist, its report printed; `None` without qpdf.
fn checked(test: &str, pdf: &[u8]) -> Option<carto_testkit::pdfx::Report> {
    let Some(report) = carto_testkit::pdfx::check_bytes(pdf) else {
        eprintln!("skipped {test}: no qpdf");
        return None;
    };
    eprintln!("{test}:\n{}", report.text());
    Some(report)
}

/// Acceptance of #899: the fixture page under the Generic CMYK output
/// intent is PDF 1.6 with the output intent, XMP, PDF/X keys, nested
/// boxes, embedded fonts, no DeviceRGB, a named layer configuration, and
/// it meets every requirement of the internal checklist. Spots stay
/// Separations and transparency stays live.
#[test]
fn a_cmyk_pdfx_page_with_spots_transparency_text_and_layers_meets_the_checklist() {
    let test = "a_cmyk_pdfx_page_with_spots_transparency_text_and_layers_meets_the_checklist";
    let Some(press) = generic_cmyk(test) else {
        return;
    };
    let pdf = write_fixture(&press, true, false).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.starts_with("%PDF-1.6"), "{}", &text[..20]);
    for present in [
        "/OutputIntents",
        "/S /GTS_PDFX",
        "/DestOutputProfile",
        "/OutputConditionIdentifier (Generic CMYK Profile)",
        "/GTS_PDFXVersion (PDF/X-4)",
        "/Trapped /False",
        "/CreationDate (D:20261101120304Z)",
        "/ModDate (D:20261101120304Z)",
        "/Title (Tetons)",
        "/Type /Metadata",
        "<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>",
        "<xmp:CreateDate>2026-11-01T12:03:04Z</xmp:CreateDate>",
        "/Separation /Reflex#20Blue",
        "/ID [",
        "/Name (Layers)",
        "/TrimBox",
        "/BleedBox",
        "/SMask",
        "/ca 0.6",
    ] {
        assert!(text.contains(present), "{present}");
    }
    // Every colour is CMYK, a spot or ICCBased sRGB; groups blend in CMYK.
    assert!(!text.contains("/DeviceRGB"), "DeviceRGB in a CMYK PDF/X");
    assert!(!text.contains(" rg\n") && !text.contains(" RG\n"));
    assert!(text.contains("/CS /DeviceCMYK"));
    assert!(text.contains("/Interpolate false"));
    let Some(report) = checked(test, &pdf) else {
        return;
    };
    assert!(report.passed(), "{}", report.text());
    // Compressed, as the session writes it, it meets them too.
    let compressed = write_fixture(&press, true, true).unwrap();
    let report = checked(test, &compressed).unwrap();
    assert!(report.passed(), "{}", report.text());
}

/// Under an RGB output intent the fixture without spots is written with
/// its CMYK ICCBased and its RGB in sRGB, groups blending in sRGB, and
/// meets the checklist.
#[test]
fn an_rgb_output_intent_writes_icc_rgb_and_meets_the_checklist() {
    let test = "an_rgb_output_intent_writes_icc_rgb_and_meets_the_checklist";
    if generic_cmyk(test).is_none() {
        // The fixture's CMYK needs its profile, or it is DeviceCMYK.
        return;
    }
    let press = rgb_press();
    let pdf = write_fixture(&press, false, false).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/N 3"));
    assert!(!text.contains("/CS /DeviceCMYK") && !text.contains("/DeviceRGB"));
    assert!(text.contains("/CS [/ICCBased"), "groups blend in sRGB");
    let Some(report) = checked(test, &pdf) else {
        return;
    };
    assert!(report.passed(), "{}", report.text());
}

/// What PDF/X-4 cannot carry is refused, and nothing is written: a spot
/// ink or DeviceCMYK under an RGB output intent, a display profile or no
/// ICC profile as the output intent, and boxes that do not nest.
#[test]
fn incompatible_options_are_refused_before_anything_is_written() {
    let rgb = rgb_press();
    let page = |dl: &DisplayList| {
        vec![(
            dl.clone(),
            PdfPage::with_bleed([200.0, 200.0], 9.0),
            PdfPageLayers::default(),
        )]
    };
    let write = |dl: &DisplayList, pdfx: &PdfxProfile, profiles: &IccProfiles| {
        let pages = page(dl);
        let refs: Vec<_> = pages.iter().map(|(d, p, l)| (d, *p, l.clone())).collect();
        write_pdfx_document(&refs, &options(false), profiles, pdfx)
    };
    let list = |items| DisplayList {
        root: Group {
            items,
            ..Default::default()
        },
        ..Default::default()
    };
    // A spot ink under an RGB press, named with its artwork.
    let spot = list(vec![Item::Group(Group {
        items: vec![square([0.0, 0.0], 10.0, tagged(reflex_blue(100.0)))],
        ..Group::named("Legend")
    })]);
    let mut profiles = IccProfiles::default();
    profiles.insert("asset:press.icc", rgb.clone());
    match write(&spot, &intent(rgb.clone()), &profiles) {
        Err(PdfError::Pdfx(r @ PdfxRefusal::SpotUnderRgb { .. })) => {
            assert_eq!(r.code(), "pdfx_incompatible");
            assert!(r.message().contains("artwork “Legend”"), "{}", r.message());
            assert!(r.message().contains("Reflex Blue"), "{}", r.message());
        }
        other => panic!("{other:?}"),
    }
    // DeviceCMYK (CMYK without a profile) under an RGB press.
    let device = list(vec![square(
        [0.0, 0.0],
        10.0,
        tagged(ColorValue::cmyk(0.0, 0.0, 0.0, 100.0)),
    )]);
    assert!(matches!(
        write(&device, &intent(rgb.clone()), &IccProfiles::default()),
        Err(PdfError::Pdfx(PdfxRefusal::DeviceCmykUnderRgb { .. }))
    ));
    // sRGB is a display ('mntr') profile, not an output intent.
    let plain = list(vec![square([0.0, 0.0], 10.0, Color::BLACK.into())]);
    let srgb = PdfxProfile {
        icc: srgb_icc(),
        components: 3,
        output_condition_identifier: "sRGB".into(),
        info: "sRGB".into(),
        created: DATE,
    };
    match write(&plain, &srgb, &IccProfiles::default()) {
        Err(PdfError::Pdfx(r @ PdfxRefusal::OutputIntent(_))) => {
            assert_eq!(r.code(), "pdfx_output_intent");
            assert!(r.message().contains("“mntr”"), "{}", r.message());
        }
        other => panic!("{other:?}"),
    }
    let garbage = PdfxProfile {
        icc: vec![0u8; 200].into(),
        ..srgb.clone()
    };
    assert!(matches!(
        write(&plain, &garbage, &IccProfiles::default()),
        Err(PdfError::Pdfx(PdfxRefusal::OutputIntent(_)))
    ));
    // Components that do not match the profile.
    let mismatched = PdfxProfile {
        components: 4,
        ..intent(rgb.clone())
    };
    assert!(matches!(
        write(&plain, &mismatched, &IccProfiles::default()),
        Err(PdfError::Pdfx(PdfxRefusal::OutputIntent(_)))
    ));
    // A TrimBox outside the BleedBox.
    let mut bad = PdfPage::with_bleed([200.0, 200.0], 9.0);
    bad.trim_box[2] = 230.0;
    let pages = [(&plain, bad, PdfPageLayers::default())];
    match write_pdfx_document(
        &pages,
        &options(false),
        &IccProfiles::default(),
        &intent(rgb),
    ) {
        Err(PdfError::Pdfx(r @ PdfxRefusal::Boxes { .. })) => {
            assert_eq!(r.code(), "pdfx_boxes");
            assert!(r.message().contains("TrimBox"), "{}", r.message());
        }
        other => panic!("{other:?}"),
    }
    // Under a CMYK press none of the colour refusals apply.
    assert!(pdfx_content_refusal(&spot, &IccProfiles::default(), 4).is_none());
    assert!(pdfx_content_refusal(&device, &IccProfiles::default(), 4).is_none());
}

/// `pdf` with every `from` replaced by `to`, of the same length, so the
/// cross-reference table still points at every object.
fn patched(pdf: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let mut out = pdf.to_vec();
    let mut found = 0;
    let mut i = 0;
    while i + from.len() <= out.len() {
        if &out[i..i + from.len()] == from {
            out[i..i + from.len()].copy_from_slice(to);
            found += 1;
            i += from.len();
        } else {
            i += 1;
        }
    }
    assert!(found > 0, "{} not found", String::from_utf8_lossy(from));
    out
}

/// `pdf` with the last number of its first TrimBox made all nines: the
/// same length, and above the BleedBox.
fn trim_box_outside(pdf: &[u8]) -> Vec<u8> {
    let key = b"/TrimBox [";
    let start = pdf.windows(key.len()).position(|w| w == key).unwrap() + key.len();
    let end = start + pdf[start..].iter().position(|b| *b == b']').unwrap();
    let at = end
        - pdf[start..end]
            .iter()
            .rev()
            .position(|b| *b == b' ')
            .unwrap();
    let mut out = pdf.to_vec();
    for b in &mut out[at..end] {
        if b.is_ascii_digit() {
            *b = b'9';
        }
    }
    out
}

/// Export the same known-good and known-bad inputs for the independent
/// validator (#914). Neither missing macOS assets nor a missing qpdf may
/// leave behind a corpus that appears to be ready for validation.
#[test]
#[ignore = "explicit local export for scripts/validate-pdfx.sh"]
fn export_pdfx_validation_corpus() {
    let dir =
        std::path::PathBuf::from(std::env::var_os("CARTO_PDFX_CORPUS").expect("output directory"));
    let press = generic_cmyk_bytes().expect("the macOS Generic CMYK print profile");
    let pdf = write_fixture(&press, true, false).unwrap();
    let compressed = write_fixture(&press, true, true).unwrap();
    let cases = [
        ("press.pdf", pdf.clone(), None),
        ("press-compressed.pdf", compressed, None),
        (
            "missing-output-intent.pdf",
            patched(&pdf, b"/OutputIntents", b"/XutputIntents"),
            Some("X4-07"),
        ),
        (
            "missing-font.pdf",
            patched(&pdf, b"/FontFile", b"/XontFile"),
            Some("X4-09"),
        ),
        ("outside-trim.pdf", trim_box_outside(&pdf), Some("X4-08")),
    ];
    for (name, data, expected) in &cases {
        let report = carto_testkit::pdfx::check_bytes(data).expect("install qpdf");
        assert_eq!(
            report.failed().into_iter().collect::<Vec<_>>(),
            expected.iter().copied().collect::<Vec<_>>(),
            "{name}: {}",
            report.text()
        );
    }
    std::fs::create_dir(&dir).expect("a new private corpus directory");
    for (name, data, _) in cases {
        std::fs::write(dir.join(name), data).unwrap();
    }
}

/// Acceptance of #899: files broken on purpose from the valid fixture
/// (uncompressed, patched byte for byte at the same length) fail the
/// checklist for the intended reason and no other: without an output
/// intent X4-07, with a font program not embedded X4-09, with a TrimBox
/// outside its BleedBox X4-08.
#[test]
fn broken_files_fail_the_checklist_for_the_intended_reason() {
    let test = "broken_files_fail_the_checklist_for_the_intended_reason";
    let Some(press) = generic_cmyk(test) else {
        return;
    };
    let pdf = write_fixture(&press, true, false).unwrap();
    let Some(valid) = checked(test, &pdf) else {
        return;
    };
    assert!(valid.passed(), "{}", valid.text());
    let cases = [
        (
            "no output intent",
            patched(&pdf, b"/OutputIntents", b"/XutputIntents"),
            "X4-07",
        ),
        (
            "an unembedded font",
            patched(&pdf, b"/FontFile", b"/XontFile"),
            "X4-09",
        ),
        (
            "a TrimBox outside its BleedBox",
            trim_box_outside(&pdf),
            "X4-08",
        ),
    ];
    for (what, broken, clause) in cases {
        let report = checked(test, &broken).unwrap();
        assert_eq!(
            report.failed().into_iter().collect::<Vec<_>>(),
            vec![clause],
            "{what}:\n{}",
            report.text()
        );
    }
}

/// The same input writes the same bytes, its file identifier and XMP
/// document id hashed from them; another date is another identifier.
/// Without PDF/X nothing PDF/X adds is written.
#[test]
fn the_same_pdfx_input_writes_the_same_bytes() {
    let press = rgb_press();
    let dl = DisplayList {
        root: Group {
            items: vec![square([0.0, 0.0], 10.0, Color::rgb(10, 20, 30).into())],
            ..Default::default()
        },
        ..Default::default()
    };
    let pages = [(
        &dl,
        PdfPage::with_bleed([100.0, 100.0], 5.0),
        PdfPageLayers::default(),
    )];
    let profiles = IccProfiles::default();
    let a = write_pdfx_document(&pages, &options(true), &profiles, &intent(press.clone())).unwrap();
    let b = write_pdfx_document(&pages, &options(true), &profiles, &intent(press.clone())).unwrap();
    assert_eq!(a, b);
    let later = PdfxProfile {
        created: PdfxDate {
            unix_seconds: DATE.unix_seconds + 1,
        },
        ..intent(press)
    };
    let c = write_pdfx_document(&pages, &options(true), &profiles, &later).unwrap();
    let id = |pdf: &[u8]| {
        let t = String::from_utf8_lossy(pdf).into_owned();
        let at = t.rfind("/ID [").unwrap();
        t[at..at + t[at..].find(']').unwrap()].to_string()
    };
    assert_ne!(id(&a), id(&c));
    let plain = write_pdf_document_with(&pages, &options(false), &profiles).unwrap();
    let plain = String::from_utf8_lossy(&plain);
    assert!(plain.starts_with("%PDF-1.7"));
    for absent in [
        "/OutputIntents",
        "/Metadata",
        "GTS_PDFX",
        "/ID",
        "ICCBased",
        "/Trapped",
    ] {
        assert!(!plain.contains(absent), "{absent}");
    }
}

/// Dates are UTC civil dates, the same instant in PDF and XMP form.
#[test]
fn pdfx_dates_are_utc_civil_dates() {
    assert_eq!(PdfxDate { unix_seconds: 0 }.xmp(), "1970-01-01T00:00:00Z");
    assert_eq!(DATE.xmp(), "2026-11-01T12:03:04Z");
    // 2000-02-29T23:59:59Z, a leap day.
    assert_eq!(
        PdfxDate {
            unix_seconds: 951_868_799
        }
        .xmp(),
        "2000-02-29T23:59:59Z"
    );
}

/// The sRGB profile RGB is tagged with is the same bytes every time: an
/// ICC 2.1 display profile of RGB data that Little CMS reads back.
#[test]
fn the_srgb_profile_is_a_fixed_icc_2_display_profile() {
    let a = srgb_icc();
    assert_eq!(&a[..], &srgb_icc()[..]);
    assert_eq!(&a[12..16], b"mntr");
    assert_eq!(&a[16..20], b"RGB ");
    assert_eq!(&a[36..40], b"acsp");
    assert_eq!(a[8], 2, "ICC version 2");
    let read = Profile::new_icc(&a).unwrap();
    assert!(read.version() < 3.0);
    // An output class makes it an RGB output intent.
    let read = read_output_profile(&rgb_press()).unwrap();
    assert_eq!(read.components, 3);
}
