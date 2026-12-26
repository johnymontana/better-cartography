use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{PageSpec, RectSpec, Session};
use carto_core::Color;
use serde_json::json;

fn fixture() -> (Session, String, String, Vec<String>) {
    let mut s = Session::new("Clipboard");
    let page = |s: &mut Session| {
        s.add_page(PageSpec {
            name: None,
            size_pt: [300., 400.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string()
    };
    let from = page(&mut s);
    let to = page(&mut s);
    let ids = [10., 50., 200.]
        .into_iter()
        .map(|x| {
            s.add_rect(
                &from,
                RectSpec {
                    name: None,
                    at_pt: [x, 20.],
                    size_pt: [30., 15.],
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
            .to_string()
        })
        .collect();
    s.take_change_events();
    (s, from, to, ids)
}

#[test]
fn clipboard_formats_cut_and_paste_preserve_the_document() {
    let (mut s, _, to, ids) = fixture();
    let group = s.art_group(&ids[..2], Some("Pair")).unwrap().node;
    let selected = [group.id.to_string()];
    let original = s.project.pages.clone();
    let item = s.art_clipboard_render(&selected, true).unwrap();
    // The third rectangle and the rest of the page do not enter either image.
    let svg = String::from_utf8(item.svg).unwrap();
    assert!(
        svg.contains("<svg") && svg.contains("70pt") && svg.contains("15pt"),
        "{svg}"
    );
    assert!(item.png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(&item.png[16..24], &[0, 0, 0, 70, 0, 0, 0, 15]);
    assert_eq!(s.project.pages, original);
    assert_eq!(s.art_clipboard_cut(&item.payload).unwrap(), 1);
    assert!(s.project.art(group.id).is_none());
    let cut = s.project.pages.clone();
    let result = s.art_clipboard_paste(&to, &item.payload, true).unwrap();
    assert_eq!(result.len(), 1);
    assert_ne!(result[0], group.id);
    let placed = s.project.art(result[0]).unwrap();
    assert_eq!(placed.transform, group.transform);
    assert_eq!(placed.page_bounds(), group.page_bounds());
    let pasted = s.project.pages.clone();
    s.undo().unwrap();
    assert_eq!(s.project.pages, cut);
    s.undo().unwrap();
    assert_eq!(s.project.pages, original);
    s.redo().unwrap();
    s.redo().unwrap();
    assert_eq!(s.project.pages, pasted);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("copy.bcarto");
    s.save_package(&package).unwrap();
    assert_eq!(
        Session::open_package(&package).unwrap().project.pages,
        pasted
    );
}

#[test]
fn clipboard_rejects_stale_locked_foreign_and_damaged_input() {
    let (mut s, _, to, ids) = fixture();
    let item = s.art_clipboard_render(&ids, true).unwrap();
    s.set_art_locked(&ids[0], true).unwrap();
    let before = s.project_json().unwrap();
    assert!(s.art_clipboard_render(&ids, true).is_err());
    assert!(s.art_clipboard_cut(&item.payload).is_err());
    assert!(
        s.art_clipboard_paste(&to, &item.payload.replace("Rectangle", "Altered"), false)
            .is_err()
    );
    assert!(s.art_clipboard_paste(&to, "{}", false).is_err());
    assert!(
        s.art_clipboard_paste(&to, &"a".repeat(super::MAX_BYTES + 1), false)
            .is_err()
    );
    assert_eq!(s.project_json().unwrap(), before);
    let (mut other, _, page, _) = fixture();
    let before = other.project_json().unwrap();
    assert!(
        other
            .art_clipboard_paste(&page, &item.payload, true)
            .is_err()
    );
    assert_eq!(other.project_json().unwrap(), before);
}

#[test]
fn clipboard_rejects_an_unsaveable_paste_without_discarding_redo() {
    use carto_core::art::{Appearance, ArtKind, ArtNode, Paint};
    use carto_core::command::AddArt;

    // This group fits on the clipboard and its source page fits in a
    // package. Two copies exceed the limit for the pretty project JSON.
    let (mut s, _, to, ids) = fixture();
    let children = (0..25_000)
        .map(|_| {
            let mut rect = ArtNode::new(
                "Card",
                ArtKind::Rect {
                    w: 30.,
                    h: 15.,
                    corner: 0.,
                },
            );
            rect.appearance = Appearance::fill(Paint::solid(Color::BLACK));
            rect
        })
        .collect();
    let node = ArtNode::new(
        "Group",
        ArtKind::Group {
            children,
            clip: None,
            mask: None,
        },
    );
    let id = node.id.to_string();
    s.execute_art_command(Box::new(AddArt {
        page: s.project.pages[0].id,
        node,
        index: None,
    }))
    .unwrap();
    s.set_art_locked(&ids[0], true).unwrap();
    s.undo().unwrap();
    s.take_change_events();
    let before = s.project.clone();
    let undo = s.undo_label().map(str::to_owned);
    let redo = s.redo_label().map(str::to_owned);
    assert!(crate::package_io::fits_after_import(before.clone()).unwrap());
    let payload = serde_json::to_string(&s.art_clipboard_copy(&[id]).unwrap()).unwrap();
    assert!(payload.len() < super::MAX_BYTES);
    let error = s.art_clipboard_paste(&to, &payload, true).unwrap_err();
    assert!(error.to_string().contains("32 MiB"), "{error}");
    assert_eq!(s.project, before);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert_eq!(s.redo_label(), redo.as_deref());
    assert!(s.take_change_events().is_empty());
    s.redo().unwrap();
    assert!(s.art_get(&ids[0]).unwrap().node.locked);
}

#[test]
fn clipboard_adapters_copy_and_paste_an_editable_selection() {
    let (mut s, _, to, ids) = fixture();
    let direct = result_json(&s.art_clipboard_copy(&ids).unwrap()).unwrap();
    let args = json!({"art_ids": ids});
    assert_inspect_matches(&mut s, "art.clipboard.get", args.clone(), direct.clone());
    assert_reads_every_argument(&mut s, "art.clipboard.get", args);
    let args = json!({"page_id": to, "payload": direct, "in_place": true});
    let before = s.project.pages.clone();
    let revision = s.revision();
    let result = invoke_approved(
        &mut s,
        InvokeRequest::new("art.clipboard.apply", args.clone()),
    );
    let Outcome::Success { result, .. } = result else {
        panic!("{}", result.to_json())
    };
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(result.as_array().unwrap().len(), ids.len());
    for (i, pasted) in s.project.pages[1].items.iter().enumerate() {
        assert_eq!(pasted.transform, before[0].items[i].transform);
        assert_eq!(result[i], pasted.id.to_string());
    }
    s.undo().unwrap();
    assert_eq!(s.project.pages, before);
    assert_reads_every_argument(&mut s, "art.clipboard.apply", args);
}
