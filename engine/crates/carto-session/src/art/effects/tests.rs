//! #885 in the session: add, edit and remove effects as one undo step
//! each, refusals at the argument that holds the bad value, locked nodes,
//! save and reopen, and the canvas bounds and exports that draw them.
use carto_core::art::{EffectKind, PageSize};
use carto_core::color::ColorValue;
use carto_core::display_list::Item;

use super::*;
use crate::{
    Color, JobRequest, PageExportFormat, PageExportOptions, PageSpec, RectSpec, SlotKindName,
    SlotSpec,
};

fn session() -> (Session, String, String) {
    let mut s = Session::new("Effects");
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
    let art = s
        .add_rect(
            &page,
            RectSpec {
                name: Some("Box".into()),
                at_pt: [100.0, 100.0],
                size_pt: [72.0, 72.0],
                corner_pt: None,
                fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    (s, page, art)
}

fn shadow() -> EffectSpec {
    EffectSpec {
        dx_pt: Some(6.0),
        dy_pt: Some(6.0),
        blur_pt: Some(4.0),
        color: Some(ColorValue::rgb(Color::BLACK)),
        opacity: Some(0.6),
        ..EffectSpec::new(EffectKindName::DropShadow)
    }
}

fn refused_at(error: SessionError) -> (String, String) {
    match error {
        SessionError::Validation(problems) => (problems[0].path.clone(), problems[0].code.clone()),
        other => panic!("not a validation error: {other:?}"),
    }
}

#[test]
fn add_set_and_remove_are_each_one_step_that_undo_and_redo_restore() {
    let (mut s, _, art) = session();
    let content = |s: &Session| crate::revision::content_json(&s.project_json().unwrap());
    let plain = content(&s);
    let revision = s.revision();
    let added = s.art_effect_add(&art, shadow()).unwrap();
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Edit appearance of “Box”"));
    assert_eq!(
        added.kind(),
        &EffectKind::drop_shadow(6.0, 6.0, 4.0, ColorValue::rgb(Color::BLACK), 0.6)
    );
    let record = s.art_effect_get(&art).unwrap();
    assert_eq!(record.effects, std::slice::from_ref(&added));
    assert_eq!(record.outset_pt, [0.0, 0.0, 12.0, 12.0]);
    // The fill slot is untouched by an effect, and an effect by a slot edit.
    assert_eq!(s.art_appearance_get(&art).unwrap().slots.len(), 1);
    s.art_appearance_add(
        &art,
        SlotSpec::new(SlotKindName::Stroke, Color::BLACK.into()),
    )
    .unwrap();
    assert_eq!(
        s.art_effect_get(&art).unwrap().effects,
        std::slice::from_ref(&added)
    );
    s.undo().unwrap();
    // A blur under the shadow, by index.
    let blur = s
        .art_effect_add(
            &art,
            EffectSpec {
                radius_pt: Some(3.0),
                index: Some(0),
                ..EffectSpec::new(EffectKindName::Blur)
            },
        )
        .unwrap();
    let two = s.art_effect_get(&art).unwrap().effects;
    assert_eq!(two, [blur.clone(), added.clone()]);
    // Disable: one step; the same again changes nothing.
    let off = EffectPatch {
        enabled: Some(false),
        ..EffectPatch::default()
    };
    let id = added.id().to_string();
    assert!(s.art_effect_set(&art, &id, off.clone()).unwrap());
    let unchanged = s.revision();
    assert!(!s.art_effect_set(&art, &id, off).unwrap());
    assert_eq!(s.revision(), unchanged);
    assert!(!s.art_effect_get(&art).unwrap().effects[1].enabled());
    s.undo().unwrap();
    assert_eq!(s.art_effect_get(&art).unwrap().effects, two);
    s.redo().unwrap();
    s.undo().unwrap();
    // Edit the shadow's fields; the id stays.
    let patch = EffectPatch {
        dx_pt: Some(-3.0),
        blur_pt: Some(0.0),
        color: Some(ColorValue::rgb(Color::rgb(0, 0, 0xff))),
        ..EffectPatch::default()
    };
    assert!(s.art_effect_set(&art, &id, patch).unwrap());
    let edited = s.art_effect_get(&art).unwrap().effects[1].clone();
    assert_eq!(edited.id(), added.id());
    assert_eq!(
        edited.kind(),
        &EffectKind::drop_shadow(-3.0, 6.0, 0.0, ColorValue::rgb(Color::rgb(0, 0, 0xff)), 0.6)
    );
    s.undo().unwrap();
    // Remove, undo, redo.
    assert!(s.art_effect_remove(&art, &blur.id().to_string()).unwrap());
    assert_eq!(
        s.art_effect_get(&art).unwrap().effects,
        std::slice::from_ref(&added)
    );
    s.undo().unwrap();
    assert_eq!(s.art_effect_get(&art).unwrap().effects, two);
    s.redo().unwrap();
    assert_eq!(s.art_effect_get(&art).unwrap().effects, [added]);
    // Back to the start: the project JSON of before, byte for byte.
    s.undo().unwrap();
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(content(&s), plain);
}

#[test]
fn bad_values_missing_effects_and_locked_nodes_are_refused_without_a_change() {
    let (mut s, _, art) = session();
    let shadow_id = s.art_effect_add(&art, shadow()).unwrap().id().to_string();
    let revision = s.revision();
    for (spec, path) in [
        (
            EffectSpec {
                dx_pt: Some(500.0),
                ..shadow()
            },
            "/dx_pt",
        ),
        (
            EffectSpec {
                blur_pt: Some(-1.0),
                ..shadow()
            },
            "/blur_pt",
        ),
        (
            EffectSpec {
                opacity: Some(2.0),
                ..shadow()
            },
            "/opacity",
        ),
        (
            EffectSpec {
                color: Some(ColorValue::cmyk(0.0, 0.0, 0.0, 120.0)),
                ..shadow()
            },
            "/color",
        ),
        (
            EffectSpec {
                radius_pt: Some(1.0),
                ..shadow()
            },
            "/radius_pt",
        ),
        (
            EffectSpec {
                radius_pt: Some(f64::NAN),
                ..EffectSpec::new(EffectKindName::Blur)
            },
            "/radius_pt",
        ),
        (
            EffectSpec {
                dx_pt: Some(1.0),
                ..EffectSpec::new(EffectKindName::Blur)
            },
            "/dx_pt",
        ),
    ] {
        let e = s.art_effect_add(&art, spec).unwrap_err();
        assert_eq!(refused_at(e), (path.to_string(), "range".to_string()));
    }
    let e = s
        .art_effect_set(
            &art,
            &shadow_id,
            EffectPatch {
                dy_pt: Some(f64::INFINITY),
                ..EffectPatch::default()
            },
        )
        .unwrap_err();
    assert_eq!(refused_at(e), ("/dy_pt".into(), "range".into()));
    let e = s
        .art_effect_set(&art, "not-an-id", EffectPatch::default())
        .unwrap_err();
    assert_eq!(
        refused_at(e),
        ("/effect_id".into(), "missing_target".into())
    );
    let e = s
        .art_effect_remove(&art, &EffectId::new().to_string())
        .unwrap_err();
    assert_eq!(
        refused_at(e),
        ("/effect_id".into(), "missing_target".into())
    );
    assert!(matches!(
        s.art_effect_get(&EffectId::new().to_string()),
        Err(SessionError::ArtNotFound(_))
    ));
    assert_eq!(s.revision(), revision, "nothing was committed");
    // Sixteen at most.
    for _ in 1..carto_core::art::MAX_EFFECTS {
        s.art_effect_add(&art, EffectSpec::new(EffectKindName::Blur))
            .unwrap();
    }
    let full = s.revision();
    let e = s.art_effect_add(&art, shadow()).unwrap_err();
    assert_eq!(refused_at(e), ("/effects".into(), "range".into()));
    assert_eq!(s.revision(), full);
    for _ in 1..carto_core::art::MAX_EFFECTS {
        s.undo().unwrap();
    }
    assert_eq!(s.art_effect_get(&art).unwrap().effects.len(), 1);
    // Locked: every edit refused, the reading allowed.
    s.set_art_locked(&art, true).unwrap();
    let locked = s.revision();
    assert!(matches!(
        s.art_effect_add(&art, shadow()),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.art_effect_set(&art, &shadow_id, EffectPatch::default()),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.art_effect_remove(&art, &shadow_id),
        Err(SessionError::Locked(_))
    ));
    assert_eq!(s.revision(), locked);
    assert_eq!(s.art_effect_get(&art).unwrap().effects.len(), 1);
}

#[test]
fn effects_survive_saving_and_reopening_and_widen_the_canvas_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let (mut s, page, art) = session();
    let plain = s.page_scene(&page).unwrap().bounds_pt.unwrap();
    assert_eq!(plain, [100.0, 100.0, 172.0, 172.0]);
    s.art_effect_add(&art, shadow()).unwrap();
    s.art_effect_add(
        &art,
        EffectSpec {
            enabled: Some(false),
            ..EffectSpec::new(EffectKindName::Blur)
        },
    )
    .unwrap();
    let before = s.art_effect_get(&art).unwrap();
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.art_effect_get(&art).unwrap(), before);
    // The canvas draws the shadow: its bounds reach 6 + 3σ = 12 pt past
    // the square right and down; the disabled blur adds nothing.
    let scene = reopened.page_scene(&page).unwrap();
    assert_eq!(scene.item_count, 1);
    assert_eq!(scene.path_count, 1);
    assert_eq!(scene.bounds_pt, Some([100.0, 100.0, 184.0, 184.0]));
    let (_, dl) = reopened.compile_canvas_page(&page).unwrap();
    let Item::Group(wrapper) = &dl.root.items[0] else {
        panic!("{:?}", dl.root.items[0]);
    };
    assert_eq!(wrapper.effects.len(), 1);
}

