//! Reference transforms for #860 against Little CMS's own `transicc`, on
//! macOS's "Generic CMYK Profile" (read at run time, never committed: the
//! tests that need it skip, and pass, where it is absent).

use super::*;
use carto_core::art::{Appearance, ArtKind, Paint};
use carto_core::color_profile::DocumentColor;

/// macOS's generic CMYK output profile (SHA-256 0c8a584b…3509a on macOS
/// 27), or `None` where there is none.
pub(crate) fn generic_cmyk() -> Option<Vec<u8>> {
    let bytes = std::fs::read("/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc").ok();
    if bytes.is_none() {
        eprintln!("skipped: no /System/Library/ColorSync/Profiles/Generic CMYK Profile.icc");
    }
    bytes
}

/// The patches, CMYK in percent: paper, black, navy, a warm brown, a grey
/// of equal inks, a red, a steel blue and a 50 % black.
const PATCHES: [[f64; 4]; 8] = [
    [0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 100.0],
    [100.0, 72.0, 0.0, 6.0],
    [20.0, 40.0, 60.0, 10.0],
    [50.0, 50.0, 50.0, 0.0],
    [10.0, 80.0, 90.0, 0.0],
    [60.0, 20.0, 0.0, 20.0],
    [0.0, 0.0, 0.0, 50.0],
];

/// L*a*b* (D50) of [`PATCHES`] from Little CMS 2.19's calculator, with the
/// relative colorimetric intent:
///
/// ```sh
/// printf '0 0 0 0\n0 0 0 100\n100 72 0 6\n20 40 60 10\n50 50 50 0\n10 80 90 0\n60 20 0 20\n0 0 0 50\n' \
///   | transicc -t1 -i "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc" -o "*Lab" -v0
/// ```
const TRANSICC_LAB: [[f64; 3]; 8] = [
    [100.0000, 0.0000, 0.0000],
    [9.0196, 0.0000, 0.0000],
    [30.6035, 0.3191, -42.0817],
    [60.3449, 11.4786, 25.5992],
    [51.3726, 4.0000, 5.0000],
    [51.4519, 46.8794, 40.3580],
    [53.5515, -11.3191, -24.3191],
    [57.6471, -1.0000, 0.0000],
];

/// sRGB (0 to 255, unbounded) of [`PATCHES`], the same command with
/// `-o "*sRGB"`:
///
/// ```sh
/// printf '0 0 0 0\n0 0 0 100\n100 72 0 6\n20 40 60 10\n50 50 50 0\n10 80 90 0\n60 20 0 20\n0 0 0 50\n' \
///   | transicc -t1 -i "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc" -o "*sRGB" -v0
/// ```
///
/// Navy is just outside sRGB (red −2.7).
const TRANSICC_SRGB: [[f64; 3]; 8] = [
    [255.0000, 255.0000, 255.0000],
    [25.5181, 25.5181, 25.5181],
    [-2.7272, 74.3279, 138.3826],
    [175.8794, 137.5073, 100.7383],
    [131.9442, 119.9059, 114.0398],
    [201.9479, 83.5571, 56.1981],
    [79.8646, 134.9614, 169.4143],
    [136.6142, 139.0013, 138.3964],
];

