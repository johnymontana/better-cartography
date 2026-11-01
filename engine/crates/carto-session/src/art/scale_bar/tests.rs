//! Scale bars through the session (#853): one undo step each, linked only
//! to a map frame on their page, measured from the frame each time they
//! are read, kept across save and reopen, and never left without their
//! frame by a removal.
use carto_core::Color;
use carto_core::art::PT_PER_MM;
use carto_core::command::ChangeFacet;

use super::*;
use crate::{FramePatch, FrameSpec, PageSize, PageSpec, RectSpec};

fn page(s: &mut Session) -> String {
    s.add_page(PageSpec {
        name: None,
        size_pt: PageSize::A4.size_pt(false),
        margins_pt: None,
        bleed_pt: None,
        index: None,
    })
    .unwrap()
    .id
    .to_string()
}

fn frame_spec(name: &str, at: [f64; 2], size: [f64; 2], scale: f64) -> FrameSpec {
    FrameSpec {
        name: Some(name.into()),
        at_pt: Some(at),
        size_pt: Some(size),
        center: Some([0.0, 0.0]),
        scale_denominator: Some(scale),
        rotation_deg: None,
        clip: None,
        fill: None,
        stroke: Some(Color::BLACK.into()),
        stroke_width_pt: None,
        index: None,
    }
}

/// An Equal Earth project with one A4 page holding a 1:25 000 UTM frame on
/// its central meridian and a world locator, and a second page with a
/// frame of its own: (session, page, main, locator, other page's frame).
fn session() -> (Session, String, String, String, String) {
    let mut s = Session::new("Bars");
    s.set_crs("EPSG:8857").unwrap();
    let p1 = page(&mut s);
    let main = s
        .add_frame(
            &p1,
            frame_spec("Main", [40.0, 40.0], [500.0, 400.0], 25_000.0),
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.set_frame(
        &main,
        FramePatch {
            crs: Some(Some("EPSG:32632".into())),
            center: Some([500_000.0, 5_200_000.0]),
            ..FramePatch::default()
        },
    )
    .unwrap();
    let locator = s
        .add_frame(
            &p1,
            frame_spec("Locator", [40.0, 480.0], [340.157, 255.118], 300_000_000.0),
        )
        .unwrap()
        .node
        .id
        .to_string();
    let p2 = page(&mut s);
    let other = s
        .add_frame(&p2, frame_spec("Other", [40.0, 40.0], [200.0, 200.0], 1e6))
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, p1, main, locator, other)
}

fn spec(frame: &str) -> ScaleBarSpec {
    ScaleBarSpec {
        name: None,
        frame: frame.into(),
        at_pt: [40.0, 450.0],
        length_hint_pt: Some(50.0 * PT_PER_MM),
        units: None,
        segments: None,
        style: None,
        font: None,
        show_note: None,
        fill: None,
        index: None,
    }
}

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn refusal(result: Result<impl std::fmt::Debug, SessionError>) -> ValidationProblem {
    match result {
        Err(SessionError::Validation(problems)) => problems[0].clone(),
        other => panic!("{other:?}"),
    }
}

fn length_mm(r: &ScaleBarRecord) -> f64 {
    r.measured.as_ref().unwrap().length_pt / PT_PER_MM
}

