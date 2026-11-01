//! Conformance for the `art.image.*` adapters (#874): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares, and refuses a file that is not
//! a placeable image, a crop outside the pixels and a node of another kind
//! at the argument that holds them without a change.
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use carto_core::art::PageSize;
use carto_data::placed_image::test_images::{quadrants, sixteen_bit_tiff};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, ImagePatch, ImageSpec, PageSpec, Session};

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// [`state`] with page and artwork ids renumbered in order, for adds.
fn state_renumbered(s: &Session) -> Value {
    let mut v = state(s);
    let mut n = 0;
    for page in v["pages"].as_array_mut().unwrap() {
        page["id"] = json!(n);
        n += 1;
        for item in page["items"].as_array_mut().unwrap() {
            item["id"] = json!(n);
            n += 1;
        }
    }
    v
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// A temporary directory holding `q.png`, an 8 × 4 quadrant image, and a
/// session with one A4 page: (dir, image path, session, page).
fn session() -> (tempfile::TempDir, PathBuf, Session, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("q.png");
    std::fs::write(&path, quadrants("PNG", 8, 4, &[])).unwrap();
    let mut s = Session::new("Images");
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
    s.take_change_events();
    (dir, path, s, page)
}

fn spec(path: &Path) -> ImageSpec {
    ImageSpec {
        path: path.to_string_lossy().into_owned(),
        name: Some("Inset photo".into()),
        at_pt: Some([40.0, 300.0]),
        width_pt: Some(160.0),
        height_pt: Some(80.0),
        crop_px: Some([0.0, 0.0, 8.0, 4.0]),
        fill: Some(Color::WHITE.into()),
        stroke: Some(Color::BLACK.into()),
        stroke_width_pt: Some(0.5),
        index: Some(0),
    }
}

fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    direct: &dyn Fn(&mut Session),
    state: fn(&Session) -> Value,
) {
    let before = state(s);
    direct(s);
    let after = state(s);
    assert_ne!(
        after, before,
        "{operation}: the direct call changed nothing"
    );
    let label = s.undo_label().unwrap().to_string();
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}");
    let revision = s.revision();
    successful(invoke_approved(s, InvokeRequest::new(operation, args)));
    assert_eq!(s.revision(), revision + 1, "{operation}: one commit");
    assert_eq!(s.undo_label(), Some(label.as_str()), "{operation}");
    assert_eq!(
        state(s),
        after,
        "{operation}: invoke and the direct call differ"
    );
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}: one undo step");
    s.redo().unwrap();
    assert_eq!(state(s), after, "{operation}");
}

