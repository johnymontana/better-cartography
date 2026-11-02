use super::*;
use carto_core::Color;
use carto_core::art::PageSize;

use crate::{PageSpec, PathSpec, RectSpec};

/// An ellipse of radii 50 × 30 centred on (50, 30), as four cubic arcs.
pub(crate) const ELLIPSE: &str = "M 100 30 C 100 46.57 77.61 60 50 60 C 22.39 60 0 46.57 0 30 \
                                  C 0 13.43 22.39 0 50 0 C 77.61 0 100 13.43 100 30 Z";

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

/// A session with an A4 page holding a red and a blue rectangle side by
/// side over (100, 100)–(220, 180) and the ellipse at (110, 110), grouped
/// as “Group 1”: (session, page, group, [red, blue, ellipse]).
fn session() -> (Session, String, String, [String; 3]) {
    let mut s = Session::new("Clips");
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
    let mut rect = |x: f64, color: Color| {
        s.add_rect(
            &page,
            RectSpec {
                name: None,
                at_pt: [x, 100.0],
                size_pt: [60.0, 80.0],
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
    let red = rect(100.0, Color::rgb(0xcc, 0x33, 0x33));
    let blue = rect(160.0, Color::rgb(0x33, 0x66, 0x99));
    let ellipse = s
        .add_path(
            &page,
            PathSpec {
                name: Some("Ellipse".into()),
                subpaths: None,
                svg_d: Some(ELLIPSE.into()),
                at_pt: Some([110.0, 110.0]),
                fill_rule: None,
                fill: None,
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: Some(2.0),
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let group = s
        .art_group(&[red.clone(), blue.clone(), ellipse.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, page, group, [red, blue, ellipse])
}

#[test]
fn make_then_undo_then_release_restore_the_group() {
    let (mut s, page, g, [red, _, ellipse]) = session();
    let flat = content(&s);
    let revision = s.revision();
    // By defaults to the topmost child: the ellipse.
    let record = s.art_clip_make(&g, None).unwrap();
    assert_eq!(s.revision(), revision + 1, "one step");
    assert_eq!(s.undo_label(), Some("Clip “Group 1”"));
    assert_eq!(
        carto_core::art::mask::clip_of(&record.node).map(|id| id.to_string()),
        Some(ellipse.clone())
    );
    // The record's bounds are the ellipse's: (110, 110)–(210, 170).
    let b = record.bounds_pt;
    assert!(
        (b[0] - 110.0).abs() < 1e-9 && (b[3] - 170.0).abs() < 1e-9,
        "{b:?}"
    );
    let clipped = content(&s);
    // Again with the same clip: no step.
    s.art_clip_make(&g, Some(&ellipse)).unwrap();
    assert_eq!(s.revision(), revision + 1);
    // Undo restores the unclipped group exactly; redo the clip.
    s.undo().unwrap();
    assert_eq!(content(&s), flat);
    s.redo().unwrap();
    assert_eq!(content(&s), clipped);
    // Hits: inside the ellipse the group, outside nothing.
    assert_eq!(
        s.art_hit(&page, [130.0, 140.0], 0.0).unwrap().hits[0]
            .art_id
            .to_string(),
        g
    );
    assert!(
        s.art_hit(&page, [102.0, 102.0], 0.0)
            .unwrap()
            .hits
            .is_empty()
    );
    // Isolated: the red rectangle inside, the ellipse on its outline.
    let scoped = s
        .art_hit_scoped(&page, [130.0, 140.0], 0.0, Some(&g), false)
        .unwrap();
    assert_eq!(scoped.hits[0].art_id.to_string(), red);
    let outline = s
        .art_hit_scoped(&page, [110.0, 140.0], 1.0, Some(&g), false)
        .unwrap();
    assert_eq!(outline.hits[0].art_id.to_string(), ellipse);
    assert!(
        s.art_hit_scoped(&page, [102.0, 102.0], 0.0, Some(&g), false)
            .unwrap()
            .hits
            .is_empty()
    );
    // Release: the ellipse draws again; the tree is the unclipped one.
    let released = s.art_clip_release(&g).unwrap();
    assert_eq!(s.undo_label(), Some("Release clip of “Group 1”"));
    assert_eq!(carto_core::art::mask::clip_of(&released.node), None);
    assert_eq!(content(&s), flat);
    // Releasing again: no step.
    let revision = s.revision();
    s.art_clip_release(&g).unwrap();
    assert_eq!(s.revision(), revision);
    s.undo().unwrap();
    assert_eq!(content(&s), clipped);
}

#[test]
fn bad_input_and_locks_are_refused_without_a_change() {
    let (mut s, page, g, _) = session();
    let other = s
        .add_rect(
            &page,
            RectSpec {
                name: Some("Outside".into()),
                at_pt: [300.0, 300.0],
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
    let revision = s.revision();
    let (path, message) = path_of(s.art_clip_make(&g, Some(&other)));
    assert_eq!(path, "/by");
    assert!(message.contains("not directly in “Group 1”"), "{message}");
    // A group cannot be given as `by` either: not a direct leaf.
    let (path, _) = path_of(s.art_clip_make(&g, Some(&g)));
    assert_eq!(path, "/by");
    let (path, message) = path_of(s.art_clip_make(&other, None));
    assert_eq!(path, "/art_id");
    assert!(message.contains("not a group"), "{message}");
    assert!(matches!(
        s.art_clip_make(&g, Some("00000000-0000-0000-0000-000000000000")),
        Err(SessionError::ArtNotFound(_))
    ));
    assert_eq!(content(&s), before);
    assert_eq!(s.revision(), revision, "no refusal commits");
    // A group as the clip of an outer group is refused at /by.
    let outer = s.art_group(&[g.clone(), other.clone()], None).unwrap();
    let outer_id = outer.node.id.to_string();
    let (path, message) = path_of(s.art_clip_make(&outer_id, Some(&g)));
    assert_eq!(path, "/by");
    assert!(
        message.contains("only a closed parametric shape or a path clips"),
        "{message}"
    );
    s.undo().unwrap();
    assert_eq!(content(&s), before);
    // Locked: the group and what is in it refuse.
    s.set_art_locked(&g, true).unwrap();
    assert!(matches!(
        s.art_clip_make(&g, None),
        Err(SessionError::Locked(m)) if m.contains("“Group 1” is locked")
    ));
    s.set_art_locked(&g, false).unwrap();
    s.art_clip_make(&g, None).unwrap();
    s.set_art_locked(&g, true).unwrap();
    assert!(matches!(
        s.art_clip_release(&g),
        Err(SessionError::Locked(_))
    ));
    s.set_art_locked(&g, false).unwrap();
}

#[test]
fn the_clip_child_cannot_leave_its_group_until_released() {
    let (mut s, _, g, [red, _, ellipse]) = session();
    s.art_clip_make(&g, Some(&ellipse)).unwrap();
    let clipped = content(&s);
    let says = "“Ellipse” is the clipping path of “Group 1”; release the clip first";
    assert_eq!(
        path_of(s.remove_art(&[&ellipse])),
        ("/art_ids".to_string(), says.to_string())
    );
    assert_eq!(
        path_of(s.art_reparent(&ellipse, None, None)),
        ("/art_id".to_string(), says.to_string())
    );
    assert_eq!(
        path_of(s.art_group(&[red.clone(), ellipse.clone()], None)),
        ("/art_ids".to_string(), says.to_string())
    );
    assert_eq!(content(&s), clipped);
    // Restacking it among its siblings, and removing the whole group, are
    // fine.
    s.art_reparent(&ellipse, Some(&g), Some(0)).unwrap();
    s.undo().unwrap();
    assert_eq!(s.remove_art(&[&g, &ellipse]).unwrap(), 1);
    s.undo().unwrap();
    // Ungrouping keeps the ellipse, drawn again.
    let children = s.art_ungroup(&g).unwrap();
    assert_eq!(children.len(), 3);
    s.undo().unwrap();
    assert_eq!(content(&s), clipped);
    // Released, it can go.
    s.art_clip_release(&g).unwrap();
    assert_eq!(s.remove_art(&[&ellipse]).unwrap(), 1);
}
