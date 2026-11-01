//! Conformance for the `art.svg.*` adapters (#907): each row's path through
//! `invoke` does what the direct `Session` call does (the import as one
//! undo step), reads every argument it declares, and refuses a file that
//! is malformed, too big or not an SVG, and a missing page, at the
//! argument that holds them without a change.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use carto_core::art::PageSize;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{PageSpec, Session, SvgImportSpec};

const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32">
  <g id="pair" transform="translate(4 4)">
    <rect width="24" height="24" fill="#cc3333"/>
    <circle cx="44" cy="12" r="12" fill="#336699" stroke="#000" stroke-width="2"/>
  </g>
  <filter id="soft"><feGaussianBlur stdDeviation="1"/></filter>
  <path d="M 0 26 L 64 26 L 32 32 Z" stroke="#000" filter="url(#soft)"/>
</svg>"##;

/// The content of `project.json` with every UUID (pages, nodes, slots)
/// renumbered by first appearance, so two imports of one file compare
/// equal.
fn state(s: &Session) -> Value {
    fn renumber(v: &mut Value, seen: &mut HashMap<String, usize>) {
        match v {
            Value::String(text) if uuid::Uuid::parse_str(text).is_ok() => {
                let n = seen.len();
                *v = json!(*seen.entry(text.clone()).or_insert(n));
            }
            Value::Array(items) => items.iter_mut().for_each(|i| renumber(i, seen)),
            Value::Object(map) => map.values_mut().for_each(|i| renumber(i, seen)),
            _ => {}
        }
    }
    let mut v = crate::revision::content_json(&s.project_json().unwrap());
    renumber(&mut v, &mut HashMap::new());
    v
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// A temporary directory holding `icon.svg` and a session with one A4
/// page: (dir, file, session, page).
fn session() -> (tempfile::TempDir, PathBuf, Session, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("icon.svg");
    std::fs::write(&path, ICON).unwrap();
    let mut s = Session::new("SVG");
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

fn spec(path: &Path) -> SvgImportSpec {
    SvgImportSpec {
        path: path.to_string_lossy().into_owned(),
        at_pt: Some([40.0, 300.0]),
        name: Some("Badge".into()),
        index: Some(0),
    }
}

#[test]
fn art_svg_adapters_match_session_and_one_history_step() {
    let (_dir, path, mut s, page) = session();
    // The preview is the session's report and changes nothing.
    let direct = result_json(&s.svg_import_preview(path.to_str().unwrap()).unwrap()).unwrap();
    assert_eq!(direct["art_nodes"], json!(5));
    assert_eq!(direct["unsupported"][0]["code"], "filter");
    let args = json!({"path": path});
    assert_inspect_matches(&mut s, "art.svg.preview", args.clone(), direct.clone());
    assert_reads_every_argument(&mut s, "art.svg.preview", args);
    assert!(s.art_list(None).unwrap().is_empty());

    // The import with every argument: the direct call, then the same
    // through invoke, each one commit and one undo step.
    let before = state(&s);
    let direct = s.import_svg(&page, spec(&path)).unwrap();
    let after = state(&s);
    assert_ne!(after, before);
    let label = s.undo_label().unwrap().to_string();
    assert_eq!(label, "Add group “Badge”");
    s.undo().unwrap();
    assert_eq!(state(&s), before);
    let args = json!({"page_id": page, "path": path, "at_pt": [40.0, 300.0],
        "name": "Badge", "index": 0});
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.svg.import", args.clone()),
    ));
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert_eq!(s.undo_label(), Some(label.as_str()));
    assert_eq!(state(&s), after, "invoke and the direct call differ");
    let made = s.art_list(None).unwrap()[0].node.id.to_string();
    assert_eq!(result["art_id"], json!(made));
    assert_eq!(result["page_id"], json!(page));
    assert_eq!(result["report"], result_json(&direct.report).unwrap());
    s.undo().unwrap();
    assert_eq!(state(&s), before, "one undo step");
    s.redo().unwrap();
    assert_eq!(state(&s), after);
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "art.svg.import", args);
    assert_eq!(s.art_list(None).unwrap().len(), 5, "the read imported once");
}

#[test]
fn art_svg_rows_refuse_bad_files_without_a_change() {
    let (dir, path, mut s, page) = session();
    s.import_svg(&page, spec(&path)).unwrap();
    let malformed = dir.path().join("broken.svg");
    std::fs::write(
        &malformed,
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><g></svg>",
    )
    .unwrap();
    let html = dir.path().join("page.svg");
    std::fs::write(&html, "<html/>").unwrap();
    let big = dir.path().join("big.svg");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(crate::MAX_SVG_BYTES as u64 + 1)
        .unwrap();
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, at, code) in [
        (
            "art.svg.preview",
            json!({"path": malformed}),
            "/path",
            "format",
        ),
        ("art.svg.preview", json!({"path": big}), "/path", "range"),
        (
            "art.svg.import",
            json!({"page_id": page, "path": malformed}),
            "/path",
            "format",
        ),
        (
            "art.svg.import",
            json!({"page_id": page, "path": html}),
            "/path",
            "format",
        ),
        (
            "art.svg.import",
            json!({"page_id": page, "path": big}),
            "/path",
            "range",
        ),
        (
            "art.svg.import",
            json!({"page_id": missing, "path": path}),
            "/page_id",
            "missing_target",
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args.clone()));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{operation} {args}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            (at, code),
            "{operation} {args}: {}",
            errors[0].message
        );
    }
    // A remote location is not a local path: refused before any handler.
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new(
            "art.svg.import",
            json!({"page_id": page, "path": "https://example.com/icon.svg"}),
        ),
    );
    assert!(
        matches!(outcome, Outcome::ValidationError { .. }),
        "{}",
        outcome.to_json()
    );
    assert_eq!(state(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);
}
