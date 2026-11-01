//! North arrows through the session (#865): one undo step each, linked only
//! to a map frame on their page, measured from the frame each time they are
//! read, kept across save and reopen, and never left without their frame by
//! a removal. Synthetic frames (D-3): UTM zone 32N at 47° N, whose central
//! meridian is 9° E, and ADR 0015's E12 point at 11° E.
use carto_core::Color;
use carto_core::command::ChangeFacet;
use carto_core::display_list::Item;
use carto_render::page::{PageCompileOptions, compile_page};

use super::*;
use crate::{FramePatch, FrameSpec, LinkedArt, PageSize, PageSpec, RectSpec, ScaleBarSpec};

const E12_GAMMA: f64 = 1.463;
const TOLERANCE_DEG: f64 = 0.05;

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

fn frame_spec(name: &str, at: [f64; 2], scale: f64) -> FrameSpec {
    FrameSpec {
        name: Some(name.into()),
        at_pt: Some(at),
        size_pt: Some([400.0, 300.0]),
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

/// An Equal Earth project with one A4 page holding a 1:25 000 UTM 32N frame
/// centred on its central meridian at 47° N and a geographic frame, and a
/// second page with a frame of its own: (session, page, utm, geographic,
/// other page's frame).
fn session() -> (Session, String, String, String, String) {
    let mut s = Session::new("Arrows");
    s.set_crs("EPSG:8857").unwrap();
    let p1 = page(&mut s);
    let utm = s
        .add_frame(&p1, frame_spec("UTM", [40.0, 40.0], 25_000.0))
        .unwrap()
        .node
        .id
        .to_string();
    s.set_frame(
        &utm,
        FramePatch {
            crs: Some(Some("EPSG:32632".into())),
            center: Some([500_000.0, 5_205_000.0]),
            ..FramePatch::default()
        },
    )
    .unwrap();
    let geographic = s
        .add_frame(&p1, frame_spec("Geographic", [40.0, 400.0], 1e6))
        .unwrap()
        .node
        .id
        .to_string();
    s.set_frame(
        &geographic,
        FramePatch {
            crs: Some(Some("EPSG:4326".into())),
            center: Some([11.0, 47.0]),
            ..FramePatch::default()
        },
    )
    .unwrap();
    let p2 = page(&mut s);
    let other = s
        .add_frame(&p2, frame_spec("Other", [40.0, 40.0], 1e6))
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, p1, utm, geographic, other)
}

fn spec(frame: &str) -> NorthArrowSpec {
    NorthArrowSpec {
        name: None,
        frame: frame.into(),
        at_pt: [480.0, 60.0],
        mode: None,
        reference: None,
        style: None,
        size_pt: None,
        font: None,
        fill: None,
        index: None,
    }
}

fn e12() -> NorthReferenceSpec {
    NorthReferenceSpec::Point {
        x: 11.0,
        y: 47.0,
        crs: Some("EPSG:4326".into()),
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

fn gamma(r: &NorthArrowRecord) -> f64 {
    r.measured.as_ref().unwrap().measure.convergence_deg
}

/// #865's acceptance through the session: on the UTM 32N frame at 47° N
/// the arrow reports γ = 0 ±0.05° on the central meridian (the frame's
/// centre, 9° E) and E12's +1.463° ±0.05° at 11° E; each add is one undo
/// step, and the stored node holds no derived value.
#[test]
fn an_arrow_reports_the_frames_convergence_at_its_reference() {
    let (mut s, p1, utm, geographic, _) = session();
    let before = content(&s);
    let centre = s.add_north_arrow(&p1, spec(&utm)).unwrap();
    assert_eq!(s.undo_label(), Some("Add north arrow “North arrow 1”"));
    assert_eq!(s.take_change_events()[0].document, [ChangeFacet::Page]);
    assert!(gamma(&centre).abs() < TOLERANCE_DEG, "{}", gamma(&centre));
    let m = centre.measured.as_ref().unwrap();
    assert_eq!(m.mode, NorthMode::True);
    assert_eq!(m.measure.crs, "EPSG:32632");
    assert_eq!(m.measure.reference_xy, [500_000.0, 5_205_000.0]);
    assert!((m.measure.reference_lonlat[0] - 9.0).abs() < 1e-9);
    assert!((m.measure.reference_lonlat[1] - 47.0).abs() < 0.01);
    assert_eq!(centre.frame_id.to_string(), utm);
    assert_eq!(centre.warning, None);
    let ArtKind::NorthArrow {
        mode,
        reference,
        style,
        size_pt,
        font,
        ..
    } = &centre.record.node.kind
    else {
        panic!()
    };
    assert_eq!(
        (*mode, reference, *style),
        (
            NorthMode::True,
            &NorthReference::FrameCentre,
            NorthArrowStyle::Arrow
        )
    );
    assert!((size_pt - DEFAULT_NORTH_ARROW_SIZE_PT).abs() < 1e-12);
    assert_eq!(font, &FontSpec::new("Helvetica", 10.0));

    let east = s
        .add_north_arrow(
            &p1,
            NorthArrowSpec {
                reference: Some(e12()),
                ..spec(&utm)
            },
        )
        .unwrap();
    assert!(
        (gamma(&east) - E12_GAMMA).abs() < TOLERANCE_DEG,
        "{}",
        gamma(&east)
    );
    let m = east.measured.as_ref().unwrap();
    assert_eq!(m.grid_north_deg, 0.0);
    assert!((m.true_north_deg + E12_GAMMA).abs() < TOLERANCE_DEG);
    assert_eq!(m.drawn_deg, m.true_north_deg);
    // The frame CRS moves the anchor; the stored node stays.
    let stored = east.record.node.clone();
    s.set_frame(
        &utm,
        FramePatch {
            crs: Some(Some("EPSG:32633".into())),
            center: Some([500_000.0, 5_205_000.0]),
            ..FramePatch::default()
        },
    )
    .unwrap();
    let moved = s.north_arrow_get(&stored.id.to_string()).unwrap();
    assert!(gamma(&moved) < -2.9, "{}", gamma(&moved));
    assert_eq!(moved.record.node, stored, "derived values are never stored");

    // A geographic frame has none.
    let flat = s.add_north_arrow(&p1, spec(&geographic)).unwrap();
    assert_eq!(gamma(&flat), 0.0);

    for _ in 0..4 {
        s.undo().unwrap();
    }
    assert_eq!(content(&s), before);
}

/// #865's acceptance: switching True → Grid changes only the arrow, in one
/// step: the node's mode, its drawn angle (to 0) and its compiled group;
/// every other node's compiled group is the same. Undo restores the
/// document byte for byte (its revision counter aside).
#[test]
fn true_to_grid_changes_only_the_arrow_and_undo_restores_it() {
    let (mut s, p1, utm, _, _) = session();
    let added = s
        .add_north_arrow(
            &p1,
            NorthArrowSpec {
                reference: Some(e12()),
                ..spec(&utm)
            },
        )
        .unwrap();
    let id = added.record.node.id.to_string();
    let page: carto_core::art::PageId = p1.parse().unwrap();
    let compile = |s: &Session| {
        compile_page(&s.project, None, page, &PageCompileOptions::default())
            .unwrap()
            .root
            .items
    };
    // The document without its revision counter, which every step bumps.
    let bytes = |s: &Session| serde_json::to_string(&content(s)).unwrap();
    let json_before = bytes(&s);
    let groups_before = compile(&s);
    assert!(
        s.set_north_arrow(
            &id,
            NorthArrowPatch {
                mode: Some(NorthMode::Grid),
                ..NorthArrowPatch::default()
            }
        )
        .unwrap()
    );
    assert_eq!(s.undo_label(), Some("Edit “North arrow 1”"));
    let got = s.north_arrow_get(&id).unwrap();
    let m = got.measured.as_ref().unwrap();
    assert_eq!((m.mode, m.drawn_deg), (NorthMode::Grid, 0.0));
    let mut expected = added.record.node.clone();
    if let ArtKind::NorthArrow { mode, .. } = &mut expected.kind {
        *mode = NorthMode::Grid;
    }
    assert_eq!(got.record.node, expected, "only the mode changed");
    let groups_after = compile(&s);
    assert_eq!(groups_before.len(), groups_after.len());
    let name = |i: &Item| match i {
        Item::Group(g) => g.name.clone(),
        _ => None,
    };
    for (one, two) in groups_before.iter().zip(&groups_after) {
        if name(one).as_deref() == Some("North arrow 1") {
            assert_ne!(one, two, "the arrow turned");
        } else {
            assert_eq!(one, two, "{:?} changed", name(one));
        }
    }
    // The same again is unchanged, and no step.
    assert!(
        !s.set_north_arrow(
            &id,
            NorthArrowPatch {
                mode: Some(NorthMode::Grid),
                ..NorthArrowPatch::default()
            }
        )
        .unwrap()
    );
    s.undo().unwrap();
    assert_eq!(bytes(&s), json_before, "byte-identical");
    assert_eq!(compile(&s), groups_before);
    s.redo().unwrap();
    assert_eq!(s.north_arrow_get(&id).unwrap().record.node, expected);
}

/// Every field of a north arrow changes in one step; a font patch keeps
/// the rest of the font; bad values, another kind and a bad link are
/// refused at the argument that holds them with nothing changed; a locked
/// arrow takes no edit.
#[test]
fn set_north_arrow_is_one_step_and_refuses_bad_values() {
    let (mut s, p1, utm, geographic, other) = session();
    let id = s
        .add_north_arrow(&p1, spec(&utm))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let before = content(&s);
    let patch = NorthArrowPatch {
        frame: Some(geographic.clone()),
        mode: Some(NorthMode::Grid),
        reference: Some(NorthReferenceSpec::Point {
            x: 12.0,
            y: 46.0,
            crs: None,
        }),
        style: Some(NorthArrowStyle::Split),
        size_pt: Some(60.0),
        font: Some(FontPatch {
            size_pt: Some(12.0),
            ..FontPatch::default()
        }),
    };
    assert!(s.set_north_arrow(&id, patch.clone()).unwrap());
    let got = s.north_arrow_get(&id).unwrap();
    assert_eq!(got.frame_id.to_string(), geographic);
    // A point without a CRS is in the frame it is linked to.
    assert_eq!(
        got.record.node.kind,
        ArtKind::NorthArrow {
            frame: geographic.parse().unwrap(),
            mode: NorthMode::Grid,
            reference: NorthReference::Point(GeoPoint {
                crs: Crs::WGS84,
                x: 12.0,
                y: 46.0,
            }),
            style: NorthArrowStyle::Split,
            size_pt: 60.0,
            font: FontSpec::new("Helvetica", 12.0),
        }
    );
    assert!(!s.set_north_arrow(&id, patch).unwrap());
    s.undo().unwrap();
    assert_eq!(content(&s), before);

    for (patch, path) in [
        (
            NorthArrowPatch {
                size_pt: Some(0.0),
                ..NorthArrowPatch::default()
            },
            "/size_pt",
        ),
        (
            NorthArrowPatch {
                font: Some(FontPatch {
                    size_pt: Some(30.0),
                    ..FontPatch::default()
                }),
                ..NorthArrowPatch::default()
            },
            "/font/size_pt",
        ),
        (
            NorthArrowPatch {
                reference: Some(NorthReferenceSpec::Point {
                    x: 0.0,
                    y: 0.0,
                    crs: Some("EPSG:999999".into()),
                }),
                ..NorthArrowPatch::default()
            },
            "/reference",
        ),
        (
            NorthArrowPatch {
                frame: Some(other.clone()),
                ..NorthArrowPatch::default()
            },
            "/frame",
        ),
    ] {
        assert_eq!(refusal(s.set_north_arrow(&id, patch)).path, path);
    }
    let r = refusal(s.north_arrow_get(&utm));
    assert_eq!((r.path.as_str(), r.code.as_str()), ("/art_id", "type"));
    // A scale bar is not a north arrow, nor the other way round.
    let bar = s
        .add_scale_bar(
            &p1,
            ScaleBarSpec {
                name: None,
                frame: utm.clone(),
                at_pt: [40.0, 360.0],
                length_hint_pt: None,
                units: None,
                segments: None,
                style: None,
                font: None,
                show_note: None,
                fill: None,
                index: None,
            },
        )
        .unwrap()
        .record
        .node
        .id
        .to_string();
    assert_eq!(refusal(s.north_arrow_get(&bar)).code, "type");
    assert_eq!(refusal(s.scale_bar_get(&id)).code, "type");
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    s.set_art_locked(&id, true).unwrap();
    assert!(matches!(
        s.set_north_arrow(
            &id,
            NorthArrowPatch {
                mode: Some(NorthMode::Grid),
                ..NorthArrowPatch::default()
            }
        ),
        Err(SessionError::Locked(_))
    ));
}

/// The link is a map frame on the arrow's page, given on add, by
/// `set_north_arrow` or through `set_art`'s `linked_frame`; the message
/// names a north arrow. Its transform is rigid.
#[test]
fn a_link_must_be_a_map_frame_on_the_same_page() {
    let (mut s, p1, utm, _, other) = session();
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
    for frame in [rect.as_str(), other.as_str(), "not-an-id"] {
        let r = refusal(s.add_north_arrow(&p1, spec(frame)));
        assert_eq!((r.path.as_str(), r.code.as_str()), ("/frame", "range"));
        assert!(r.message.contains("a north arrow is linked to a map frame"));
    }
    // A bad size or label on add is at its own argument; a bad position at
    // at_pt.
    let r = refusal(s.add_north_arrow(
        &p1,
        NorthArrowSpec {
            size_pt: Some(-1.0),
            ..spec(&utm)
        },
    ));
    assert_eq!(r.path, "/size_pt");
    let r = refusal(s.add_north_arrow(
        &p1,
        NorthArrowSpec {
            at_pt: [f64::NAN, 0.0],
            ..spec(&utm)
        },
    ));
    assert_eq!(r.path, "/at_pt");
    assert_eq!(content(&s), before);
    let id = s
        .add_north_arrow(&p1, spec(&utm))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let before = content(&s);
    let r = refusal(s.set_art(
        &id,
        ArtPatch {
            linked_frame: Some(rect.parse().unwrap()),
            ..ArtPatch::default()
        },
    ));
    assert_eq!((r.path.as_str(), r.code.as_str()), ("/frame", "range"));
    let r = refusal(s.set_art(
        &id,
        ArtPatch {
            transform: Some([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]),
            ..ArtPatch::default()
        },
    ));
    assert_eq!(r.path, "/transform");
    assert!(r.message.contains("size_pt"), "{}", r.message);
    assert_eq!(content(&s), before);
}

/// Removing a frame an arrow is linked to, without the arrow, is refused
/// with `linked` naming the arrow; `remove` takes it too and `retarget`
/// links it to another frame on its page, each one undo step.
#[test]
fn removing_a_linked_frame_offers_remove_or_retarget() {
    let (mut s, p1, utm, geographic, other) = session();
    let id = s
        .add_north_arrow(&p1, spec(&utm))
        .unwrap()
        .record
        .node
        .id
        .to_string();
    let before = content(&s);
    let r = refusal(s.remove_art(&[&utm]));
    assert_eq!((r.path.as_str(), r.code.as_str()), ("/art_ids", "linked"));
    assert!(
        r.message.contains("north arrow “North arrow 1”"),
        "{}",
        r.message
    );
    assert_eq!(content(&s), before);
    assert_eq!(
        s.remove_art_with(&[&utm], Some(LinkedArt::Remove)).unwrap(),
        2
    );
    assert_eq!(s.undo_label(), Some("Remove artwork"));
    assert!(s.art_get(&id).is_err());
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    let r = refusal(s.remove_art_with(&[&utm], Some(LinkedArt::Retarget(other.clone()))));
    assert_eq!(r.path, "/linked/retarget");
    assert!(r.message.contains("north arrow"), "{}", r.message);
    assert_eq!(
        s.remove_art_with(&[&utm], Some(LinkedArt::Retarget(geographic.clone())))
            .unwrap(),
        1
    );
    let got = s.north_arrow_get(&id).unwrap();
    assert_eq!(got.frame_id.to_string(), geographic);
    assert_eq!(gamma(&got), 0.0);
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    assert_eq!(s.remove_art(&[&utm, &id]).unwrap(), 2);
}

/// A dangling arrow (a hand-edited file) reads back with a warning and no
/// measurement.
#[test]
fn a_dangling_arrow_reads_back_with_a_warning() {
    let (mut s, p1, utm, _, _) = session();
    let id = s.add_north_arrow(&p1, spec(&utm)).unwrap().record.node.id;
    let utm_id: ArtId = utm.parse().unwrap();
    for page in &mut s.project.pages {
        page.items.retain(|n| n.id != utm_id);
    }
    let got = s.north_arrow_get(&id.to_string()).unwrap();
    assert_eq!(got.measured, None);
    assert!(got.warning.unwrap().contains("not on its page"));
}

#[test]
fn an_arrow_survives_saving_and_reopening_the_package() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("p.bcarto");
    let (mut s, p1, utm, _, _) = session();
    let added = s
        .add_north_arrow(
            &p1,
            NorthArrowSpec {
                reference: Some(e12()),
                mode: Some(NorthMode::Grid),
                style: Some(NorthArrowStyle::Split),
                ..spec(&utm)
            },
        )
        .unwrap();
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    let got = reopened
        .north_arrow_get(&added.record.node.id.to_string())
        .unwrap();
    assert_eq!(got, added);
}