#[test]
fn png_svg_and_pdf_draw_effects() {
    let (mut s, page, art) = session();
    let id = s.art_effect_add(&art, shadow()).unwrap().id().to_string();
    let dir = tempfile::tempdir().unwrap();
    let export = |s: &Session, name: &str, format| {
        let path = dir.path().join(name);
        let options = PageExportOptions {
            format,
            dpi: 72.0,
            ..PageExportOptions::default()
        };
        s.export_page(&page, &path, &options, JobRequest::default(), &mut |_| true)
            .map(|_| path)
    };
    let png = export(&s, "a.png", PageExportFormat::Png).unwrap();
    // Right of the square, inside the shadow (it ends at 178 pt): dark on
    // the white page; past its reach, white.
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let channels = info.color_type.samples();
    let red = |x: usize, y: usize| buf[(y * info.width as usize + x) * channels];
    assert!(red(174, 140) < 160, "{}", red(174, 140));
    assert_eq!(red(190, 140), 255);
    let svg = std::fs::read_to_string(export(&s, "a.svg", PageExportFormat::Svg).unwrap()).unwrap();
    assert!(svg.contains("<feOffset"), "{svg}");
    let path = export(&s, "a.pdf", PageExportFormat::Pdf).unwrap();
    let pdf = std::fs::read(path).unwrap();
    assert!(String::from_utf8_lossy(&pdf).contains("/Subtype /Image"));
    // With the shadow disabled the PDF needs no effect image.
    let off = EffectPatch {
        enabled: Some(false),
        ..EffectPatch::default()
    };
    assert!(s.art_effect_set(&art, &id, off).unwrap());
    let path = export(&s, "off.pdf", PageExportFormat::Pdf).unwrap();
    let pdf = std::fs::read(path).unwrap();
    assert!(!String::from_utf8_lossy(&pdf).contains("/Subtype /Image"));
}