#[test]
fn art_image_adapters_match_session_and_one_history_step() {
    // An image with every optional argument.
    let (_dir, path, mut s, page) = session();
    let args = json!({"page_id": page, "path": path, "at_pt": [40.0, 300.0],
        "width_pt": 160.0, "height_pt": 80.0, "crop_px": [0, 0, 8, 4], "name": "Inset photo",
        "fill": "#ffffff", "stroke": "#000000", "stroke_width_pt": 0.5, "index": 0});
    let p = path.clone();
    let add = move |s: &mut Session| {
        let page = s.page_list()[0].id.to_string();
        s.add_image(&page, spec(&p)).unwrap();
    };
    assert_edit_matches(
        &mut s,
        "art.image.add",
        args.clone(),
        &add,
        state_renumbered,
    );
    assert_eq!(s.undo_label(), Some("Add image “Inset photo”"));
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.image.add", args.clone()),
    ));
    let made = s.art_list(None).unwrap()[0].clone();
    assert_eq!(
        result,
        result_json(&made).unwrap(),
        "the result is the record"
    );
    assert_eq!(result["node"]["kind"]["type"], "image");
    assert_eq!(result["node"]["kind"]["asset"], "q.png");
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.image.add", args);
    assert_eq!(s.art_list(None).unwrap().len(), 1, "the read placed one");
    assert_eq!(s.list_assets().len(), 1, "the same bytes, one asset");

    // Reading an image matches image_get; art.node.get reports the node.
    let art = s.art_list(None).unwrap()[0].node.id.to_string();
    let direct = result_json(&s.image_get(&art).unwrap()).unwrap();
    assert_eq!(direct["image"]["px"], json!([8, 4]));
    assert_eq!(direct["image"]["effective_ppi"], json!([3.6, 3.6]));
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "art.image.get",
        json!({"art_id": art}),
        direct.clone(),
    );
    assert_reads_every_argument(&mut s, "art.image.get", json!({"art_id": art}));
    let node = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.node.get", json!({"art_id": art})),
    ));
    assert_eq!(node["node"], direct["node"]);

    // Cropping, one step; the same again is unchanged.
    let args = json!({"art_id": art, "crop_px": [2, 1, 4, 2], "keep_scale": false});
    let target = art.clone();
    let crop = move |s: &mut Session| {
        assert!(
            s.set_image_crop(
                &target,
                ImagePatch {
                    crop_px: [2.0, 1.0, 4.0, 2.0],
                    keep_scale: false,
                },
            )
            .unwrap()
        );
    };
    assert_edit_matches(&mut s, "art.image.set", args.clone(), &crop, state);
    let revision = s.revision();
    assert_eq!(
        invoke_approved(&mut s, InvokeRequest::new("art.image.set", args.clone())),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "art.image.set", args);
    assert_eq!(s.revision(), revision);
    // keep_scale defaults to true: the box follows the crop.
    successful(invoke_approved(
        &mut s,
        InvokeRequest::new(
            "art.image.set",
            json!({"art_id": art, "crop_px": [0, 0, 2, 2]}),
        ),
    ));
    let r = s.image_get(&art).unwrap();
    assert_eq!(r.image.size_pt, [80.0, 80.0]);
}

#[test]
fn art_image_rows_refuse_bad_files_and_crops_without_a_change() {
    let (dir, path, mut s, page) = session();
    let art = s.add_image(&page, spec(&path)).unwrap().node.id.to_string();
    let rect = s
        .add_rect(
            &page,
            crate::RectSpec {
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
    let text = dir.path().join("notes.png");
    std::fs::write(&text, b"plain text").unwrap();
    let deep = dir.path().join("deep.tif");
    std::fs::write(&deep, sixteen_bit_tiff()).unwrap();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    let assets = s.list_assets().len();
    for (operation, args, path, code) in [
        (
            "art.image.add",
            json!({"page_id": page, "path": text}),
            "/path",
            "unsupported",
        ),
        (
            "art.image.add",
            json!({"page_id": page, "path": deep}),
            "/path",
            "unsupported",
        ),
        (
            "art.image.add",
            json!({"page_id": page, "path": path, "width_pt": 0}),
            "/width_pt",
            "range",
        ),
        (
            "art.image.add",
            json!({"page_id": page, "path": path, "crop_px": [0, 0, 9, 4]}),
            "/crop_px",
            "range",
        ),
        (
            "art.image.add",
            json!({"page_id": missing, "path": path}),
            "/page_id",
            "missing_target",
        ),
        ("art.image.get", json!({"art_id": rect}), "/art_id", "type"),
        (
            "art.image.set",
            json!({"art_id": rect, "crop_px": [0, 0, 1, 1]}),
            "/art_id",
            "type",
        ),
        (
            "art.image.set",
            json!({"art_id": art, "crop_px": [4, 0, 5, 4]}),
            "/crop_px",
            "range",
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args.clone()));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{operation} {args}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            (path, code),
            "{operation} {args}: {}",
            errors[0].message
        );
    }
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);
    assert_eq!(s.list_assets().len(), assets, "no asset was added");
    // A locked image is denied for `unlocked`.
    s.set_art_locked(&art, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new(
                "art.image.set",
                json!({"art_id": art, "crop_px": [0, 0, 1, 1]})
            )
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "art.image.set".into(),
        }
    );
}