/// #853's acceptance through the session: the bar for the 1:25 000 frame
/// reads 0–1 km at 40 mm ±0.1 mm, and 0–2 km at 1:50 000 after the frame's
/// scale changes (one undo step each, the bar's stored node untouched);
/// the world locator's bar says its scale varies.
#[test]
fn a_bar_follows_its_frames_scale_and_says_where_it_measures() {
    let (mut s, p1, main, locator, _) = session();
    let before = content(&s);
    let added = s.add_scale_bar(&p1, spec(&main)).unwrap();
    assert_eq!(s.undo_label(), Some("Add scale bar “Scale bar 1”"));
    assert_eq!(s.take_change_events()[0].document, [ChangeFacet::Page]);
    let m = added.measured.as_ref().unwrap();
    assert_eq!(
        m.measure.method,
        carto_render::page::scale_bar::MeasureMethod::Projected
    );
    assert!((m.measure.scale_factor.unwrap() - 0.9996).abs() < 1e-6);
    assert_eq!((m.unit.as_str(), m.ground_length_m), ("km", 1000.0));
    assert_eq!(m.labels.first().map(String::as_str), Some("0"));
    assert_eq!(m.labels.last().map(String::as_str), Some("1"));
    assert_eq!(m.note, "measured at frame centre");
    assert!(
        (length_mm(&added) - 40.0).abs() < 0.1,
        "{}",
        length_mm(&added)
    );
    assert_eq!(added.frame_id.to_string(), main);
    assert_eq!(added.warning, None);
    let bar = added.record.node.id.to_string();
    let stored = added.record.node.clone();

    s.set_frame(
        &main,
        FramePatch {
            scale_denominator: Some(50_000.0),
            ..FramePatch::default()
        },
    )
    .unwrap();
    let got = s.scale_bar_get(&bar).unwrap();
    let m = got.measured.as_ref().unwrap();
    assert_eq!((m.unit.as_str(), m.ground_length_m), ("km", 2000.0));
    assert!((length_mm(&got) - 40.0).abs() < 0.1);
    assert_eq!(got.record.node, stored, "derived values are never stored");

    let world = s.add_scale_bar(&p1, spec(&locator)).unwrap();
    let m = world.measured.as_ref().unwrap();
    assert!(m.measure.scale_varies);
    assert_eq!(m.note, "scale varies; measured at centre");

    s.undo().unwrap();
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    s.redo().unwrap();
    assert_eq!(s.scale_bar_get(&bar).unwrap().record.node, stored);
}

/// A bar's own fields change in one step; the same again is unchanged; a
/// font patch keeps the rest of the font; another kind is refused.
#[test]
fn set_scale_bar_is_one_step_and_refuses_other_kinds() {
    let (mut s, p1, main, locator, _) = session();
    let bar = s
        .add_scale_bar(&p1, spec(&main))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let before = content(&s);
    let patch = ScaleBarPatch {
        frame: Some(locator.clone()),
        units: Some(ScaleUnits::Imperial),
        segments: Some(2),
        length_hint_pt: Some(30.0 * PT_PER_MM),
        style: Some(ScaleBarStyle::Ticks),
        font: Some(FontPatch {
            size_pt: Some(10.0),
            ..FontPatch::default()
        }),
        show_note: Some(false),
    };
    assert!(s.set_scale_bar(&bar, patch.clone()).unwrap());
    assert_eq!(s.undo_label(), Some("Edit “Scale bar 1”"));
    let got = s.scale_bar_get(&bar).unwrap();
    assert_eq!(got.frame_id.to_string(), locator);
    let ArtKind::ScaleBar {
        units,
        segments,
        style,
        label_format,
        ..
    } = &got.record.node.kind
    else {
        panic!()
    };
    assert_eq!(
        (*units, *segments, *style, label_format.show_note),
        (ScaleUnits::Imperial, 2, ScaleBarStyle::Ticks, false)
    );
    assert_eq!(label_format.font, FontSpec::new("Helvetica", 10.0));
    assert!(!s.set_scale_bar(&bar, patch).unwrap());
    s.undo().unwrap();
    assert_eq!(content(&s), before);

    for (patch, path) in [
        (
            ScaleBarPatch {
                segments: Some(0),
                ..ScaleBarPatch::default()
            },
            "/segments",
        ),
        (
            ScaleBarPatch {
                length_hint_pt: Some(-1.0),
                ..ScaleBarPatch::default()
            },
            "/length_hint_pt",
        ),
        (
            ScaleBarPatch {
                font: Some(FontPatch {
                    size_pt: Some(0.0),
                    ..FontPatch::default()
                }),
                ..ScaleBarPatch::default()
            },
            "/font/size_pt",
        ),
    ] {
        assert_eq!(refusal(s.set_scale_bar(&bar, patch)).path, path);
    }
    let r = refusal(s.scale_bar_get(&main));
    assert_eq!((r.path.as_str(), r.code.as_str()), ("/art_id", "type"));
    assert_eq!(content(&s), before);
    // A locked bar takes no edit.
    s.set_art_locked(&bar, true).unwrap();
    assert!(matches!(
        s.set_scale_bar(
            &bar,
            ScaleBarPatch {
                segments: Some(3),
                ..ScaleBarPatch::default()
            }
        ),
        Err(SessionError::Locked(_))
    ));
}