#[test]
fn groups_and_text_take_effects_too() {
    let (mut s, page, art) = session();
    let text = s
        .add_text(
            &page,
            crate::TextSpec {
                name: Some("Title".into()),
                at_pt: [72.0, 72.0],
                content: "Larkspur".into(),
                font: carto_core::art::FontSpec::new("Helvetica", 24.0),
                align: None,
                tracking_pt: None,
                fill: None,
                index: None,
                frame: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.art_effect_add(&text, shadow()).unwrap();
    let group = s.art_group(&[art.clone(), text.clone()], None).unwrap();
    let group = group.node.id.to_string();
    s.art_effect_add(&group, EffectSpec::new(EffectKindName::Blur))
        .unwrap();
    assert_eq!(s.art_effect_get(&group).unwrap().effects.len(), 1);
    assert_eq!(s.art_effect_get(&text).unwrap().effects.len(), 1);
}

#[test]
fn pdf_compositor_snapshot_preflight_names_the_same_localized_region_as_the_export() {
    let (mut session, page, art) = session();
    session
        .set_page(
            &page,
            crate::PagePatch {
                bleed_pt: Some(12.),
                ..Default::default()
            },
        )
        .unwrap();
    session.art_effect_add(&art, shadow()).unwrap();
    let target = session
        .add_rect(
            &page,
            RectSpec {
                name: Some("Masked artwork".into()),
                at_pt: [80., 80.],
                size_pt: [120., 120.],
                corner_pt: None,
                fill: Some(Color::BLACK.into()),
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let group = session.art_group(&[target, art.clone()], None).unwrap();
    session
        .art_mask_make(
            &group.node.id.to_string(),
            Some(&art),
            carto_core::art::MaskKind::Luminance,
            false,
            true,
        )
        .unwrap();
    session
        .set_art(
            &art,
            crate::ArtPatch {
                visible: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
    for (dpi, include_bleed) in [(150., false), (600., true)] {
        let report = session
            .preflight_snapshot()
            .run(&crate::PreflightRequest {
                profile: crate::PreflightProfile::Proof,
                scope: crate::PreflightScope::Document,
                output_intent: None,
                effect_dpi: Some(dpi),
                include_bleed,
            })
            .unwrap();
        let finding = report
            .findings
            .iter()
            .find(|f| f.code == crate::FindingCode::RasterEffect)
            .unwrap();
        assert_eq!(finding.severity, crate::FindingSeverity::Note);
        let dir = tempfile::tempdir().unwrap();
        let run = session
            .export_page(
                &page,
                &dir.path().join("lookout.pdf"),
                &PageExportOptions {
                    format: PageExportFormat::Pdf,
                    dpi,
                    include_bleed,
                    ..Default::default()
                },
                JobRequest::default(),
                &mut |_| true,
            )
            .unwrap();
        let crate::Started::New(receipt) = run else {
            panic!("expected a fresh staged publication")
        };
        assert_eq!(
            serde_json::to_value(&receipt.rasterized_regions).unwrap(),
            finding.evidence["rasterized_regions"]
        );
        assert_eq!(receipt.rasterized_regions[0].dpi, dpi);
        assert_eq!(finding.evidence["include_bleed"], include_bleed);
    }
}
