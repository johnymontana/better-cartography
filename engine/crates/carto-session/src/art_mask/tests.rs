use super::*;
use carto_core::Color;
use carto_core::art::PageSize;
use carto_core::art::mask::mask_of;
use serde_json::json;

use crate::{FrameSpec, PageSpec, RectSpec, TextSpec};

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn path_of<T: std::fmt::Debug>(result: Result<T, SessionError>) -> (String, String) {
    match result {
        Err(SessionError::Validation(problems)) => {
            (problems[0].path.clone(), problems[0].message.clone())
        }
        other => panic!("{other:?}"),
    }
}

/// A session with an A4 page holding a red rectangle, a band of grey
/// (`Bands`) over it and the white text “MASK”, grouped as “Group 1”:
/// (session, page, group, [red, bands, text]).
fn session() -> (Session, String, String, [String; 3]) {
    let mut s = Session::new("Masks");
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
    let mut rect = |name: &str, color: Color| {
        s.add_rect(
            &page,
            RectSpec {
                name: Some(name.into()),
                at_pt: [100.0, 100.0],
                size_pt: [200.0, 100.0],
                corner_pt: None,
                fill: Some(color.into()),
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string()
    };
    let red = rect("Red", Color::rgb(0xcc, 0x33, 0x33));
    let bands = rect("Bands", Color::rgb(0x80, 0x80, 0x80));
    let text: TextSpec = serde_json::from_value(json!({
        "name": "Words",
        "at_pt": [110.0, 170.0],
        "content": "MASK",
        "font": {"family": "Helvetica", "size_pt": 48.0},
        "fill": "#ffffff"
    }))
    .unwrap();
    let text = s.add_text(&page, text).unwrap().node.id.to_string();
    let group = s
        .art_group(&[red.clone(), bands.clone(), text.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, page, group, [red, bands, text])
}

fn mask(record: &ArtRecord) -> Option<GroupMask> {
    mask_of(&record.node).copied()
}

#[test]
fn make_set_release_and_undo_restore_the_group() {
    let (mut s, _, g, [_, bands, text]) = session();
    let flat = content(&s);
    let revision = s.revision();
    // By defaults to the topmost child: the text.
    let record = s
        .art_mask_make(&g, None, MaskKind::Luminance, false, true)
        .unwrap();
    assert_eq!(s.revision(), revision + 1, "one step");
    assert_eq!(s.undo_label(), Some("Mask “Group 1”"));
    let made = mask(&record).unwrap();
    assert_eq!(made.by.to_string(), text);
    assert_eq!((made.kind, made.invert), (MaskKind::Luminance, false));
    let masked = content(&s);
    assert_eq!(
        masked["pages"][0]["items"][0]["kind"]["mask"],
        json!({"by": text, "kind": "luminance", "invert": false})
    );
    // The same mask again: no step.
    s.art_mask_make(&g, Some(&text), MaskKind::Luminance, false, true)
        .unwrap();
    assert_eq!(s.revision(), revision + 1);
    // Undo restores the unmasked group exactly; redo the mask.
    s.undo().unwrap();
    assert_eq!(content(&s), flat);
    s.redo().unwrap();
    assert_eq!(content(&s), masked);
    // Set: inverted, then alpha, each one step; unchanged, none.
    let inverted = s.art_mask_set(&g, None, Some(true), None).unwrap();
    assert_eq!(s.undo_label(), Some("Change mask of “Group 1”"));
    assert!(mask(&inverted).unwrap().invert);
    let alpha = s
        .art_mask_set(&g, Some(MaskKind::Alpha), None, None)
        .unwrap();
    assert_eq!(
        mask(&alpha).map(|m| (m.kind, m.invert)),
        Some((MaskKind::Alpha, true))
    );
    let revision = s.revision();
    s.art_mask_set(&g, Some(MaskKind::Alpha), Some(true), None)
        .unwrap();
    assert_eq!(s.revision(), revision);
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(content(&s), masked);
    // Masked by the grey band instead: one step.
    s.art_mask_make(&g, Some(&bands), MaskKind::Luminance, false, true)
        .unwrap();
    assert_eq!(s.undo_label(), Some("Change mask of “Group 1”"));
    // Release: the tree is the unmasked one; again, no step.
    let released = s.art_mask_release(&g).unwrap();
    assert_eq!(s.undo_label(), Some("Release mask of “Group 1”"));
    assert_eq!(mask(&released), None);
    assert_eq!(content(&s), flat);
    let revision = s.revision();
    s.art_mask_release(&g).unwrap();
    assert_eq!(s.revision(), revision);
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(content(&s), masked);
}

#[test]
fn cycles_bad_input_and_locks_are_refused_without_a_change() {
    let (mut s, page, g, [red, _, text]) = session();
    let outside = s
        .add_rect(
            &page,
            RectSpec {
                name: Some("Outside".into()),
                at_pt: [400.0, 400.0],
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
    let lum = MaskKind::Luminance;
    let before = content(&s);
    let revision = s.revision();
    let (path, message) = path_of(s.art_mask_make(&g, Some(&outside), lum, false, true));
    assert_eq!(path, "/by");
    assert!(message.contains("not directly in “Group 1”"), "{message}");
    // The group itself cannot mask itself: a cycle.
    let (path, _) = path_of(s.art_mask_make(&g, Some(&g), lum, false, true));
    assert_eq!(path, "/by");
    let (path, message) = path_of(s.art_mask_make(&outside, None, lum, false, true));
    assert_eq!(path, "/art_id");
    assert!(message.contains("not a group"), "{message}");
    let (path, message) = path_of(s.art_mask_set(&g, None, Some(true), None));
    assert_eq!(path, "/art_id");
    assert!(message.contains("has no mask"), "{message}");
    assert!(matches!(
        s.art_mask_make(
            &g,
            Some("00000000-0000-0000-0000-000000000000"),
            lum,
            false,
            true
        ),
        Err(SessionError::ArtNotFound(_))
    ));
    assert_eq!(content(&s), before);
    assert_eq!(s.revision(), revision, "no refusal commits");
    // An ancestor cannot mask a group inside it: also a cycle.
    let outer = s
        .art_group(&[g.clone(), outside.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    let grouped = content(&s);
    let (path, message) = path_of(s.art_mask_make(&g, Some(&outer), lum, false, true));
    assert_eq!(path, "/by");
    assert!(message.contains("not directly in “Group 1”"), "{message}");
    assert_eq!(content(&s), grouped, "the ancestor refusal changed nothing");
    // The inner group masks the outer one, which is fine.
    s.art_mask_make(&outer, Some(&g), lum, false, true).unwrap();
    s.undo().unwrap();
    assert_eq!(content(&s), grouped);
    s.undo().unwrap();
    // A map frame cannot mask.
    let frame: FrameSpec =
        serde_json::from_value(json!({"at_pt": [300.0, 300.0], "size_pt": [50.0, 50.0]})).unwrap();
    let frame = s.add_frame(&page, frame).unwrap().node.id.to_string();
    let framed = s
        .art_group(&[outside.clone(), frame.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    let (path, message) = path_of(s.art_mask_make(&framed, Some(&frame), lum, false, true));
    assert_eq!(path, "/by");
    assert!(message.contains("a map frame cannot mask"), "{message}");
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    // The clip child cannot mask, nor the mask child clip.
    s.art_clip_make(&g, Some(&red)).unwrap();
    let (path, message) = path_of(s.art_mask_make(&g, Some(&red), lum, false, true));
    assert_eq!(path, "/by");
    assert!(message.contains("clips “Group 1”"), "{message}");
    s.undo().unwrap();
    s.art_mask_make(&g, Some(&red), lum, false, true).unwrap();
    let (path, message) = path_of(s.art_clip_make(&g, Some(&red)));
    assert_eq!(path, "/by");
    assert!(
        message.contains("“Red” is the mask of “Group 1”; release the mask first"),
        "{message}"
    );
    // Locked: the group and what is in it refuse.
    s.set_art_locked(&g, true).unwrap();
    for refused in [
        s.art_mask_make(&g, Some(&text), lum, false, true),
        s.art_mask_set(&g, None, Some(true), None),
        s.art_mask_release(&g),
    ] {
        assert!(
            matches!(&refused, Err(SessionError::Locked(m)) if m.contains("“Group 1” is locked")),
            "{refused:?}"
        );
    }
    s.set_art_locked(&g, false).unwrap();
}

#[test]
fn the_mask_child_cannot_leave_its_group_until_released() {
    let (mut s, _, g, [red, _, text]) = session();
    s.art_mask_make(&g, Some(&text), MaskKind::Luminance, true, true)
        .unwrap();
    let masked = content(&s);
    let says = "“Words” is the mask of “Group 1”; release the mask first";
    assert_eq!(
        path_of(s.remove_art(&[&text])),
        ("/art_ids".to_string(), says.to_string())
    );
    assert_eq!(
        path_of(s.art_reparent(&text, None, None)),
        ("/art_id".to_string(), says.to_string())
    );
    assert_eq!(
        path_of(s.art_group(&[red.clone(), text.clone()], None)),
        ("/art_ids".to_string(), says.to_string())
    );
    assert_eq!(content(&s), masked);
    // Editing it is fine: it stays the mask.
    s.art_reparent(&text, Some(&g), Some(0)).unwrap();
    s.undo().unwrap();
    // Removing the whole group, and ungrouping, are fine.
    assert_eq!(s.remove_art(&[&g, &text]).unwrap(), 1);
    s.undo().unwrap();
    assert_eq!(s.art_ungroup(&g).unwrap().len(), 3);
    s.undo().unwrap();
    assert_eq!(content(&s), masked);
    // Released, it can go.
    s.art_mask_release(&g).unwrap();
    assert_eq!(s.remove_art(&[&text]).unwrap(), 1);
}

#[test]
fn clip_and_mask_layers_share_the_depth_bound() {
    let (mut s, page, g, [red, bands, _]) = session();
    s.art_clip_make(&g, Some(&red)).unwrap();
    s.art_mask_make(&g, Some(&bands), MaskKind::Luminance, false, true)
        .unwrap();
    // Two layers here; fifteen more groups around it, each masked by a
    // rectangle beside it, reach 16 + 1 = 17.
    let mut inner = g.clone();
    let mut refused = None;
    for i in 0..15 {
        let by = s
            .add_rect(
                &page,
                RectSpec {
                    name: Some(format!("By {i}")),
                    at_pt: [10.0, 10.0],
                    size_pt: [5.0, 5.0],
                    corner_pt: None,
                    fill: Some(Color::WHITE.into()),
                    stroke: None,
                    stroke_width_pt: None,
                    index: None,
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        let outer = s
            .art_group(&[inner.clone(), by.clone()], None)
            .unwrap()
            .node
            .id
            .to_string();
        match s.art_mask_make(&outer, Some(&by), MaskKind::Luminance, false, true) {
            Ok(_) => inner = outer,
            Err(e) => {
                refused = Some((i, e));
                break;
            }
        }
    }
    let (i, error) = refused.expect("the depth bound refuses");
    assert_eq!(i, 14, "two layers, then fourteen masked groups: 16");
    let (path, message) = path_of::<()>(Err(error));
    assert_eq!(path, "/art_id");
    assert!(message.contains("would nest 17 deep"), "{message}");
}

#[test]
fn an_unclipped_luminance_mask_round_trips_and_an_alpha_mask_always_clips() {
    let (mut s, _, g, [_, bands, _]) = session();
    let flat = content(&s);
    let lum = MaskKind::Luminance;
    // An alpha mask that does not clip is refused at /clip, unchanged.
    let revision = s.revision();
    let (path, message) = path_of(s.art_mask_make(&g, Some(&bands), MaskKind::Alpha, false, false));
    assert_eq!(path, "/clip");
    assert!(message.contains("always clips"), "{message}");
    assert_eq!((s.revision(), content(&s)), (revision, flat.clone()));
    // A luminance mask that does not clip writes `"clip": false`.
    s.art_mask_make(&g, Some(&bands), lum, false, false)
        .unwrap();
    let unclipped = content(&s);
    assert_eq!(
        unclipped["pages"][0]["items"][0]["kind"]["mask"],
        json!({"by": bands, "kind": "luminance", "invert": false, "clip": false})
    );
    // Turning it into an alpha mask is refused while it does not clip.
    let (path, _) = path_of(s.art_mask_set(&g, Some(MaskKind::Alpha), None, None));
    assert_eq!(path, "/clip");
    assert_eq!(content(&s), unclipped);
    // Clipping again drops the key; one step, undone exactly.
    s.art_mask_set(&g, None, None, Some(true)).unwrap();
    assert_eq!(
        content(&s)["pages"][0]["items"][0]["kind"]["mask"],
        json!({"by": bands, "kind": "luminance", "invert": false})
    );
    s.undo().unwrap();
    assert_eq!(content(&s), unclipped);
    s.art_mask_release(&g).unwrap();
    assert_eq!(content(&s), flat);
}