/// The link is a map frame on the bar's page, whether it is given on add,
/// by `set_scale_bar` or through `set_art`'s `linked_frame`; anything else
/// is a `range` refusal at `/frame` with nothing changed.
#[test]
fn a_link_must_be_a_map_frame_on_the_same_page() {
    let (mut s, p1, main, _, other) = session();
    let rect = s
        .add_rect(
            &p1,
            RectSpec {
                name: None,
                at_pt: [0.0, 0.0],
                size_pt: [10.0, 10.0],
                corner_pt: None,
                fill: None,
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let before = content(&s);
    for frame in [
        rect.as_str(),
        other.as_str(),
        "not-an-id",
        &ArtId::new().to_string(),
    ] {
        let r = refusal(s.add_scale_bar(&p1, spec(frame)));
        assert_eq!(
            (r.path.as_str(), r.code.as_str()),
            ("/frame", "range"),
            "{frame}"
        );
    }
    assert_eq!(content(&s), before);
    let bar = s
        .add_scale_bar(&p1, spec(&main))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let before = content(&s);
    for frame in [&rect, &other] {
        let r = refusal(s.set_scale_bar(
            &bar,
            ScaleBarPatch {
                frame: Some(frame.clone()),
                ..ScaleBarPatch::default()
            },
        ));
        assert_eq!((r.path.as_str(), r.code.as_str()), ("/frame", "range"));
        let r = refusal(s.set_art(
            &bar,
            ArtPatch {
                linked_frame: Some(frame.parse().unwrap()),
                ..ArtPatch::default()
            },
        ));
        assert_eq!((r.path.as_str(), r.code.as_str()), ("/frame", "range"));
    }
    // A scale bar is moved and turned, never scaled: its length hint
    // resizes it.
    let r = refusal(s.set_art(
        &bar,
        ArtPatch {
            transform: Some([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]),
            ..ArtPatch::default()
        },
    ));
    assert_eq!(r.path, "/transform");
    assert!(r.message.contains("length_hint_pt"), "{}", r.message);
    assert_eq!(content(&s), before);
}

/// Removing a frame a bar is linked to, without the bar, is refused with
/// `linked` naming the bar and the choices; `remove` takes the bar too and
/// `retarget` links it to another frame on its page, each one undo step;
/// removing both, or the page, needs no choice.
#[test]
fn removing_a_linked_frame_offers_remove_or_retarget() {
    let (mut s, p1, main, locator, other) = session();
    let bar = s
        .add_scale_bar(&p1, spec(&main))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let before = content(&s);
    let r = refusal(s.remove_art(&[&main]));
    assert_eq!((r.path.as_str(), r.code.as_str()), ("/art_ids", "linked"));
    assert!(
        r.message.contains("“Main”")
            && r.message.contains("scale bar “Scale bar 1”")
            && r.message.contains("remove")
            && r.message.contains("retarget"),
        "{}",
        r.message
    );
    assert_eq!(content(&s), before);

    // Remove: both go, one step.
    assert_eq!(
        s.remove_art_with(&[&main], Some(LinkedArt::Remove))
            .unwrap(),
        2
    );
    assert_eq!(s.undo_label(), Some("Remove artwork"));
    assert!(s.art_get(&bar).is_err());
    s.undo().unwrap();
    assert_eq!(content(&s), before);

    // Retarget: to a frame on another page, or to the frame removed, is
    // refused; to the locator, one step that keeps the bar.
    for target in [&other, &main] {
        let r = refusal(s.remove_art_with(&[&main], Some(LinkedArt::Retarget(target.clone()))));
        assert_eq!(r.path, "/linked/retarget");
    }
    assert_eq!(content(&s), before);
    assert_eq!(
        s.remove_art_with(&[&main], Some(LinkedArt::Retarget(locator.clone())))
            .unwrap(),
        1
    );
    let got = s.scale_bar_get(&bar).unwrap();
    assert_eq!(got.frame_id.to_string(), locator);
    assert!(got.measured.unwrap().measure.scale_varies);
    s.undo().unwrap();
    assert_eq!(content(&s), before);

    // Both together, or the page, need no choice.
    assert_eq!(s.remove_art(&[&main, &bar]).unwrap(), 2);
    s.undo().unwrap();
    s.remove_page(&p1).unwrap();
    s.undo().unwrap();
    assert_eq!(content(&s), before);

    // A locked bar cannot be removed or retargeted with its frame.
    s.set_art_locked(&bar, true).unwrap();
    for linked in [LinkedArt::Remove, LinkedArt::Retarget(locator.clone())] {
        assert!(matches!(
            s.remove_art_with(&[&main], Some(linked)),
            Err(SessionError::Locked(_))
        ));
    }
}

/// A bar whose frame is gone (a hand-edited file) reads back with a
/// warning and no measurement, and its page still compiles.
#[test]
fn a_dangling_bar_reads_back_with_a_warning() {
    let (mut s, p1, main, _, _) = session();
    let bar = s.add_scale_bar(&p1, spec(&main)).unwrap().record.node.id;
    let main_id: ArtId = main.parse().unwrap();
    let page = s
        .project
        .pages
        .iter_mut()
        .find(|p| p.items.iter().any(|n| n.id == main_id));
    page.unwrap().items.retain(|n| n.id != main_id);
    let got = s.scale_bar_get(&bar.to_string()).unwrap();
    assert_eq!(got.measured, None);
    assert!(got.warning.unwrap().contains("not on its page"));
}

#[test]
fn a_bar_survives_saving_and_reopening_the_package() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("p.bcarto");
    let (mut s, p1, main, _, _) = session();
    let added = s.add_scale_bar(&p1, spec(&main)).unwrap();
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    let got = reopened
        .scale_bar_get(&added.record.node.id.to_string())
        .unwrap();
    assert_eq!(got, added);
}

/// Groups (#855): a frame in a group is still on the bar's page, and
/// removing the group takes the frame, so it needs the same choice.
#[test]
fn a_frame_in_a_group_links_and_its_group_needs_a_choice_to_go() {
    let (mut s, p1, main, locator, _) = session();
    let group = s
        .art_group(std::slice::from_ref(&main), Some("Maps"))
        .unwrap()
        .node
        .id
        .to_string();
    let bar = s
        .add_scale_bar(&p1, spec(&main))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let got = s.scale_bar_get(&bar).unwrap();
    assert_eq!(got.measured.unwrap().ground_length_m, 1000.0);
    let before = content(&s);
    let r = refusal(s.remove_art(&[&group]));
    assert_eq!((r.path.as_str(), r.code.as_str()), ("/art_ids", "linked"));
    assert_eq!(content(&s), before);
    assert_eq!(
        s.remove_art_with(&[&group], Some(LinkedArt::Retarget(locator.clone())))
            .unwrap(),
        1
    );
    assert_eq!(s.scale_bar_get(&bar).unwrap().frame_id.to_string(), locator);
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    // The bar and the group together need no choice.
    assert_eq!(s.remove_art(&[&group, &bar]).unwrap(), 2);
}
