//! CMYK and spot inks in PDF (#868): the colour spaces, operators and
//! ExtGStates a tagged paint is written with, the refusals, and the plates
//! a separating renderer makes of a fixture page.
//!
//! The plate tests need tools and a profile that are not committed: macOS's
//! "Generic CMYK Profile" (read at run time, D-1), Ghostscript's `tiffsep`
//! device and Poppler's `pdftoppm`. Each prints `skipped …` and passes where
//! one is absent.

use std::path::Path as FsPath;
use std::process::Command;

use carto_core::art::{Appearance, AppearanceSlot, ArtKind, ArtNode, Page, Paint as ArtPaint};
use carto_core::art::{SlotId, SlotKind};
use carto_core::color::ColorValue;
use carto_core::color_profile::{DocumentColor, ProfileRef, RenderingIntent};
use carto_core::display_list::{
    BlendMode, DisplayList, FillRule, Gradient, GradientStop, Group, Item, LineCap, LineJoin,
    Paint, Path, PathItem, Stroke, TextItem,
};
use carto_core::style::Color;
use carto_core::{Assets, Project};

use super::*;
use crate::pdf::*;

fn list(items: Vec<Item>) -> DisplayList {
    DisplayList {
        root: Group {
            items,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn square(fill: Option<Paint>, stroke: Option<Stroke>) -> Item {
    Item::Path(PathItem {
        path: Path::polygon(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]),
        fill,
        stroke,
        feature: None,
    })
}

fn named(name: &str, items: Vec<Item>) -> Item {
    Item::Group(Group {
        items,
        ..Group::named(name)
    })
}

fn navy() -> ColorValue {
    ColorValue::cmyk(100.0, 72.0, 0.0, 6.0)
}

fn reflex_blue(tint: f64) -> ColorValue {
    ColorValue::spot("Reflex Blue", tint, ColorValue::cmyk(100.0, 73.0, 0.0, 2.0))
}

fn tagged(value: &ColorValue) -> Paint {
    Paint::tagged(Color::from(value), value)
}

fn plain() -> PdfOptions {
    PdfOptions {
        title: None,
        compress: false,
        fonts: crate::pdf::FontPolicy::Embed,
        effect_dpi: 300.,
    }
}

fn write(dl: &DisplayList, profiles: &IccProfiles) -> String {
    let bytes = write_pdf_document_with(
        &[(
            dl,
            PdfPage::trimmed([100.0, 100.0]),
            PdfPageLayers::default(),
        )],
        &plain(),
        profiles,
    )
    .unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// An sRGB list is written exactly as before: no colour space, no CMYK
/// group, and nothing the tagged path adds.
#[test]
fn an_srgb_list_has_no_colour_spaces_and_blends_in_rgb() {
    let dl = list(vec![square(
        Some(Color::rgb(0xcc, 0x33, 0x33).into()),
        None,
    )]);
    let pdf = write(&dl, &IccProfiles::default());
    assert!(pdf.contains("/CS /DeviceRGB"), "{pdf}");
    for absent in ["/ColorSpace", "DeviceCMYK", "/OP", "/op", "ICCBased"] {
        assert!(!pdf.contains(absent), "{absent}: {pdf}");
    }
    assert!(!has_tagged(&dl.root));
    let page = [(
        &dl,
        PdfPage::trimmed([100.0, 100.0]),
        PdfPageLayers::default(),
    )];
    assert_eq!(
        write_pdf_document(&page, &plain()).unwrap(),
        write_pdf_document_with(&page, &plain(), &IccProfiles::default()).unwrap(),
        "write_pdf_document is write_pdf_document_with no profiles"
    );
}

/// The sRGB page the baseline `tests/golden/pdf-rgb-page-before-868.pdf`
/// was written from, by the writer as it was before #868 (main at
/// 95d70f55, through this same function); it touches every path the
/// writer has for untagged colour:
/// opaque and translucent fills, a fill and stroke drawn with `B`, a
/// dashed round stroke, an even-odd fill, and opacity, multiply, clipped
/// and transformed groups.
fn rgb_page() -> DisplayList {
    let poly = |pts: &[[f32; 2]]| Path::polygon(pts);
    let mut stroked = Stroke::new(Color::rgb(20, 40, 160), 2.0);
    stroked.cap = LineCap::Round;
    stroked.join = LineJoin::Round;
    stroked.dash = Some(vec![4.0, 2.0]);
    let mut even_odd = poly(&[[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]]);
    even_odd.fill_rule = FillRule::EvenOdd;
    let both = Item::Path(PathItem {
        path: poly(&[[40.0, 5.0], [70.0, 5.0], [70.0, 35.0]]),
        fill: Some(Color::rgb(204, 51, 51).into()),
        stroke: Some(Stroke::new(Color::BLACK, 1.5)),
        feature: None,
    });
    let dashed = Item::Path(PathItem {
        path: poly(&[[5.0, 50.0], [90.0, 50.0], [90.0, 90.0]]),
        fill: Some(Color::rgba(0, 128, 0, 100).into()),
        stroke: Some(stroked),
        feature: None,
    });
    let mut faded = Group {
        opacity: 0.5,
        clip: Some(poly(&[[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]])),
        ..Default::default()
    };
    faded.push(Item::Path(PathItem {
        path: even_odd,
        fill: Some(Color::rgb(250, 200, 0).into()),
        stroke: None,
        feature: None,
    }));
    let mut multiply = Group {
        blend: BlendMode::Multiply,
        transform: [1.0, 0.0, 0.0, 1.0, 60.0, 60.0],
        ..Group::named("Badge")
    };
    multiply.push(Item::Path(PathItem {
        path: poly(&[[0.0, 0.0], [25.0, 0.0], [25.0, 25.0]]),
        fill: Some(Color::rgb(90, 160, 220).into()),
        stroke: Some(Stroke::new(Color::rgba(0, 0, 0, 128), 1.0)),
        feature: None,
    }));
    DisplayList {
        root: Group {
            items: vec![both, dashed, Item::Group(faded), Item::Group(multiply)],
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The PDF of a page, split around its document information dictionary
/// (the metadata): what comes before it, and the cross-reference entries
/// of every other object.
fn without_metadata(pdf: &[u8]) -> (Vec<u8>, Vec<String>) {
    let text = String::from_utf8_lossy(pdf);
    let info = text
        .rfind(" 0 obj\n<<\n  /Producer")
        .expect("an info dictionary");
    let start = text[..info].rfind('\n').unwrap() + 1;
    let number: usize = text[start..info].parse().unwrap();
    let xref = text.rfind("\nxref\n").unwrap();
    let entries = text[xref..]
        .lines()
        .skip(3)
        .take_while(|l| !l.starts_with("trailer"))
        .enumerate()
        .filter(|(i, _)| i + 1 != number)
        .map(|(_, l)| l.to_string())
        .collect();
    (pdf[..start].to_vec(), entries)
}

/// Acceptance of #868: an sRGB-only page writes the same PDF as before
/// tagged colour existed, apart from its metadata: every object and
/// content stream byte for byte, in the same object numbers, with no
/// colour space, no overprint and DeviceRGB transparency groups.
#[test]
fn an_rgb_only_page_writes_the_bytes_it_did_before_868() {
    let before: &[u8] = include_bytes!("../../tests/golden/pdf-rgb-page-before-868.pdf");
    let dl = rgb_page();
    let now = write_pdf_document_with(
        &[(
            &dl,
            PdfPage::with_bleed([100.0, 100.0], 3.0),
            PdfPageLayers::default(),
        )],
        &PdfOptions {
            title: Some("RGB".into()),
            compress: false,
            fonts: crate::pdf::FontPolicy::Embed,
            effect_dpi: 300.,
        },
        &IccProfiles::default(),
    )
    .unwrap();
    let text = String::from_utf8_lossy(&now);
    for absent in [
        "/ColorSpace",
        "DeviceCMYK",
        "/OP",
        "/op",
        "ICCBased",
        "Separation",
    ] {
        assert!(!text.contains(absent), "{absent}: {text}");
    }
    assert_eq!(
        text.matches("/CS /DeviceRGB").count(),
        3,
        "page and two forms"
    );
    let (now_body, now_xref) = without_metadata(&now);
    let (before_body, before_xref) = without_metadata(before);
    assert!(
        now_body == before_body,
        "the objects changed:\n{}\n--- before ---\n{}",
        String::from_utf8_lossy(&now_body),
        String::from_utf8_lossy(&before_body)
    );
    assert_eq!(now_xref, before_xref);
}

/// CMYK without a profile is DeviceCMYK, `k` and `K`, and the page blends
/// in DeviceCMYK.
#[test]
fn cmyk_without_a_profile_is_device_cmyk() {
    let k = ColorValue::cmyk(0.0, 0.0, 0.0, 100.0);
    let dl = list(vec![square(
        Some(tagged(&navy())),
        Some(Stroke {
            paint: tagged(&k),
            ..Stroke::new(Color::BLACK, 2.0)
        }),
    )]);
    let pdf = write(&dl, &IccProfiles::default());
    assert!(pdf.contains("1 0.72 0 0.06 k"), "{pdf}");
    assert!(pdf.contains("0 0 0 1 K"), "{pdf}");
    assert!(pdf.contains("/CS /DeviceCMYK"), "{pdf}");
    assert!(!pdf.contains("ICCBased") && !pdf.contains("rg"), "{pdf}");
}

/// CMYK read in a profile is ICCBased: one stream of the profile's bytes
/// with /N 4 and /Alternate /DeviceCMYK, shared by every page; a profile
/// the caller does not supply is DeviceCMYK.
#[test]
fn cmyk_in_a_profile_is_one_icc_based_space_shared_by_every_page() {
    let press = ColorValue::Cmyk {
        c: 20.0,
        m: 40.0,
        y: 60.0,
        k: 10.0,
        profile: Some("asset:press.icc".into()),
    };
    let dl = list(vec![square(Some(tagged(&press)), None)]);
    let mut profiles = IccProfiles::default();
    profiles.insert(
        "asset:press.icc",
        b"not really an ICC profile".to_vec().into(),
    );
    let page = PdfPage::trimmed([100.0, 100.0]);
    let bytes = write_pdf_document_with(
        &[
            (&dl, page, PdfPageLayers::default()),
            (&dl, page, PdfPageLayers::default()),
        ],
        &plain(),
        &profiles,
    )
    .unwrap();
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("not really an ICC profile").count(), 1, "{pdf}");
    assert_eq!(pdf.matches("/ICCBased").count(), 1, "{pdf}");
    assert!(
        pdf.contains("/N 4") && pdf.contains("/Alternate /DeviceCMYK"),
        "{pdf}"
    );
    // Objects 3 to 6 are the pages; the stream and its colour space follow.
    assert!(pdf.contains("8 0 obj\n[/ICCBased 7 0 R]"), "{pdf}");
    assert_eq!(
        pdf.matches("/CS8 cs\n0.2 0.4 0.6 0.1 scn").count(),
        2,
        "{pdf}"
    );
    assert_eq!(
        pdf.matches("/CS8 8 0 R").count(),
        2,
        "each page's resources"
    );
    let without = write(&dl, &IccProfiles::default());
    assert!(without.contains("0.2 0.4 0.6 0.1 k"), "{without}");
}

/// A spot ink is one Separation per ink name, its alternate at 100 % and a
/// Type 2 tint transform from no ink; set at tint ÷ 100.
#[test]
fn a_spot_ink_is_a_separation_with_its_alternate_and_tint() {
    let rgb_ink = ColorValue::spot("Ochre", 50.0, ColorValue::rgb(Color::rgb(204, 153, 51)));
    let dl = list(vec![
        square(Some(tagged(&reflex_blue(100.0))), None),
        square(Some(tagged(&reflex_blue(40.0))), None),
        square(Some(tagged(&rgb_ink)), None),
        Item::Text(TextItem {
            paint: tagged(&reflex_blue(40.0)),
            ..TextItem::new("Ink", [10.0, 40.0], 12.0, Color::BLACK)
        }),
    ]);
    let pdf = write(&dl, &IccProfiles::default());
    assert_eq!(
        pdf.matches("/Separation /Reflex#20Blue").count(),
        1,
        "{pdf}"
    );
    assert!(
        pdf.contains(
            "[/Separation /Reflex#20Blue /DeviceCMYK <<\n  /FunctionType 2\n  /Domain [0 1]\n  \
             /Range [0 1 0 1 0 1 0 1]\n  /C0 [0 0 0 0]\n  /C1 [1 0.73 0 0.02]\n  /N 1\n>>]"
        ),
        "{pdf}"
    );
    assert!(
        pdf.contains("/Separation /Ochre /DeviceRGB") && pdf.contains("/C0 [1 1 1]"),
        "{pdf}"
    );
    assert!(
        pdf.contains("cs\n1 scn") && pdf.contains("cs\n0.4 scn"),
        "{pdf}"
    );
    assert!(pdf.contains("cs\n0.5 scn"), "{pdf}");
    assert!(pdf.contains("/CS /DeviceCMYK"), "{pdf}");
}

/// A spot's CMYK alternate read in a supplied profile is in its ICCBased
/// space.
#[test]
fn a_spot_alternate_in_a_profile_uses_its_icc_based_space() {
    let ink = ColorValue::spot(
        "Reflex Blue",
        100.0,
        ColorValue::Cmyk {
            c: 100.0,
            m: 73.0,
            y: 0.0,
            k: 2.0,
            profile: Some("asset:press.icc".into()),
        },
    );
    let mut profiles = IccProfiles::default();
    profiles.insert("asset:press.icc", b"ICC".to_vec().into());
    let pdf = write(&list(vec![square(Some(tagged(&ink)), None)]), &profiles);
    assert!(
        pdf.contains("[/Separation /Reflex#20Blue 6 0 R <<"),
        "{pdf}"
    );
    assert!(pdf.contains("6 0 obj\n[/ICCBased 5 0 R]"), "{pdf}");
}

/// An overprinting tagged fill or stroke gets /op or /OP with /OPM 1, both
/// flags written; an overprinting sRGB paint is knocked out and warned
/// about.
#[test]
fn overprint_is_an_ext_g_state_for_tagged_paint_only() {
    let k = ColorValue::cmyk(0.0, 0.0, 0.0, 100.0);
    let over = |value: &ColorValue| Paint {
        overprint: true,
        ..tagged(value)
    };
    let dl = list(vec![
        named("Navy", vec![square(Some(tagged(&navy())), None)]),
        named(
            "Road",
            vec![square(
                None,
                Some(Stroke {
                    paint: over(&k),
                    ..Stroke::new(Color::BLACK, 2.0)
                }),
            )],
        ),
        named("Ink", vec![square(Some(over(&reflex_blue(100.0))), None)]),
    ]);
    let pdf = write(&dl, &IccProfiles::default());
    assert!(pdf.contains("/OP true\n  /op false\n  /OPM 1"), "{pdf}");
    assert!(pdf.contains("/OP false\n  /op true\n  /OPM 1"), "{pdf}");
    assert!(overprint_warnings(&dl).is_empty());

    let srgb = list(vec![named(
        "Legend",
        vec![square(
            Some(Paint {
                overprint: true,
                ..Paint::from(Color::BLACK)
            }),
            None,
        )],
    )]);
    let pdf = write(&srgb, &IccProfiles::default());
    assert!(!pdf.contains("/OP") && !pdf.contains("/op"), "{pdf}");
    assert_eq!(
        overprint_warnings(&srgb),
        [
            "artwork “Legend” overprints an sRGB colour: only CMYK and spot inks overprint, so \
          the PDF knocks it out"
        ]
    );
}

/// A CMYK paint with a gradient is drawn as its gradient, an RGB shading
/// (#875), never overprinting, while an opaque CMYK fill and stroke are one
/// `B` in DeviceCMYK with their overprint: only a paint's own colour is
/// printed in its inks.
#[test]
fn a_cmyk_paint_with_a_gradient_is_a_shading_and_its_own_colour_overprints() {
    let k = ColorValue::cmyk(0.0, 0.0, 0.0, 100.0);
    let graded = Paint {
        overprint: true,
        gradient: Some(Box::new(Gradient::linear_at_angle(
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
        ))),
        ..tagged(&navy())
    };
    let dl = list(vec![named(
        "Wash",
        vec![square(Some(graded.clone()), None)],
    )]);
    assert!(check(&dl).is_ok());
    let pdf = write(&dl, &IccProfiles::default());
    assert!(pdf.contains("/ShadingType 2"), "{pdf}");
    assert!(!pdf.contains("/op true") && !pdf.contains(" k\n"), "{pdf}");

    let both = list(vec![square(
        Some(Paint {
            overprint: true,
            ..tagged(&navy())
        }),
        Some(Stroke {
            paint: tagged(&k),
            ..Stroke::new(Color::BLACK, 2.0)
        }),
    )]);
    let pdf = write(&both, &IccProfiles::default());
    assert!(pdf.contains("/OP false\n  /op true\n  /OPM 1"), "{pdf}");
    assert!(
        pdf.contains("1 0.72 0 0.06 k\n0 0 0 1 K\n0 0 m"),
        "one B in CMYK: {pdf}"
    );
    assert!(pdf.contains("\nB\n"), "{pdf}");
}

/// A spot ink under a gradient, a pattern or a blend mode other than normal
/// is refused naming the artwork and the ink; under opacity it is written.
#[test]
fn spot_inks_under_gradients_patterns_and_blend_modes_are_refused() {
    let gradient = Paint {
        gradient: Some(Box::new(Gradient::linear_at_angle(
            0.0,
            vec![GradientStop {
                offset: 0.0,
                color: Color::WHITE,
            }],
        ))),
        ..tagged(&reflex_blue(100.0))
    };
    let refused = |dl: &DisplayList| match check(dl) {
        Err(PdfError::Spot(r)) => r,
        other => panic!("{other:?}"),
    };
    let r = refused(&list(vec![named(
        "Sea",
        vec![square(Some(gradient), None)],
    )]));
    assert_eq!(
        (r.artwork.as_deref(), r.ink.as_str(), r.reason),
        (Some("Sea"), "Reflex Blue", SpotReason::Gradient)
    );
    assert!(
        r.message()
            .starts_with("artwork “Sea” paints the spot ink “Reflex Blue” with a gradient")
    );
    assert!(
        r.message()
            .contains("never converts a spot ink to process silently")
    );
    let blended = list(vec![named(
        "Badge",
        vec![Item::Group(Group {
            blend: BlendMode::Multiply,
            items: vec![square(Some(tagged(&reflex_blue(40.0))), None)],
            ..Group::default()
        })],
    )]);
    let r = refused(&blended);
    assert_eq!(r.reason, SpotReason::Blend(BlendMode::Multiply));
    assert!(
        r.message().contains("inside the multiply blend mode"),
        "{}",
        r.message()
    );
    assert!(matches!(
        write_pdf_page(&blended, &PdfPage::trimmed([10.0, 10.0]), &plain()),
        Err(PdfError::Spot(_))
    ));
    // Opacity and a normal blend are fine, and process CMYK under a blend
    // mode too.
    let faded = list(vec![named(
        "Badge",
        vec![Item::Group(Group {
            opacity: 0.5,
            items: vec![square(Some(tagged(&reflex_blue(40.0))), None)],
            ..Group::default()
        })],
    )]);
    assert!(check(&faded).is_ok());
    let process = list(vec![Item::Group(Group {
        blend: BlendMode::Multiply,
        items: vec![square(Some(tagged(&navy())), None)],
        ..Group::default()
    })]);
    assert!(check(&process).is_ok());
    let pdf = write(&process, &IccProfiles::default());
    assert_eq!(
        pdf.matches("/CS /DeviceCMYK").count(),
        2,
        "page and form: {pdf}"
    );
}

/// An overprinting K stroke in artwork `name`.
fn k_line(name: &str) -> Item {
    let k = ColorValue::cmyk(0.0, 0.0, 0.0, 100.0);
    named(
        name,
        vec![square(
            None,
            Some(Stroke {
                paint: Paint {
                    overprint: true,
                    ..tagged(&k)
                },
                ..Stroke::new(Color::BLACK, 2.0)
            }),
        )],
    )
}

/// On a page with tagged paint, a form (a clip, opacity) whose groups all
/// blend normally is a non-isolated group, so an overprint inside it keeps
/// the inks under it; a blend mode anywhere in a form isolates it, and its
/// overprint is warned about as knocked out.
#[test]
fn forms_with_tagged_paint_are_non_isolated_unless_a_blend_mode_isolates_them() {
    let clip = || Some(Path::polygon(&[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]]));
    let navy_box = || named("Navy", vec![square(Some(tagged(&navy())), None)]);
    let dl = list(vec![
        navy_box(),
        Item::Group(Group {
            clip: clip(),
            items: vec![k_line("Road")],
            ..Group::default()
        }),
        Item::Group(Group {
            opacity: 0.9,
            items: vec![k_line("Rail")],
            ..Group::default()
        }),
    ]);
    let pdf = write(&dl, &IccProfiles::default());
    assert_eq!(pdf.matches("/I false").count(), 2, "both forms: {pdf}");
    assert_eq!(pdf.matches("/I true").count(), 1, "the page: {pdf}");
    assert!(overprint_warnings(&dl).is_empty());

    let blended = list(vec![
        navy_box(),
        Item::Group(Group {
            clip: clip(),
            items: vec![
                k_line("Road"),
                Item::Group(Group {
                    blend: BlendMode::Multiply,
                    items: vec![square(Some(tagged(&navy())), None)],
                    ..Group::default()
                }),
            ],
            ..Group::default()
        }),
    ]);
    let pdf = write(&blended, &IccProfiles::default());
    assert!(!pdf.contains("/I false"), "{pdf}");
    assert_eq!(
        pdf.matches("/I true").count(),
        3,
        "page, clip and multiply: {pdf}"
    );
    assert_eq!(
        overprint_warnings(&blended),
        [
            "artwork “Road” overprints inside a group drawn with the multiply blend mode: such \
             a group is composited on its own, so the PDF knocks out the inks under it. Use the \
             normal blend mode to overprint"
        ]
    );
}

/// A spot ink named as a colorant PDF reserves (All, None, a process ink),
/// in any case, is refused naming the artwork and the ink.
#[test]
fn spot_inks_named_as_reserved_pdf_colorants_are_refused() {
    for ink in ["All", "None", "Cyan", "Magenta", "Yellow", "Black", "black"] {
        let value = ColorValue::spot(ink, 100.0, navy());
        let dl = list(vec![named("Key", vec![square(Some(tagged(&value)), None)])]);
        let r = match check(&dl) {
            Err(PdfError::Spot(r)) => r,
            other => panic!("{ink}: {other:?}"),
        };
        assert_eq!(r.reason, SpotReason::ReservedName, "{ink}");
        let message = r.message();
        assert!(
            message.starts_with(&format!(
                "artwork “Key” paints the spot ink “{ink}”: PDF reserves that colorant name"
            )) && message.contains("never converts a spot ink to process silently"),
            "{message}"
        );
    }
    let fine = ColorValue::spot("Black 2", 100.0, navy());
    assert!(check(&list(vec![square(Some(tagged(&fine)), None)])).is_ok());
}

/// An ink painted with two alternates is two Separations of the one
/// colorant, each shown as its own alternate, and a warning naming both.
#[test]
fn a_spot_ink_with_two_alternates_is_two_separations_and_a_warning() {
    let local = ColorValue::spot(
        "Reflex Blue",
        100.0,
        ColorValue::cmyk(100.0, 80.0, 0.0, 0.0),
    );
    let dl = list(vec![
        named(
            "Swatch",
            vec![square(Some(tagged(&reflex_blue(100.0))), None)],
        ),
        named("Local", vec![square(Some(tagged(&local)), None)]),
        named(
            "Again",
            vec![square(Some(tagged(&reflex_blue(40.0))), None)],
        ),
    ]);
    let pdf = write(&dl, &IccProfiles::default());
    assert_eq!(
        pdf.matches("/Separation /Reflex#20Blue").count(),
        2,
        "{pdf}"
    );
    assert!(pdf.contains("/C1 [1 0.73 0 0.02]") && pdf.contains("/C1 [1 0.8 0 0]"));
    assert_eq!(
        spot_alternate_warnings([&dl]),
        [
            "the spot ink “Reflex Blue” has two alternates: artwork “Swatch” shows it as \
             cmyk(100,73,0,2), artwork “Local” as cmyk(100,80,0,0); both print on the one \
             “Reflex Blue” plate, so check which is meant"
        ]
    );
    let one = list(vec![
        square(Some(tagged(&reflex_blue(100.0))), None),
        square(Some(tagged(&reflex_blue(40.0))), None),
    ]);
    assert!(spot_alternate_warnings([&one, &one]).is_empty());
}

// --- The fixture page through page compilation, and its plates. ---

fn generic_cmyk() -> Option<Vec<u8>> {
    let bytes = std::fs::read("/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc").ok();
    if bytes.is_none() {
        eprintln!("skipped: no /System/Library/ColorSync/Profiles/Generic CMYK Profile.icc");
    }
    bytes
}

/// The fixture's boxes, 40 pt squares in a 200 × 100 pt page: their names,
/// top-left corners and the value inside them (where the plates are read).
const BOXES: [(&str, [f64; 2]); 4] = [
    ("Navy", [10.0, 10.0]),
    ("Black", [60.0, 10.0]),
    ("Reflex Blue 100", [110.0, 10.0]),
    ("Reflex Blue 40", [110.0, 55.0]),
];

fn box_node(name: &str, at: [f64; 2], slots: Vec<AppearanceSlot>) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Rect {
            w: 40.0,
            h: 40.0,
            corner: 0.0,
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, at[0], at[1]];
    node.appearance = Appearance::from_slots(slots);
    node
}

fn fill(value: ColorValue) -> AppearanceSlot {
    AppearanceSlot::new(SlotId::new(), SlotKind::Fill, ArtPaint::from_value(value))
}

/// Navy cmyk(100,72,0,6), a K-only black, Reflex Blue at 100 % and 40 %,
/// and a 10 pt K stroke overprinting the Navy box's lower half, in a
/// document whose working CMYK profile is `asset:press.icc`. The K line's
/// stroke slot is at `line_opacity`: below 1 the slot is a group with that
/// opacity, a form XObject in the PDF.
fn fixture_with(profile: Vec<u8>, line_opacity: f64) -> (DisplayList, Assets) {
    let mut project = Project::new("Separations");
    project.color = DocumentColor {
        working_cmyk: Some(ProfileRef::Asset("press.icc".into())),
        ..DocumentColor::default()
    };
    let mut page = Page::new("Plates", [200.0, 100.0]);
    page.items = vec![
        box_node("Navy", BOXES[0].1, vec![fill(navy())]),
        box_node(
            "Black",
            BOXES[1].1,
            vec![fill(ColorValue::cmyk(0.0, 0.0, 0.0, 100.0))],
        ),
        box_node(
            "Reflex Blue 100",
            BOXES[2].1,
            vec![fill(reflex_blue(100.0))],
        ),
        box_node("Reflex Blue 40", BOXES[3].1, vec![fill(reflex_blue(40.0))]),
    ];
    // A K outline 10 pt wide whose top edge crosses the Navy box at y = 40.
    let mut line = box_node(
        "K line",
        [5.0, 40.0],
        vec![AppearanceSlot {
            overprint: true,
            opacity: line_opacity,
            ..AppearanceSlot::new(
                SlotId::new(),
                SlotKind::stroke(10.0),
                ArtPaint::from_value(ColorValue::cmyk(0.0, 0.0, 0.0, 100.0)),
            )
        }],
    );
    line.kind = ArtKind::Rect {
        w: 50.0,
        h: 1.0,
        corner: 0.0,
    };
    page.items.push(line);
    let id = page.id;
    project.pages.push(page);
    let mut assets = Assets::new();
    assets.insert("press.icc", profile).unwrap();
    let scene = crate::SceneOptions {
        assets: assets.clone(),
        ..crate::SceneOptions::default()
    };
    let dl =
        crate::page::compile_page_with(&project, None, id, &Default::default(), &scene).unwrap();
    assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
    (dl, assets)
}

/// Points (in page points, y down) and the CMYK percent the plates hold
/// there, and the spot ink's: box centres, then the K line over Navy
/// (overprinted: Navy's C, M and Y stay).
fn expected_plates() -> Vec<([f64; 2], [f64; 4], f64)> {
    let centre = |i: usize| [BOXES[i].1[0] + 20.0, BOXES[i].1[1] + 20.0];
    vec![
        (centre(0), [100.0, 72.0, 0.0, 6.0], 0.0),
        (centre(1), [0.0, 0.0, 0.0, 100.0], 0.0),
        (centre(2), [0.0; 4], 100.0),
        (centre(3), [0.0; 4], 40.0),
        ([30.0, 40.0], [100.0, 72.0, 0.0, 100.0], 0.0),
    ]
}

fn write_fixture(dir: &FsPath) -> Option<(std::path::PathBuf, Vec<u8>)> {
    write_fixture_with(dir, 1.0)
}

fn write_fixture_with(dir: &FsPath, line_opacity: f64) -> Option<(std::path::PathBuf, Vec<u8>)> {
    let profile = generic_cmyk()?;
    let (dl, assets) = fixture_with(profile.clone(), line_opacity);
    let profiles = IccProfiles::of_lists([&dl], &assets);
    assert!(profiles.get("asset:press.icc").is_some());
    let bytes = write_pdf_document_with(
        &[(
            &dl,
            PdfPage::trimmed([200.0, 100.0]),
            PdfPageLayers::default(),
        )],
        &PdfOptions::default(),
        &profiles,
    )
    .unwrap();
    let pdf = dir.join("plates.pdf");
    std::fs::write(&pdf, bytes).unwrap();
    if let Ok(keep) = std::env::var("CARTO_KEEP_PLATES_PDF") {
        std::fs::copy(&pdf, keep).unwrap();
    }
    Some((pdf, profile))
}

fn tool(name: &str) -> bool {
    let found = Command::new(name).arg("--version").output().is_ok()
        || Command::new(name).arg("-v").output().is_ok();
    if !found {
        eprintln!("skipped: no {name}");
    }
    found
}

/// Band `band` (1-based) of the 8-bit raster at `path`, with its size.
fn read_band(path: &FsPath, band: usize) -> (Vec<u8>, usize, usize) {
    // `GTIFF_RAW:` reads CMYK as its four inks, not converted to RGBA.
    let raw = format!("GTIFF_RAW:{}", path.display());
    let ds = gdal::Dataset::open(FsPath::new(&raw)).unwrap();
    let (w, h) = ds.raster_size();
    let b = ds.rasterband(band).unwrap();
    let buf = b.read_as::<u8>((0, 0), (w, h), (w, h), None).unwrap();
    (buf.into_shape_and_vec().1, w, h)
}

/// The value of band `band` at page point `at` of a 72 dpi raster.
fn sample(plane: &(Vec<u8>, usize, usize), at: [f64; 2]) -> u8 {
    let (data, w, _) = plane;
    data[at[1] as usize * w + at[0] as usize]
}

/// The process inks of `ours` and `expected` (CMYK percent read in
/// `profile`) agree within ΔE00 1 (#839).
fn assert_process_colours(profile: &[u8], ours: &[[f64; 4]], expected: &[[f64; 4]]) {
    let p = lcms2::Profile::new_icc(profile).unwrap();
    let lab = |v: &[[f64; 4]]| -> Vec<carto_testkit::tolerance::Lab> {
        crate::color_profile::cmyk_to_lab(&p, RenderingIntent::RelativeColorimetric, v)
            .unwrap()
            .into_iter()
            .map(|[l, a, b]| carto_testkit::tolerance::Lab::new(l, a, b))
            .collect()
    };
    carto_testkit::tolerance::colors(&lab(expected), &lab(ours)).assert("process inks");
}

/// The fixture through `qpdf --check`, Poppler's renderer and its CMYK
/// overprint preview: a valid file whose process plates are the values
/// painted, the K line over Navy overprinting it.
#[test]
fn the_fixture_is_valid_and_poppler_reads_its_process_plates() {
    let dir = tempfile::tempdir().unwrap();
    let Some((pdf, profile)) = write_fixture(dir.path()) else {
        return;
    };
    if tool("qpdf") {
        let out = Command::new("qpdf")
            .arg("--check")
            .arg(&pdf)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    if !tool("pdftoppm") {
        return;
    }
    let prefix = dir.path().join("cmyk");
    let out = Command::new("pdftoppm")
        .args([
            "-r",
            "72",
            "-overprint",
            "-tiff",
            "-tiffcompression",
            "none",
        ])
        .args(["-singlefile", "-aa", "no", "-aaVector", "no"])
        .arg(&pdf)
        .arg(&prefix)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tif = dir.path().join("cmyk.tif");
    let ds = gdal::Dataset::open(FsPath::new(&format!("GTIFF_RAW:{}", tif.display()))).unwrap();
    if ds.raster_count() != 4 {
        eprintln!(
            "skipped: pdftoppm wrote {} bands, not CMYK (no Splash CMYK support)",
            ds.raster_count()
        );
        return;
    }
    let planes: Vec<_> = (1..=4).map(|b| read_band(&tif, b)).collect();
    let mut ours = Vec::new();
    let mut expected = Vec::new();
    for (at, cmyk, spot) in expected_plates() {
        // Poppler has no spot plates: the ink is its alternate, mixed
        // toward no ink by its tint.
        let want = if spot > 0.0 {
            [100.0, 73.0, 0.0, 2.0].map(|v| v * spot / 100.0)
        } else {
            cmyk
        };
        let got = [0, 1, 2, 3].map(|i| f64::from(sample(&planes[i], at)) / 2.55);
        if cmyk == [0.0, 0.0, 0.0, 100.0] {
            assert_eq!(
                got.map(|v| v.round()),
                [0.0, 0.0, 0.0, 100.0],
                "K only at {at:?}"
            );
        }
        ours.push(got);
        expected.push(want);
    }
    assert_process_colours(&profile, &ours, &expected);
}

/// Ghostscript's `tiffsep` on the fixture, with the same CMYK profile as
/// its output and default CMYK profile (so ICCBased CMYK maps to itself
/// and DeviceCMYK is not converted): C, M, Y, K and
/// Reflex Blue plates, the spot and K-only plates within 1/255, the
/// process inks within ΔE00 1.
#[test]
fn ghostscript_tiffsep_writes_process_and_reflex_blue_plates() {
    if !tool("gs") {
        eprintln!(
            "skipped ghostscript_tiffsep_writes_process_and_reflex_blue_plates: no ghostscript"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let Some((pdf, profile)) = write_fixture(dir.path()) else {
        return;
    };
    let (planes, spot) = tiffsep(dir.path(), &pdf, &profile);
    // #892: compare the native preview's whole-page average coverage,
    // including the overprinting stroke, against the independent plates.
    let (display, _) = fixture_with(profile.clone(), 1.0);
    let preview = crate::separations::separate(&display, [200.0, 100.0], true).unwrap();
    assert_eq!(preview.plates.len(), 5);
    for (plate, (data, _, _)) in preview.plates.iter().zip(planes.iter().chain([&spot])) {
        let mean =
            data.iter().map(|v| u64::from(*v)).sum::<u64>() as f64 / (255.0 * data.len() as f64);
        eprintln!("\nCoverage {}: preview {:.6} reference {:.6}", plate.name, plate.coverage, mean);
        assert!(
            (plate.coverage - mean).abs() <= 0.01,
            "{}: {} vs {mean}",
            plate.name,
            plate.coverage
        );
    }

    let mut ours = Vec::new();
    let mut expected = Vec::new();
    for (at, cmyk, tint) in expected_plates() {
        let got = [0, 1, 2, 3].map(|i| sample(&planes[i], at));
        let ink = sample(&spot, at);
        let want_ink = (tint * 2.55).round() as i32;
        assert!(
            (i32::from(ink) - want_ink).abs() <= 1,
            "Reflex Blue at {at:?}: {ink}"
        );
        if cmyk[3] == 100.0 && cmyk[0] > 0.0 {
            // The overprinting K line: Navy's cyan and magenta are still
            // under it (a knockout would leave 0), its black is solid.
            assert!(
                got[0] >= 250 && got[1].abs_diff(184) <= 3 && got[3] >= 250,
                "overprint at {at:?}: {got:?}"
            );
        }
        if tint > 0.0 || cmyk == [0.0, 0.0, 0.0, 100.0] {
            // The spot boxes print no process ink; K-only only K.
            let want = cmyk.map(|v| (v * 2.55).round() as i32);
            for (g, w) in got.iter().zip(want) {
                assert!(
                    (i32::from(*g) - w).abs() <= 1,
                    "{at:?}: {got:?} vs {want:?}"
                );
            }
        } else {
            ours.push(got.map(|v| f64::from(v) / 2.55));
            expected.push(cmyk);
        }
    }
    assert_process_colours(&profile, &ours, &expected);
}

/// An 8-bit ink-coverage plane (255 full ink) and its size.
type Plane = (Vec<u8>, usize, usize);

/// Ghostscript's `tiffsep` plates of `pdf` at 72 dpi, with `profile` as its
/// output and default CMYK profile: C, M, Y, K and Reflex Blue.
fn tiffsep(dir: &FsPath, pdf: &FsPath, profile: &[u8]) -> ([Plane; 4], Plane) {
    let icc = dir.join("press.icc");
    std::fs::write(&icc, profile).unwrap();
    let out_file = dir.join("plates.tif");
    let out = Command::new("gs")
        .args([
            "-q",
            "-dNOPAUSE",
            "-dBATCH",
            "-dSAFER",
            "-sDEVICE=tiffsep",
            "-r72",
        ])
        .args([
            "-dGraphicsAlphaBits=1",
            "-dTextAlphaBits=1",
            "-dOverprint=/enable",
        ])
        .arg(format!("-sOutputICCProfile={}", icc.display()))
        // DeviceCMYK (the overprinting K line) is read in the output
        // condition, as a press RIP does and as #899's output intent will
        // declare; Ghostscript's own default would be SWOP.
        .arg(format!("-sDefaultCMYKProfile={}", icc.display()))
        .arg(format!("-sOutputFile={}", out_file.display()))
        .arg(pdf)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plate = |name: &str| -> Plane {
        let path = dir.join(format!("plates({name}).tif"));
        assert!(
            path.exists(),
            "no {name} plate: {:?}",
            std::fs::read_dir(dir).unwrap().collect::<Vec<_>>()
        );
        let ds = gdal::Dataset::open(&path).unwrap();
        use gdal::Metadata as _;
        let white_is_zero = ds
            .metadata_item("MINISWHITE", "IMAGE_STRUCTURE")
            .is_some_and(|v| v == "YES");
        let (data, w, h) = read_band(&path, 1);
        // Ink coverage, 255 for full ink, whatever the photometric.
        let data = if white_is_zero {
            data
        } else {
            data.into_iter().map(|v| 255 - v).collect()
        };
        (data, w, h)
    };
    let planes = ["Cyan", "Magenta", "Yellow", "Black"].map(plate);
    let spot = plate("Reflex Blue");
    (planes, spot)
}

/// The K line at 90 % slot opacity is a form XObject; on this page it is a
/// non-isolated group, so in Ghostscript's `tiffsep` it still overprints
/// Navy: its cyan and magenta stay under the line (an isolated form would
/// knock them out to about 10 %), its black is about 90 %.
#[test]
fn ghostscript_tiffsep_overprints_inside_a_translucent_slot() {
    if !tool("gs") {
        eprintln!(
            "skipped ghostscript_tiffsep_overprints_inside_a_translucent_slot: no ghostscript"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let Some((pdf, profile)) = write_fixture_with(dir.path(), 0.9) else {
        return;
    };
    let text = String::from_utf8_lossy(&std::fs::read(&pdf).unwrap()).into_owned();
    assert_eq!(text.matches("/I false").count(), 1, "the slot's form");
    let (planes, _) = tiffsep(dir.path(), &pdf, &profile);
    let got = [0, 1, 2, 3].map(|i| sample(&planes[i], [30.0, 40.0]));
    // K: 90 % of the line over Navy's 6 %, 0.9 × 255 + 0.1 × 15.
    assert!(
        got[0] >= 250 && got[1].abs_diff(184) <= 3 && got[3].abs_diff(231) <= 4,
        "overprint under 90 % opacity: {got:?}"
    );
}

/// Outlined text (#862) keeps its inks (#868): under `OutlineAll` text in
/// a CMYK paint is filled in DeviceCMYK, and text in an overprinting spot
/// ink is filled in its Separation at its tint with `/op`, with no font in
/// the file.
#[test]
fn outlined_text_is_filled_in_its_cmyk_or_spot_ink_and_overprints() {
    let dl = list(vec![
        Item::Text(TextItem {
            paint: tagged(&navy()),
            ..TextItem::new("Navy", [10.0, 20.0], 12.0, Color::BLACK)
        }),
        Item::Text(TextItem {
            paint: Paint {
                overprint: true,
                ..tagged(&reflex_blue(40.0))
            },
            ..TextItem::new("Ink", [10.0, 40.0], 12.0, Color::BLACK)
        }),
    ]);
    let bytes = write_pdf_document_with(
        &[(
            &dl,
            PdfPage::trimmed([100.0, 100.0]),
            PdfPageLayers::default(),
        )],
        &PdfOptions {
            fonts: crate::pdf::FontPolicy::OutlineAll,
            ..plain()
        },
        &IccProfiles::default(),
    )
    .unwrap();
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(!pdf.contains("/Font") && !pdf.contains("BT"), "{pdf}");
    assert!(pdf.contains("1 0.72 0 0.06 k"), "{pdf}");
    assert!(pdf.contains("/Separation /Reflex#20Blue"), "{pdf}");
    assert!(pdf.contains("cs\n0.4 scn"), "{pdf}");
    assert!(pdf.contains("/OP false\n  /op true\n  /OPM 1"), "{pdf}");
    assert!(pdf.contains("\nf\n"), "{pdf}");
}

#[test]
fn pdf_compositor_refuses_to_flatten_spot_ink_and_keeps_neighboring_separations() {
    use carto_core::display_list::Effect;
    let spot = square(Some(tagged(&reflex_blue(1.))), None);
    let filtered = |item, x| {
        Item::Group(Group {
            name: Some("Lookout ink".into()),
            transform: [1., 0., 0., 1., x, 0.],
            items: vec![item],
            effects: vec![Effect::Blur { sigma: 2. }],
            ..Default::default()
        })
    };
    let page = PdfPage::trimmed([72., 72.]);
    for x in [0., 70.] {
        let dl = super::tests::list(vec![filtered(spot.clone(), x)]);
        assert!(matches!(
            crate::pdf::effect_regions(&dl, page.size_pt, 300.),
            Err(crate::pdf::PdfError::EffectSpot { ref ink, .. }) if ink == "Reflex Blue"
        ));
        assert!(crate::pdf::write_pdf_page(&dl, &page, &plain()).is_err());
    }
    let dl = super::tests::list(vec![filtered(spot.clone(), 100.)]);
    assert!(
        crate::pdf::effect_regions(&dl, page.size_pt, 300.)
            .unwrap()
            .is_empty()
    );
    let pdf = crate::pdf::write_pdf_page(&dl, &page, &plain()).unwrap();
    assert!(!String::from_utf8_lossy(&pdf).contains("/Subtype /Image"));
    let dl = super::tests::list(vec![
        spot,
        filtered(
            square(Some(Paint::from(Color::rgb(250, 124, 40))), None),
            0.,
        ),
    ]);
    let pdf = write(&dl, &IccProfiles::default());
    assert!(pdf.contains("/Separation") && pdf.contains("/Subtype /Image"));
}
