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

#[test]
fn page_lifecycle_group_links_layer_edits_and_safe_delete_round_trip() {
    use crate::PageDisposition;
    use carto_core::feature_override::{
        FeatureOverrideConflict, FeatureOverrideConflictReason, FeatureScope,
    };
    use carto_core::{Crs, FeatureOverride, Layer, VectorSource, VectorStyle};
    let (mut s, page, frame, _, other_frame) = session();
    let old_frame: ArtId = frame.parse().unwrap();
    let bar = s.add_scale_bar(&page, spec(&frame)).unwrap().record.node.id;
    s.art_group(&[frame.clone(), bar.to_string()], Some("Map and scale"))
        .unwrap();
    let mut roads = Layer::vector(
        "Roads",
        VectorSource::Table {
            table: "roads".into(),
            geometry_column: "geom".into(),
            crs: Crs::default(),
            derived: None,
        },
        VectorStyle::default(),
    );
    let layer = roads.id;
    roads.feature_overrides.set(
        FeatureScope::Frame(old_frame),
        "7",
        Some(FeatureOverride {
            hidden: true,
            ..Default::default()
        }),
    );
    roads
        .feature_overrides
        .push_conflict(FeatureOverrideConflict {
            scope: FeatureScope::Frame(old_frame),
            key: "8".into(),
            reason: FeatureOverrideConflictReason::Orphaned,
            from_release: "1".into(),
            feature_override: FeatureOverride::default(),
            kept: false,
        });
    s.project.layers.push(roads);
    let original = s.project.pages[0].clone();
    let old_edits = s.project.layer(layer).unwrap().feature_overrides.clone();
    let copy = s
        .duplicate_page(&page, Some("Regional copy".into()))
        .unwrap()
        .id;
    let items = s.art_list(Some(&copy.to_string())).unwrap();
    let new_frame = items
        .iter()
        .find(|x| x.node.name == "Main")
        .unwrap()
        .node
        .id;
    let new_bar = items
        .iter()
        .find(|x| x.node.kind.linked_frame().is_some())
        .unwrap()
        .node
        .id;
    assert_eq!(
        s.project.art(new_bar).unwrap().kind.linked_frame(),
        Some(new_frame)
    );
    assert_ne!(new_frame, old_frame);
    assert_ne!(new_bar, bar);
    s.set_art(
        &new_frame.to_string(),
        serde_json::from_value(serde_json::json!({"transform":[1,0,0,1,90,55]})).unwrap(),
    )
    .unwrap();
    assert_eq!(s.project.pages[0], original);
    let edits = &s.project.layer(layer).unwrap().feature_overrides;
    assert_eq!(edits.frames[&old_frame], edits.frames[&new_frame]);
    assert_eq!(edits.conflicts.len(), 2);
    let snapshot = s.project.clone();
    let revision = s.revision();
    let deps = s.page_dependencies(&page).unwrap();
    assert_eq!(deps.dependants.len(), 1);
    assert_eq!((deps.dependants[0].active, deps.dependants[0].held), (1, 1));
    assert!(s.remove_page(&page).is_err());
    let retarget = |dst| {
        Some(PageDisposition::Retarget {
            targets: [(old_frame.to_string(), dst)].into_iter().collect(),
        })
    };
    assert!(s.remove_page_with(&page, retarget(new_frame)).is_err());
    assert_eq!(s.project, snapshot);
    assert_eq!(s.revision(), revision);
    let other: ArtId = other_frame.parse().unwrap();
    s.remove_page_with(&page, retarget(other)).unwrap();
    let edits = &s.project.layer(layer).unwrap().feature_overrides;
    assert!(!edits.frames.contains_key(&old_frame));
    assert_eq!(edits.frames[&other], old_edits.frames[&old_frame]);
    assert!(
        edits
            .conflicts
            .iter()
            .any(|c| c.scope == FeatureScope::Frame(other))
    );
    s.undo().unwrap();
    assert_eq!(s.project.pages, snapshot.pages);
    assert_eq!(s.project.layers, snapshot.layers);
    s.redo().unwrap();
    s.remove_page_with(&copy.to_string(), Some(PageDisposition::Remove))
        .unwrap();
    assert!(
        !s.project
            .layer(layer)
            .unwrap()
            .feature_overrides
            .frames
            .contains_key(&new_frame)
    );
    let loaded = carto_core::Project::from_json(&s.project_json().unwrap()).unwrap();
    assert_eq!(loaded.pages, s.project.pages);
    assert_eq!(loaded.layers, s.project.layers);
}

