use super::*;
use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{PageSpec, RectSpec};
use carto_core::Color;
use carto_core::art::symbols::InstanceOverrides;
use serde_json::json;

fn fixture() -> (Session, ArtId, PageId) {
    let mut s = Session::new("Cabin");
    let add = |s: &mut Session| {
        s.add_page(PageSpec {
            name: None,
            size_pt: [120., 150.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
    };
    let from = add(&mut s);
    let to = add(&mut s);
    let item = s
        .add_rect(
            &from.to_string(),
            RectSpec {
                name: Some("Hut".into()),
                at_pt: [20., 25.],
                size_pt: [40., 30.],
                corner_pt: None,
                fill: Some(Color::BLACK.into()),
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap();
    s.take_change_events();
    (s, item.node.id, to)
}

#[test]
fn library_adapters_match_native_edits_and_undo() {
    let (mut s, item, _) = fixture();
    let list = result_json(&s.art_library_list()).unwrap();
    assert_inspect_matches(&mut s, "art.library.list", json!({}), list);
    let create = LibraryEdit::NewSymbol {
        name: "Cabin".into(),
        art_ids: vec![item],
    };
    let args = json!({"edit":create});
    let preview = result_json(&s.art_library_preview(create.clone()).unwrap()).unwrap();
    assert_inspect_matches(&mut s, "art.library.preview", args.clone(), preview);
    assert_reads_every_argument(&mut s, "art.library.preview", args.clone());
    let original = s.project.pages.clone();
    let rev = s.revision();
    let result = invoke_approved(
        &mut s,
        InvokeRequest::new("art.library.apply", args.clone()),
    );
    let Outcome::Success { result, .. } = result else {
        panic!("{}", result.to_json())
    };
    let id = s.project.symbols[0].id;
    assert_eq!(result["definition"], id.to_string());
    assert_eq!(s.revision(), rev + 1);
    assert_eq!(
        s.art_library_list().symbols[0].users,
        vec![s.project.pages[0].items[0].id]
    );
    let from_adapter = s.project.symbols[0].items.clone();
    s.undo().unwrap();
    assert_eq!(s.project.pages, original);
    let direct = s.art_library_apply(create).unwrap();
    assert_eq!(s.project.symbols[0].items, from_adapter);
    assert_eq!(direct.selection[0], s.project.pages[0].items[0].id);
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.library.apply", args);
}

#[test]
fn library_instance_rendering_follows_definition_and_overrides() {
    use carto_render::page::{PageCompileOptions, compile_page};
    let render = |s: &Session, page: usize| {
        let dl = compile_page(
            &s.project,
            None,
            s.project.pages[page].id,
            &PageCompileOptions::default(),
        )
        .unwrap();
        carto_render::raster::render_png(&dl, 120, 150, None).unwrap()
    };
    let (mut s, item, to) = fixture();
    let before = render(&s, 0);
    let made = s
        .art_library_apply(LibraryEdit::NewSymbol {
            name: "Cabin".into(),
            art_ids: vec![item],
        })
        .unwrap();
    let id = made.definition.unwrap();
    let second = s
        .art_library_apply(LibraryEdit::Place {
            id,
            page_id: to,
            at_pt: [20., 25.],
        })
        .unwrap()
        .selection[0];
    assert_eq!(before, render(&s, 0));
    assert_eq!(before, render(&s, 1));
    let change = LibraryEdit::SetFill {
        id,
        fill: Color::rgb(192, 48, 24),
    };
    assert_eq!(
        s.art_library_preview(change.clone())
            .unwrap()
            .affected_pages
            .len(),
        2
    );
    s.art_library_apply(change).unwrap();
    let red = render(&s, 0);
    assert_ne!(before, red);
    assert_eq!(red, render(&s, 1));
    s.art_library_apply(LibraryEdit::Override {
        art_id: second,
        overrides: InstanceOverrides {
            fill: Some(Color::BLACK),
        },
    })
    .unwrap();
    assert_eq!(before, render(&s, 1));
    s.undo().unwrap();
    assert_eq!(red, render(&s, 1));
    s.redo().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cabins.bcarto");
    s.save_package(&file).unwrap();
    let reopened = Session::open_package(&file).unwrap();
    assert_eq!(reopened.project.symbols, s.project.symbols);
    assert_eq!(reopened.project.pages, s.project.pages);
    assert_eq!(red, render(&reopened, 0));
    assert_eq!(before, render(&reopened, 1));
}