/// CIEDE2000 colour difference (Sharma, Wu and Dalal 2005), kL = kC = kH = 1.
pub(crate) fn delta_e_2000(lab1: [f64; 3], lab2: [f64; 3]) -> f64 {
    use std::f64::consts::PI;
    let [l1, a1, b1] = lab1;
    let [l2, a2, b2] = lab2;
    let c_bar = ((a1 * a1 + b1 * b1).sqrt() + (a2 * a2 + b2 * b2).sqrt()) / 2.0;
    let g = 0.5 * (1.0 - (c_bar.powi(7) / (c_bar.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = ((a1p * a1p + b1 * b1).sqrt(), (a2p * a2p + b2 * b2).sqrt());
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            let h = b.atan2(a).to_degrees();
            if h < 0.0 { h + 360.0 } else { h }
        }
    };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let dhh = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();
    let l_bar = (l1 + l2) / 2.0;
    let cp_bar = (c1p + c2p) / 2.0;
    let hp_bar = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (hp_bar - 30.0).to_radians().cos()
        + 0.24 * (2.0 * hp_bar).to_radians().cos()
        + 0.32 * (3.0 * hp_bar + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hp_bar - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((hp_bar - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cp_bar.powi(7) / (cp_bar.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (l_bar - 50.0).powi(2) / (20.0 + (l_bar - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cp_bar;
    let sh = 1.0 + 0.015 * cp_bar * t;
    let rt = -(2.0 * d_theta * PI / 180.0).sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh))
        .sqrt()
}

#[test]
fn ciede2000_matches_the_published_test_data() {
    // Sharma, Wu and Dalal's pairs 1, 7, 17 and 25.
    for (a, b, expected) in [
        ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
        ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
        ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
        (
            [60.2574, -34.0099, 36.2677],
            [60.4626, -34.1751, 39.4387],
            1.2644,
        ),
    ] {
        let d = delta_e_2000(a, b);
        assert!((d - expected).abs() < 1e-4, "{a:?} {b:?}: {d} ≠ {expected}");
    }
}

fn generic_profile(bytes: &[u8]) -> Profile {
    Profile::new_icc(bytes).unwrap()
}

#[test]
fn cmyk_to_lab_matches_transicc() {
    let Some(bytes) = generic_cmyk() else { return };
    let lab = cmyk_to_lab(
        &generic_profile(&bytes),
        RenderingIntent::RelativeColorimetric,
        &PATCHES,
    )
    .unwrap();
    for ((ours, reference), patch) in lab.iter().zip(TRANSICC_LAB).zip(PATCHES) {
        let d = delta_e_2000(*ours, reference);
        assert!(
            d < 0.01,
            "{patch:?}: {ours:?} vs transicc {reference:?}: ΔE00 {d}"
        );
    }
}

/// What the display shows (8-bit sRGB) is within ΔE00 1.0 of what
/// transicc computes for the CMYK, for every patch, navy's clipped red
/// included; and within one step of transicc's own sRGB.
#[test]
fn the_displayed_srgb_is_within_one_delta_e_of_transicc() {
    let Some(bytes) = generic_cmyk() else { return };
    let shown = cmyk_to_srgb(
        &generic_profile(&bytes),
        RenderingIntent::RelativeColorimetric,
        &PATCHES,
    )
    .unwrap();
    let lab = srgb_to_lab(&shown).unwrap();
    for (i, patch) in PATCHES.iter().enumerate() {
        let d = delta_e_2000(lab[i], TRANSICC_LAB[i]);
        assert!(
            d <= 1.0,
            "{patch:?} shown as {:?}: ΔE00 {d} from transicc {:?}",
            shown[i],
            TRANSICC_LAB[i]
        );
        let c = shown[i];
        for (ours, reference) in [c.r, c.g, c.b].into_iter().zip(TRANSICC_SRGB[i]) {
            let expected = reference.clamp(0.0, 255.0).round();
            assert!(
                (f64::from(ours) - expected).abs() <= 1.0,
                "{patch:?}: {c:?} vs transicc {:?}",
                TRANSICC_SRGB[i]
            );
        }
    }
    // Not the naive placeholder: navy differs from 255·(1−c)(1−k).
    let naive = Color::from(&ColorValue::cmyk(100.0, 72.0, 0.0, 6.0));
    assert_ne!(shown[2], naive);
}

/// CMYK of [`PATCHES`] converted from the profile to itself, the same
/// command with `-o` the input profile:
///
/// ```sh
/// printf '0 0 0 0\n0 0 0 100\n100 72 0 6\n20 40 60 10\n50 50 50 0\n10 80 90 0\n60 20 0 20\n0 0 0 50\n' \
///   | transicc -t1 -i "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc" \
///     -o "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc" -v0
/// ```
///
/// The round trip through Lab regenerates the black: pure black becomes a
/// rich black, paper keeps a trace of ink.
const TRANSICC_CMYK: [[f64; 4]; 8] = [
    [0.0000, 0.3693, 0.3662, 0.0000],
    [77.1832, 73.0404, 68.0217, 69.0974],
    [96.0311, 69.7276, 4.1001, 7.8920],
    [24.7807, 41.6892, 61.7700, 4.7913],
    [48.1300, 47.9606, 47.6692, 3.9353],
    [4.5014, 77.4273, 85.0507, 6.4240],
    [68.8258, 31.4931, 11.5953, 2.9923],
    [46.4637, 37.6898, 35.5169, 1.1307],
];

/// A conversion writes what transicc computes, each ink rounded to
/// 0.01 %; the colour of the rounded values is within ΔE00 0.1 of
/// transicc's.
#[test]
fn convert_matches_transicc_rounded_to_hundredths() {
    let Some(bytes) = generic_cmyk() else { return };
    let from = generic_profile(&bytes);
    let to = generic_profile(&bytes);
    let i = RenderingIntent::RelativeColorimetric;
    let converted = convert_cmyk(&from, &to, i, &PATCHES).unwrap();
    let ours = cmyk_to_lab(&to, i, &converted).unwrap();
    let theirs = cmyk_to_lab(&to, i, &TRANSICC_CMYK).unwrap();
    for (n, values) in converted.iter().enumerate() {
        for (ink, reference) in values.iter().zip(TRANSICC_CMYK[n]) {
            assert!((0.0..=100.0).contains(ink), "{values:?}");
            assert_eq!((ink * 100.0).round() / 100.0, *ink, "{values:?}");
            assert!(
                (ink - reference).abs() <= 0.005 + 1e-9,
                "{:?} → {values:?}, transicc {:?}",
                PATCHES[n],
                TRANSICC_CMYK[n]
            );
        }
        let d = delta_e_2000(ours[n], theirs[n]);
        assert!(d <= 0.1, "{:?} → {values:?}: ΔE00 {d}", PATCHES[n]);
    }
}

fn assets_with(name: &str, bytes: Vec<u8>) -> Assets {
    let mut assets = Assets::new();
    assets.insert(name, bytes).unwrap();
    assets
}

#[test]
fn profiles_resolve_or_say_why_not() {
    let empty = Assets::new();
    let srgb = inspect(&ProfileRef::Srgb, &empty).unwrap();
    assert_eq!(srgb.space, ProfileSpace::Rgb);
    let press = ProfileRef::Asset("press.icc".into());
    assert_eq!(inspect(&press, &empty), Err(ProfileProblem::Missing));
    let junk = assets_with("press.icc", b"not a profile".to_vec());
    let Err(ProfileProblem::Invalid(_)) = inspect(&press, &junk) else {
        panic!("junk read as a profile");
    };
    assert_eq!(
        open_as(&ProfileRef::Srgb, &empty, ProfileSpace::Cmyk).err(),
        Some(ProfileProblem::WrongSpace(ProfileSpace::Rgb))
    );
    assert_eq!(
        ProfileProblem::WrongSpace(ProfileSpace::Rgb).describe(&press, ProfileSpace::Cmyk),
        "asset:press.icc is a rgb profile, not cmyk"
    );
    let Some(bytes) = generic_cmyk() else { return };
    let generic = assets_with("press.icc", bytes);
    let info = inspect(&press, &generic).unwrap();
    assert_eq!(info.space, ProfileSpace::Cmyk);
    assert_eq!(info.description.as_deref(), Some("Generic CMYK Profile"));
    assert!(open_as(&press, &generic, ProfileSpace::Cmyk).is_ok());
}

fn cmyk_page() -> (Project, Page) {
    let mut node = ArtNode::new(
        "Navy box",
        ArtKind::Rect {
            w: 10.0,
            h: 10.0,
            corner: 0.0,
        },
    );
    node.appearance = Appearance::fill(Paint::from_value(ColorValue::cmyk(100.0, 72.0, 0.0, 6.0)));
    let mut spot = node.clone();
    spot.id = carto_core::art::ArtId::new();
    spot.name = "Ink".into();
    spot.appearance = Appearance::fill(Paint::from_value(ColorValue::spot(
        "Black",
        100.0,
        ColorValue::cmyk(0.0, 0.0, 0.0, 100.0),
    )));
    let mut page = Page::new("P", [100.0, 100.0]);
    page.items = vec![node, spot];
    (Project::new("Display"), page)
}

fn fill_of(page: &Page, i: usize) -> Color {
    page.items[i].appearance.fill_paint().unwrap().color()
}

#[test]
fn without_a_working_profile_the_page_is_drawn_as_before() {
    let (project, page) = cmyk_page();
    let mut warnings = Vec::new();
    let shown = display_page(&project, &page, &Assets::new(), &mut warnings);
    assert!(matches!(shown, Cow::Borrowed(_)));
    assert!(warnings.is_empty());
}

#[test]
fn a_missing_or_invalid_working_profile_warns_and_keeps_the_placeholder() {
    let (mut project, page) = cmyk_page();
    project.color = DocumentColor {
        working_cmyk: Some(ProfileRef::Asset("press.icc".into())),
        ..DocumentColor::default()
    };
    for (assets, why) in [
        (
            Assets::new(),
            "asset:press.icc is not in the package's assets",
        ),
        (
            assets_with("press.icc", b"junk".to_vec()),
            "asset:press.icc is not a valid ICC profile",
        ),
    ] {
        let mut warnings = Vec::new();
        let shown = display_page(&project, &page, &assets, &mut warnings);
        assert!(matches!(shown, Cow::Borrowed(_)));
        assert_eq!(warnings.len(), 1, "one warning per profile: {warnings:?}");
        assert!(warnings[0].contains(why), "{warnings:?}");
        assert!(warnings[0].contains("“Navy box”"), "{warnings:?}");
        assert!(warnings[0].contains("naive conversion"), "{warnings:?}");
    }
}

#[test]
fn a_working_profile_draws_cmyk_and_spot_alternates_through_icc() {
    let Some(bytes) = generic_cmyk() else { return };
    let (mut project, page) = cmyk_page();
    project.color = DocumentColor {
        working_cmyk: Some(ProfileRef::Asset("press.icc".into())),
        ..DocumentColor::default()
    };
    let assets = assets_with("press.icc", bytes.clone());
    let mut warnings = Vec::new();
    let shown = display_page(&project, &page, &assets, &mut warnings);
    assert!(warnings.is_empty(), "{warnings:?}");
    let expected = cmyk_to_srgb(
        &generic_profile(&bytes),
        RenderingIntent::RelativeColorimetric,
        &[PATCHES[2], PATCHES[1]],
    )
    .unwrap();
    assert_eq!(fill_of(&shown, 0), expected[0]);
    // The spot keeps its ink and shows its CMYK alternate through ICC.
    let spot = shown.items[1]
        .appearance
        .fill_paint()
        .unwrap()
        .value()
        .clone();
    assert_eq!(spot.spot_name(), Some("Black"));
    assert_eq!(fill_of(&shown, 1), expected[1]);
    assert_ne!(fill_of(&shown, 1), Color::BLACK, "not the naive black");
    // A value with a profile of its own that is no reference warns and
    // keeps the placeholder; the others are still managed.
    let mut odd = page.clone();
    odd.items[0].appearance = Appearance::fill(Paint::from_value(ColorValue::Cmyk {
        c: 100.0,
        m: 72.0,
        y: 0.0,
        k: 6.0,
        profile: Some("Coated FOGRA39".into()),
    }));
    let mut warnings = Vec::new();
    let shown = display_page(&project, &odd, &assets, &mut warnings);
    assert_eq!(fill_of(&shown, 0), fill_of(&odd, 0), "the placeholder");
    assert_eq!(fill_of(&shown, 1), expected[1]);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("“Coated FOGRA39”"), "{warnings:?}");
}

/// The fill paints of a compiled page's path items, in order.
fn compiled_fills(project: &Project, assets: &Assets) -> (Vec<dl::Paint>, Vec<String>) {
    fn walk(g: &Group, out: &mut Vec<dl::Paint>) {
        for item in &g.items {
            match item {
                Item::Group(child) => walk(child, out),
                Item::Path(p) => out.extend(p.fill.clone()),
                _ => {}
            }
        }
    }
    let page = project.pages[0].id;
    let scene = crate::SceneOptions {
        assets: assets.clone(),
        ..crate::SceneOptions::default()
    };
    let dl =
        crate::page::compile_page_with(project, None, page, &Default::default(), &scene).unwrap();
    let mut out = Vec::new();
    walk(&dl.root, &mut out);
    (out, dl.warnings)
}

/// Page compilation (#868) keeps each CMYK and spot value on its paint,
/// displays it as `display_page` does, and records the profile its CMYK
/// was read in; without one it keeps the naive placeholder and no profile.
#[test]
fn compiled_paints_keep_their_values_beside_the_icc_display_colour() {
    let (mut project, page) = cmyk_page();
    project.pages.push(page.clone());
    let (plain, warnings) = compiled_fills(&project, &Assets::new());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(plain[0].color, fill_of(&page, 0), "the naive placeholder");
    assert_eq!(
        plain[0].tagged.as_deref().cloned(),
        Some(ColorValue::cmyk(100.0, 72.0, 0.0, 6.0)),
        "no profile: DeviceCMYK"
    );
    assert_eq!(
        plain[1].tagged.as_deref().unwrap().spot_name(),
        Some("Black")
    );

    project.color = DocumentColor {
        working_cmyk: Some(ProfileRef::Asset("press.icc".into())),
        ..DocumentColor::default()
    };
    // A missing profile warns as before, and the CMYK stays DeviceCMYK.
    let (missing, warnings) = compiled_fills(&project, &Assets::new());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("“Navy box”"), "{warnings:?}");
    assert!(warnings[0].contains("naive conversion"), "{warnings:?}");
    assert_eq!(missing, plain);

    let Some(bytes) = generic_cmyk() else { return };
    let assets = assets_with("press.icc", bytes);
    let mut shown_warnings = Vec::new();
    let shown = display_page(&project, &page, &assets, &mut shown_warnings);
    let (managed, warnings) = compiled_fills(&project, &assets);
    assert!(
        warnings.is_empty() && shown_warnings.is_empty(),
        "{warnings:?}"
    );
    assert_eq!(managed[0].color, fill_of(&shown, 0));
    assert_eq!(managed[1].color, fill_of(&shown, 1));
    let press = Some("asset:press.icc".to_string());
    assert_eq!(
        managed[0].tagged.as_deref().cloned(),
        Some(ColorValue::Cmyk {
            c: 100.0,
            m: 72.0,
            y: 0.0,
            k: 6.0,
            profile: press.clone()
        })
    );
    assert_eq!(
        managed[1].tagged.as_deref().cloned(),
        Some(ColorValue::spot(
            "Black",
            100.0,
            ColorValue::Cmyk {
                c: 0.0,
                m: 0.0,
                y: 0.0,
                k: 100.0,
                profile: press
            }
        ))
    );
}
