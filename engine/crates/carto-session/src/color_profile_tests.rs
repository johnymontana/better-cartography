use super::*;
use crate::{
    JobRequest, PageExportFormat, PageExportOptions, PageSize, PageSpec, RectSpec, Started,
    SwatchSpec,
};
use carto_core::Color;
use carto_core::art::PT_PER_MM;
use carto_core::command::ChangeFacet;

/// macOS's generic CMYK output profile, or `None` (the test then skips and
/// passes) where there is none. Never committed: read at run time.
fn generic_cmyk() -> Option<Vec<u8>> {
    let bytes = std::fs::read("/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc").ok();
    if bytes.is_none() {
        eprintln!("skipped: no Generic CMYK Profile.icc");
    }
    bytes
}

fn navy() -> ColorValue {
    ColorValue::cmyk(100.0, 72.0, 0.0, 6.0)
}

/// An A4 page with a rect filled from a global navy swatch and stroked in
/// a CMYK of its own profile, a swatch of a spot ink with a CMYK alternate,
/// and an sRGB rect: (session, page id, navy rect id, sRGB rect id).
fn session() -> (Session, String, String, String) {
    let mut s = Session::new("Profiles");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let swatch = s
        .swatch_add(SwatchSpec {
            name: "Navy".into(),
            value: navy(),
            global: true,
        })
        .unwrap();
    s.swatch_add(SwatchSpec {
        name: "Ink".into(),
        value: ColorValue::spot("Ink", 40.0, ColorValue::cmyk(0.0, 60.0, 100.0, 0.0)),
        global: true,
    })
    .unwrap();
    let rect = |fill| RectSpec {
        name: None,
        at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
        size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
        corner_pt: None,
        fill: Some(fill),
        stroke: None,
        stroke_width_pt: None,
        index: None,
    };
    let navy_rect = s
        .add_rect(
            &page,
            RectSpec {
                stroke: Some(
                    ColorValue::Cmyk {
                        c: 0.0,
                        m: 0.0,
                        y: 0.0,
                        k: 100.0,
                        profile: Some("Coated FOGRA39".into()),
                    }
                    .into(),
                ),
                stroke_width_pt: Some(1.0),
                ..rect(carto_core::color::PaintRef::Swatch { swatch: swatch.id })
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let srgb = s
        .add_rect(
            &page,
            RectSpec {
                at_pt: [20.0 * PT_PER_MM, 100.0 * PT_PER_MM],
                ..rect(Color::rgb(0xcc, 0x33, 0x33).into())
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, page, navy_rect, srgb)
}

fn with_profiles(s: &mut Session, bytes: &[u8]) {
    s.add_asset("press-a.icc", bytes.to_vec()).unwrap();
    s.add_asset("press-b.icc", bytes.to_vec()).unwrap();
}

fn request(to: &str) -> ProfileRequest {
    ProfileRequest {
        to: to.into(),
        intent: None,
    }
}

fn refused_at(error: SessionError) -> (String, String) {
    match error {
        SessionError::Validation(problems) => (problems[0].path.clone(), problems[0].code.clone()),
        other => panic!("not a validation error: {other:?}"),
    }
}

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn fill_value(s: &Session, art: &str) -> ColorValue {
    s.art_get(art)
        .unwrap()
        .node
        .appearance
        .fill_paint()
        .unwrap()
        .value()
        .clone()
}

/// RGB of the PNG pixel at page point `at` (72 dpi: 1 px = 1 pt).
fn pixel(s: &Session, page: &str, at: [f64; 2]) -> ([u8; 3], Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("p.png");
    let export = s
        .export_page(
            page,
            &png,
            &PageExportOptions {
                format: PageExportFormat::Png,
                dpi: 72.0,
                ..PageExportOptions::default()
            },
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap();
    let Started::New(export) = export else {
        panic!("not a new export")
    };
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let channels = info.color_type.samples();
    let [x, y] = at.map(|v| v.round() as usize);
    let i = (y * info.width as usize + x) * channels;
    ([buf[i], buf[i + 1], buf[i + 2]], export.warnings)
}

const NAVY_CENTRE: [f64; 2] = [45.0 * PT_PER_MM, 35.0 * PT_PER_MM];

#[test]
fn assign_keeps_values_and_the_png_shows_the_icc_colour() {
    let Some(bytes) = generic_cmyk() else { return };
    let (mut s, page, navy_rect, _) = session();
    with_profiles(&mut s, &bytes);
    let (naive, warnings) = pixel(&s, &page, NAVY_CENTRE);
    assert_eq!(naive, [0, 67, 240], "#854's placeholder before any profile");
    // The stroke names “Coated FOGRA39”, which is no profile reference:
    // reported, not hidden, with or without a working profile.
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("“Coated FOGRA39”"), "{warnings:?}");
    let before = content(&s);
    // A preview changes nothing and says what would be read anew.
    let preview = s
        .color_profile_assign(request("asset:press-a.icc"), true)
        .unwrap();
    assert!(!preview.applied);
    assert_eq!(content(&s), before);
    assert_eq!(preview.values.len(), 3, "{preview:?}");
    assert!(preview.values.iter().all(|v| v.before == v.after));
    assert_eq!(preview.skipped.len(), 1);
    assert_eq!(preview.skipped[0].name, "Rectangle 1");
    let report = s
        .color_profile_assign(request("asset:press-a.icc"), false)
        .unwrap();
    assert!(report.applied);
    assert_eq!(s.undo_label(), Some("Assign colour profile"));
    assert_eq!(
        s.take_change_events().last().unwrap().document,
        [ChangeFacet::Document, ChangeFacet::Page]
    );
    assert_eq!(fill_value(&s, &navy_rect), navy(), "values are kept");
    assert_eq!(s.swatch_list()[0].value, navy());
    let (managed, warnings) = pixel(&s, &page, NAVY_CENTRE);
    // transicc -t1 gives sRGB (−2.7, 74.3, 138.4) for this navy.
    assert!(
        managed[0] == 0 && managed[1].abs_diff(74) <= 1 && managed[2].abs_diff(138) <= 1,
        "{managed:?}"
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Coated FOGRA39"), "{warnings:?}");
    // Undo puts back the default settings, which are not written.
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    assert!(!s.project_json().unwrap().contains("working_cmyk"));
    // Assigning what is already assigned changes nothing.
    s.redo().unwrap();
    let revision = s.revision();
    let again = s
        .color_profile_assign(request("asset:press-a.icc"), false)
        .unwrap();
    assert!(!again.applied);
    assert_eq!(s.revision(), revision);
}

#[test]
fn convert_rewrites_values_and_one_undo_restores_the_exact_values() {
    let Some(bytes) = generic_cmyk() else { return };
    let (mut s, page, navy_rect, srgb) = session();
    with_profiles(&mut s, &bytes);
    s.color_profile_assign(request("asset:press-a.icc"), false)
        .unwrap();
    let assigned = content(&s);
    let preview = s
        .color_profile_convert(
            ProfileRequest {
                to: "asset:press-b.icc".into(),
                intent: Some(RenderingIntent::RelativeColorimetric),
            },
            true,
        )
        .unwrap();
    assert!(!preview.applied);
    assert_eq!(content(&s), assigned, "a preview changes nothing");
    let report = s
        .color_profile_convert(request("asset:press-b.icc"), false)
        .unwrap();
    assert!(report.applied);
    assert_eq!(report.values, preview.values);
    assert_eq!(s.undo_label(), Some("Convert to colour profile"));
    assert_eq!(
        s.project().color.working_cmyk,
        Some(ProfileRef::Asset("press-b.icc".into()))
    );
    // The swatch, its linked fill and the spot's alternate are rewritten;
    // the stroke with its own profile is skipped; sRGB is untouched.
    let names: Vec<(&str, ColorLocation)> = report
        .values
        .iter()
        .map(|v| (v.name.as_str(), v.location))
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert_eq!(report.skipped.len(), 1);
    let converted = s.swatch_list()[0].value.clone();
    assert_ne!(converted, navy());
    assert_eq!(
        fill_value(&s, &navy_rect),
        converted,
        "the linked fill follows"
    );
    let ink = &s.swatch_list()[1].value;
    assert_eq!((ink.spot_name(), ink.is_tagged()), (Some("Ink"), true));
    assert_eq!(
        fill_value(&s, &srgb),
        ColorValue::rgb(Color::rgb(0xcc, 0x33, 0x33))
    );
    // The page shows the new values through the new profile. transicc
    // gives the converted navy (96.03,69.73,4.1,7.89) as sRGB (22.2, 76.6,
    // 134.5): this profile's own round trip through Lab moves navy a little.
    assert_eq!(converted, ColorValue::cmyk(96.03, 69.73, 4.1, 7.89));
    let (shown, _) = pixel(&s, &page, NAVY_CENTRE);
    for (ours, theirs) in shown.iter().zip([22, 77, 134]) {
        assert!(ours.abs_diff(theirs) <= 1, "{shown:?}");
    }
    // One undo: the exact f64s and the settings.
    s.undo().unwrap();
    assert_eq!(content(&s), assigned);
    let ColorValue::Cmyk { c, m, y, k, .. } = s.swatch_list()[0].value else {
        panic!("not CMYK")
    };
    assert_eq!([c, m, y, k], [100.0, 72.0, 0.0, 6.0]);
    assert_eq!(fill_value(&s, &navy_rect), navy());
    s.redo().unwrap();
    assert_eq!(s.swatch_list()[0].value, converted);
}

#[test]
fn profile_changes_include_the_frame_and_each_grid_stroke() {
    use carto_core::art::{Appearance, FrameGrid, GridInterval, Paint, SlotId, Stroke};
    use carto_core::color_profile::value_at;

    let Some(bytes) = generic_cmyk() else { return };
    let (mut s, _, frame) = crate::art::frame_grid_tests::utm_frame();
    with_profiles(&mut s, &bytes);
    s.set_art(
        &frame,
        crate::ArtPatch {
            stroke: Some(Some(navy().into())),
            ..Default::default()
        },
    )
    .unwrap();
    let own = ColorValue::Cmyk {
        c: 1.0,
        m: 2.0,
        y: 3.0,
        k: 4.0,
        profile: Some("asset:press-a.icc".into()),
    };
    let rgb = ColorValue::rgb(Color::BLACK);
    let spot = |alt| ColorValue::spot("Grid Ink", 40.0, alt);
    let grid = |value| FrameGrid {
        style: Appearance::none().with_stroke(Some(Stroke::new(Paint::from_value(value), 0.5))),
        ..FrameGrid::projected(None, GridInterval::Auto)
    };
    s.set_frame_grids(
        &frame,
        vec![
            grid(navy()),
            grid(spot(navy())),
            grid(spot(own.clone())),
            grid(rgb.clone()),
        ],
    )
    .unwrap();
    let art = s.art_get(&frame).unwrap().node.id;
    let slot = SlotId::LEGACY_STROKE;
    let neatline = ColorLocation::Paint { art, slot };
    let at = |grid| ColorLocation::GridPaint { art, grid, slot };
    let info = s.color_profile_inspect();
    assert_eq!((info.working_cmyk_values, info.own_profile_values), (3, 1));

    let pages = s.project().pages.clone();
    let report = s
        .color_profile_assign(request("asset:press-a.icc"), false)
        .unwrap();
    assert_eq!(s.project().pages, pages);
    assert!(report.values.iter().all(|v| v.before == v.after));
    assert_eq!(
        report.values.iter().map(|v| v.location).collect::<Vec<_>>(),
        [neatline, at(0), at(1)]
    );
    assert_eq!(report.values[1].what, "grid stroke");
    assert_eq!(report.values[1].name, "Map");
    let assigned = content(&s);
    let preview = s
        .color_profile_convert(request("asset:press-b.icc"), true)
        .unwrap();
    assert_eq!(content(&s), assigned);
    let report = s
        .color_profile_convert(request("asset:press-b.icc"), false)
        .unwrap();
    assert_eq!(report.values, preview.values);
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.skipped[0].location, at(2));
    let converted = ColorValue::cmyk(96.03, 69.73, 4.1, 7.89);
    assert_eq!(value_at(s.project(), neatline), Some(&converted));
    assert_eq!(value_at(s.project(), at(0)), Some(&converted));
    assert_eq!(value_at(s.project(), at(1)), Some(&spot(converted)));
    assert_eq!(value_at(s.project(), at(2)), Some(&spot(own)));
    assert_eq!(value_at(s.project(), at(3)), Some(&rgb));
    let converted = content(&s);
    s.undo().unwrap();
    assert_eq!(content(&s), assigned);
    s.redo().unwrap();
    assert_eq!(content(&s), converted);

    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("grids.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.project().pages, s.project().pages);
    assert_eq!(reopened.project().color, s.project().color);
}

#[test]
fn settings_survive_saving_and_reopening() {
    let Some(bytes) = generic_cmyk() else { return };
    let (mut s, ..) = session();
    with_profiles(&mut s, &bytes);
    s.color_profile_assign(
        ProfileRequest {
            to: "asset:press-a.icc".into(),
            intent: Some(RenderingIntent::Perceptual),
        },
        false,
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("c.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.project().color, s.project().color);
    assert_eq!(reopened.project().color.intent, RenderingIntent::Perceptual);
    let info = reopened.color_profile_inspect();
    let cmyk = info.working_cmyk.unwrap();
    assert_eq!(cmyk.state, ProfileState::Ok);
    assert_eq!(cmyk.description.as_deref(), Some("Generic CMYK Profile"));
    assert_eq!(info.working_rgb.state, ProfileState::Ok);
    assert_eq!((info.working_cmyk_values, info.own_profile_values), (3, 1));
    assert_eq!(info.icc_assets.len(), 2);
}

#[test]
fn an_rgb_document_is_written_byte_for_byte_as_before() {
    let mut s = Session::new("RGB");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_rect(
        &page,
        RectSpec {
            name: None,
            at_pt: [10.0, 10.0],
            size_pt: [10.0, 10.0],
            corner_pt: None,
            fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
            stroke: None,
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap();
    let json = s.project_json().unwrap();
    assert!(!json.contains("\"color\": {"), "{json}");
    let back = carto_core::Project::from_json(&json).unwrap();
    assert!(back.color.is_default());
    assert_eq!(back.to_json().unwrap(), json);
    let info = s.color_profile_inspect();
    assert_eq!(info.working_cmyk, None);
    assert_eq!(info.working_cmyk_values, 0);
}

#[test]
fn missing_invalid_and_wrong_profiles_are_refused_or_reported() {
    let (mut s, page, ..) = session();
    let before = content(&s);
    // Not a reference, not an asset, not a profile, not CMYK.
    for (to, path, code) in [
        ("/Library/ColorSync/Profiles/x.icc", "/to", "format"),
        ("asset:press.icc", "/to", "missing_target"),
        ("builtin:srgb", "/to", "range"),
    ] {
        let e = s.color_profile_assign(request(to), false).unwrap_err();
        assert_eq!(refused_at(e), (path.into(), code.into()), "{to}");
    }
    s.add_asset("junk.icc", b"not a profile".to_vec()).unwrap();
    let e = s
        .color_profile_assign(request("asset:junk.icc"), false)
        .unwrap_err();
    assert_eq!(refused_at(e), ("/to".into(), "format".into()));
    // A conversion needs a working profile to convert from, and a target.
    let e = s
        .color_profile_convert(request("asset:junk.icc"), false)
        .unwrap_err();
    assert_eq!(refused_at(e).0, "/to");
    let e = s.color_profile_convert(request("none"), false).unwrap_err();
    assert_eq!(refused_at(e), ("/to".into(), "range".into()));
    assert_eq!(content(&s), before, "nothing was changed");
    let Some(bytes) = generic_cmyk() else { return };
    s.add_asset("press.icc", bytes).unwrap();
    let e = s
        .color_profile_convert(request("asset:press.icc"), false)
        .unwrap_err();
    assert_eq!(refused_at(e), ("/to".into(), "conflict".into()));
    // A working profile that later goes missing is a reviewable state: the
    // inspection says so, the page warns and draws the placeholder.
    s.color_profile_assign(request("asset:press.icc"), false)
        .unwrap();
    s.set_assets(vec![("junk.icc".into(), b"x".to_vec())])
        .unwrap();
    let info = s.color_profile_inspect();
    let cmyk = info.working_cmyk.unwrap();
    assert_eq!(cmyk.state, ProfileState::Missing);
    assert_eq!(
        cmyk.message.as_deref(),
        Some("asset:press.icc is not in the package's assets")
    );
    assert_eq!(info.icc_assets[0].state, ProfileState::Invalid);
    let (shown, warnings) = pixel(&s, &page, NAVY_CENTRE);
    assert_eq!(shown, [0, 67, 240], "the placeholder");
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("asset:press.icc is not in the package's assets")),
        "{warnings:?}"
    );
    let e = s
        .color_profile_convert(request("asset:junk.icc"), false)
        .unwrap_err();
    assert_eq!(refused_at(e), ("/to".into(), "format".into()));
    // Assigning none stops managing CMYK.
    let report = s.color_profile_assign(request("none"), false).unwrap();
    assert!(report.applied && report.to.working_cmyk.is_none());
}

/// A drop shadow's CMYK colour (#885) is read in the working profile like
/// a fill: a conversion lists and rewrites it, and one undo restores it.
#[test]
fn convert_rewrites_a_drop_shadow_colour_and_undo_restores_it() {
    let Some(bytes) = generic_cmyk() else { return };
    let (mut s, _, _, srgb) = session();
    with_profiles(&mut s, &bytes);
    let shadow = s
        .art_effect_add(
            &srgb,
            crate::EffectSpec {
                color: Some(navy()),
                ..crate::EffectSpec::new(crate::EffectKindName::DropShadow)
            },
        )
        .unwrap();
    s.color_profile_assign(request("asset:press-a.icc"), false)
        .unwrap();
    assert_eq!(s.color_profile_inspect().working_cmyk_values, 4);
    let assigned = content(&s);
    let report = s
        .color_profile_convert(request("asset:press-b.icc"), false)
        .unwrap();
    let change = report
        .values
        .iter()
        .find(|v| {
            v.location
                == ColorLocation::Effect {
                    art: shadow_art(&s, &srgb),
                    effect: shadow.id(),
                }
        })
        .expect("the shadow colour is listed");
    assert_eq!(
        (change.what.as_str(), change.before.clone()),
        ("drop_shadow", navy())
    );
    let converted = ColorValue::cmyk(96.03, 69.73, 4.1, 7.89);
    assert_eq!(change.after, converted);
    let effects = s.art_effect_get(&srgb).unwrap().effects;
    assert_eq!(effects[0].color(), Some(&converted));
    assert_eq!(effects[0].id(), shadow.id(), "the effect keeps its id");
    s.undo().unwrap();
    assert_eq!(content(&s), assigned);
    let effects = s.art_effect_get(&srgb).unwrap().effects;
    assert_eq!(effects[0].color(), Some(&navy()));
}

/// Map geometry has an sRGB compositing pass. Profile-dependent inks stay
/// on artwork until that pass can resolve the document's profiles itself.
#[test]
fn nested_map_effects_refuse_cmyk_while_artwork_glows_convert_and_undo() {
    use crate::{EffectEdit, EffectKindName, EffectPatch, EffectSpec};
    use carto_core::Layer;

    let (mut s, _, _, artwork) = session();
    let coast = Layer::group("Coast", vec![]);
    let id = coast.id.to_string();
    s.project
        .replace_layers(vec![Layer::group("Atlas", vec![coast])]);

    let add = |color| EffectEdit::Add {
        spec: EffectSpec {
            enabled: Some(false),
            color: Some(color),
            ..EffectSpec::new(EffectKindName::InnerGlow)
        },
    };
    let rgb = ColorValue::spot("Shore", 60.0, ColorValue::rgb(Color::WHITE));
    s.layer_effect_edit(&id, s.revision(), add(rgb.clone()))
        .unwrap();
    let effect = s.layer_effect_get(&id).unwrap().effects[0].id();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    for ink in [navy(), ColorValue::spot("Press", 45.0, navy())] {
        let set = EffectEdit::Set {
            effect_id: effect.to_string(),
            patch: EffectPatch {
                color: Some(ink.clone()),
                ..Default::default()
            },
        };
        for edit in [add(ink.clone()), set] {
            let error = s.layer_effect_edit(&id, revision, edit).unwrap_err();
            assert!(error.to_string().contains("sRGB alternate"), "{error}");
            assert_eq!(s.revision(), revision);
            assert_eq!(s.project_json().unwrap(), before);
        }
        let mut invalid: serde_json::Value = serde_json::from_str(&before).unwrap();
        invalid["layers"][0]["children"][0]["effects"][0]["kind"]["color"] =
            serde_json::to_value(ink).unwrap();
        let error = Project::from_json(&invalid.to_string()).unwrap_err();
        assert!(error.to_string().contains("sRGB alternate"), "{error}");
    }
    s.undo().unwrap();
    assert!(s.layer_effect_get(&id).unwrap().effects.is_empty());
    s.redo().unwrap();

    let Some(bytes) = generic_cmyk() else { return };
    with_profiles(&mut s, &bytes);
    let glow = s
        .art_effect_add(
            &artwork,
            EffectSpec {
                enabled: Some(false),
                color: Some(navy()),
                ..EffectSpec::new(EffectKindName::InnerGlow)
            },
        )
        .unwrap();
    s.color_profile_assign(request("asset:press-a.icc"), false)
        .unwrap();
    let assigned = content(&s);
    let report = s
        .color_profile_convert(request("asset:press-b.icc"), false)
        .unwrap();
    let change = report
        .values
        .iter()
        .find(|v| {
            v.location
                == ColorLocation::Effect {
                    art: shadow_art(&s, &artwork),
                    effect: glow.id(),
                }
        })
        .expect("the disabled artwork glow is converted");
    assert_eq!(change.what, "inner_glow");
    assert_eq!(change.before, navy());
    assert_ne!(change.after, change.before);
    assert_eq!(
        s.layer_effect_get(&id).unwrap().effects[0].color(),
        Some(&rgb)
    );
    let converted = content(&s);
    s.undo().unwrap();
    assert_eq!(content(&s), assigned);
    s.redo().unwrap();
    assert_eq!(content(&s), converted);
}

fn shadow_art(s: &Session, art: &str) -> carto_core::art::ArtId {
    s.art_get(art).unwrap().node.id
}