#[test]
fn page_lifecycle_rejects_cycles_and_repairs_a_legacy_cross_page_link() {
    use crate::PageDisposition;
    let (mut s, page, frame, _, other) = session();
    let bar = s.add_scale_bar(&page, spec(&frame)).unwrap().record.node.id;
    let before = s.project.clone();
    let cycle = carto_core::command::SetArt::new(
        bar,
        carto_core::command::ArtPatch {
            linked_frame: Some(bar),
            ..Default::default()
        },
    );
    assert!(s.history.execute(&mut s.project, Box::new(cycle)).is_err());
    assert_eq!(s.project, before);
    *s.project
        .art_mut(bar)
        .unwrap()
        .kind
        .page_link_mut()
        .unwrap() = bar;
    assert!(carto_core::art::validate_pages(&s.project.pages).is_err());
    *s.project
        .art_mut(bar)
        .unwrap()
        .kind
        .page_link_mut()
        .unwrap() = other.parse().unwrap();
    let foreign: ArtId = other.parse().unwrap();
    let foreign_page = s.project.locate_art(foreign).unwrap().0.to_string();
    assert!(s.page_dependencies(&page).unwrap().missing_targets[0].on_another_page);
    let third_page = s
        .add_page(PageSpec {
            name: Some("Third".into()),
            size_pt: [600.0, 800.0],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let third_frame = s
        .add_frame(
            &third_page,
            frame_spec("Replacement", [10., 10.], [200., 200.], 25000.),
        )
        .unwrap()
        .node
        .id;
    let third_bar = s
        .add_scale_bar(&third_page, spec(&third_frame.to_string()))
        .unwrap()
        .record
        .node
        .id;
    *s.project
        .art_mut(third_bar)
        .unwrap()
        .kind
        .page_link_mut()
        .unwrap() = foreign;
    let before = s.project.clone();
    let direct = carto_core::command::RemovePage::new(foreign_page.parse().unwrap());
    assert!(s.history.execute(&mut s.project, Box::new(direct)).is_err());
    assert_eq!(s.project, before);
    let report = s.page_dependencies(&foreign_page).unwrap();
    assert_eq!(report.dependants[0].artwork, Some(bar));
    assert!(s.remove_page(&foreign_page).is_err());
    let replacement = frame.parse().unwrap();
    s.remove_page_with(
        &foreign_page,
        Some(PageDisposition::Retarget {
            targets: [
                (format!("{foreign}@{page}"), replacement),
                (format!("{foreign}@{third_page}"), third_frame),
            ]
            .into_iter()
            .collect(),
        }),
    )
    .unwrap();
    assert_eq!(
        s.project.art(bar).unwrap().kind.linked_frame(),
        Some(replacement)
    );
    assert!(
        s.page_dependencies(&page)
            .unwrap()
            .missing_targets
            .is_empty()
    );
    assert_eq!(
        s.project.art(third_bar).unwrap().kind.linked_frame(),
        Some(third_frame)
    );
    s.undo().unwrap();
    assert_eq!(
        s.project.art(bar).unwrap().kind.linked_frame(),
        Some(foreign)
    );
}

#[test]
fn page_lifecycle_remaps_mask_clip_and_preserves_page_guides() {
    use carto_core::art::MaskKind;
    let (mut s, page, frame, _, _) = session();
    let rect = |name: &str| {
        serde_json::from_value::<RectSpec>(
            serde_json::json!({"name":name,"at_pt":[5,5],"size_pt":[100,100],"fill":"#336699"}),
        )
        .unwrap()
    };
    let clip = s
        .add_rect(&page, rect("Clipping outline"))
        .unwrap()
        .node
        .id
        .to_string();
    let mask = s
        .add_rect(&page, rect("Ink mask"))
        .unwrap()
        .node
        .id
        .to_string();
    let outer = s
        .art_group(
            &[frame.clone(), clip.clone(), mask.clone()],
            Some("Regional inset"),
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.art_clip_make(&outer, Some(&clip)).unwrap();
    s.art_mask_make(&outer, Some(&mask), MaskKind::Luminance, false, true)
        .unwrap();
    s.set_page(
        &page,
        serde_json::from_value(
            serde_json::json!({"guides":[{"axis":"vertical","position_pt":36.0}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let original = s.project.pages[0].clone();
    let id = s.duplicate_page(&page, None).unwrap().id;
    let copy = s.project.page(id).unwrap();
    assert_eq!(original.guides, copy.guides);
    let copied = group::all_nodes(&copy.items);
    let named = |name: &str| copied.iter().find(|n| n.name == name).unwrap().id;
    match &copy.art(named("Regional inset")).unwrap().kind {
        ArtKind::Group {
            clip: Some(c),
            mask: Some(m),
            ..
        } => {
            assert_eq!(*c, named("Clipping outline"));
            assert_ne!(c.to_string(), clip);
            assert_eq!(m.by, named("Ink mask"));
            assert_ne!(m.by.to_string(), mask);
        }
        _ => panic!("copy lost its mask or clip"),
    }
    assert_eq!(s.project.pages[0], original);
}

#[test]
fn page_lifecycle_default_copy_name_respects_utf8_and_size_limit() {
    let (mut s, page, ..) = session();
    let name = "山".repeat(85);
    s.set_page(
        &page,
        crate::PagePatch {
            name: Some(name.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let copy = s.duplicate_page(&page, None).unwrap();
    assert!(copy.name.ends_with(" copy"));
    assert!(copy.name.len() <= carto_core::art::MAX_NAME_BYTES);
    assert_eq!(s.page_list()[0].name, name);
    assert!(s.duplicate_page(&page, Some(name.repeat(2))).is_err());
}

#[test]
fn page_lifecycle_large_target_lists_are_shared_between_replacement_assignments() {
    use carto_core::feature_override::FeatureScope;
    use carto_core::{Crs, FeatureOverride, Layer, VectorSource, VectorStyle};
    let (mut s, page, frame, _, other) = session();
    let mut layer = Layer::vector(
        "Contours",
        VectorSource::Table {
            table: "contours".into(),
            geometry_column: "geometry".into(),
            crs: Crs::default(),
            derived: None,
        },
        VectorStyle::default(),
    );
    let source = s.project.art(frame.parse().unwrap()).unwrap().clone();
    let destination = s.project.art(other.parse().unwrap()).unwrap().clone();
    for _ in 0..512 {
        let mut src = source.clone();
        src.id = ArtId::new();
        layer.feature_overrides.set(
            FeatureScope::Frame(src.id),
            "1",
            Some(FeatureOverride {
                hidden: true,
                ..Default::default()
            }),
        );
        s.project.pages[0].items.push(src);
        let mut dst = destination.clone();
        dst.id = ArtId::new();
        s.project.pages[1].items.push(dst);
    }
    s.project.layers.push(layer);
    let report = s.page_dependencies(&page).unwrap();
    assert_eq!(report.replacements.len(), 512);
    assert_eq!(report.catalogs.len(), 1);
    assert_eq!(report.catalogs["frame"].len(), 513);
    assert!(
        report
            .replacements
            .values()
            .all(|entry| entry.catalog == "frame")
    );
}

#[test]
fn page_lifecycle_refuses_combining_active_and_held_edits_from_distinct_frames() {
    use carto_core::command::SetFrameScopes;
    use carto_core::feature_override::{
        FeatureOverrideConflict, FeatureOverrideConflictReason, FeatureScope,
    };
    use carto_core::{Crs, FeatureOverride, Layer, VectorSource, VectorStyle};
    let mut layer = Layer::vector(
        "Trails",
        VectorSource::Table {
            table: "trails".into(),
            geometry_column: "geometry".into(),
            crs: Crs::default(),
            derived: None,
        },
        VectorStyle::default(),
    );
    let source = ArtId::new();
    let destination = ArtId::new();
    layer.feature_overrides.set(
        FeatureScope::Frame(source),
        "17",
        Some(FeatureOverride {
            hidden: true,
            ..Default::default()
        }),
    );
    layer
        .feature_overrides
        .push_conflict(FeatureOverrideConflict {
            scope: FeatureScope::Frame(destination),
            key: "17".into(),
            reason: FeatureOverrideConflictReason::Orphaned,
            from_release: "v1".into(),
            feature_override: FeatureOverride::default(),
            kept: false,
        });
    let targets = [(source, Some(destination))].into_iter().collect();
    assert!(SetFrameScopes::prepare(&layer, &targets, false).is_err());
    layer.feature_overrides.conflicts[0].scope = FeatureScope::Frame(source);
    assert!(
        SetFrameScopes::prepare(&layer, &targets, false)
            .unwrap()
            .is_some()
    );
}
