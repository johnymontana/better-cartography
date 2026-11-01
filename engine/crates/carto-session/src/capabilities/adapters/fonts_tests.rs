//! Conformance for the font rows (#862): `art.font_report.get` returns
//! what `Session::font_report` does within the agent's result limit;
//! `art.text.set_family` previews as a success at the same revision and
//! applies as one undo step; `art.text_outline.add` is one undo step; each
//! reads every argument it declares and refuses bad requests at the
//! argument that holds them without a change.
use serde_json::{Value, json};

use carto_core::art::{FontSpec, PageSize};

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{FontReplaceSpec, PageSpec, Session, TextSpec};

/// The agent delivers a result of at most 8192 bytes.
const AGENT_RESULT_LIMIT: usize = 8192;

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// A session with one A4 page holding a title in a family no Mac has and
/// a line in Helvetica: (session, page, title, line).
fn session() -> (Session, String, String, String) {
    let mut s = Session::new("Fonts");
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
    let mut add = |name: &str, family: &str, y: f64| {
        s.add_text(
            &page,
            TextSpec {
                name: Some(name.into()),
                at_pt: [85.0, y],
                content: "Larkspur Range".into(),
                font: FontSpec::new(family, 36.0),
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
        .to_string()
    };
    let title = add("Title", "Aventa Next", 71.0);
    let line = add("Line", "Helvetica", 171.0);
    s.take_change_events();
    (s, page, title, line)
}

#[test]
fn font_rows_match_session_and_one_history_step() {
    // The report matches the session's, within the agent's result limit.
    let (mut s, page, title, _) = session();
    let direct = result_json(&s.font_report()).unwrap();
    assert_eq!(direct["fonts"][0]["requested"]["family"], "Aventa Next");
    assert_eq!(direct["fonts"][0]["status"], "substituted");
    assert_eq!(direct["fonts"][0]["objects"][0], title.as_str());
    assert!(serde_json::to_vec(&direct).unwrap().len() < AGENT_RESULT_LIMIT);
    assert_inspect_matches(&mut s, "art.font_report.get", json!({}), direct);
    assert_reads_every_argument(&mut s, "art.font_report.get", json!({}));

    // A preview is a success at the same revision and changes nothing.
    let before = state(&s);
    let revision = s.revision();
    let args = json!({"from_family": "Aventa Next", "to_family": "Helvetica",
        "page_id": page, "preview": true});
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new("art.text.set_family", args.clone()),
    );
    let Outcome::Success {
        revision: reported,
        result,
        ..
    } = outcome
    else {
        panic!("{}", outcome.to_json());
    };
    assert_eq!((reported, s.revision()), (revision, revision));
    assert_eq!(state(&s), before);
    let direct = s.replace_font(&spec(&page)).unwrap();
    assert_eq!(result, result_json(&direct).unwrap());
    assert_eq!(result["texts"][0]["art_id"], title.as_str());
    assert_reads_every_argument(&mut s, "art.text.set_family", args.clone());
    assert_eq!(s.revision(), revision);

    // Applying is one commit, the same as the direct call, and one undo
    // step.
    s.replace_font(&FontReplaceSpec {
        preview: false,
        ..spec(&page)
    })
    .unwrap();
    let after = state(&s);
    let label = s.undo_label().unwrap().to_string();
    s.undo().unwrap();
    assert_eq!(state(&s), before);
    let mut apply = args.clone();
    apply["preview"] = json!(false);
    let revision = s.revision();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.text.set_family", apply.clone()),
    ));
    assert_eq!(result["committed"], true);
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert_eq!(s.undo_label(), Some(label.as_str()));
    assert_eq!(state(&s), after);
    s.undo().unwrap();
    assert_eq!(state(&s), before, "one undo step");
    // Nothing in the family: unchanged.
    s.redo().unwrap();
    let revision = s.revision();
    assert_eq!(
        invoke_approved(&mut s, InvokeRequest::new("art.text.set_family", apply)),
        Outcome::Unchanged { revision }
    );

    // Outlining is one commit and one undo step, as the direct call.
    let (mut s, _, _, line) = session();
    let before = state(&s);
    let direct = s.outline_text(&[line.as_str()]).unwrap();
    let mut after = state(&s);
    s.undo().unwrap();
    assert_eq!(state(&s), before);
    let revision = s.revision();
    let args = json!({"art_ids": [line]});
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.text_outline.add", args.clone()),
    ));
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert_eq!(s.undo_label(), Some("Outline text"));
    // The outline's id is new each time; the rest is the same.
    let outline = result["outlined"][0]["outline_id"].clone();
    assert_ne!(outline, json!(direct.outlined[0].outline_id));
    after["pages"][0]["items"][2]["id"] = outline;
    assert_eq!(state(&s), after);
    assert!(serde_json::to_vec(&result).unwrap().len() < AGENT_RESULT_LIMIT);
    s.undo().unwrap();
    assert_eq!(state(&s), before, "one undo step");
    assert_reads_every_argument(&mut s, "art.text_outline.add", args);
}

/// The preview of "Aventa Next" set in Helvetica on `page`.
fn spec(page: &str) -> FontReplaceSpec {
    FontReplaceSpec {
        from_family: "Aventa Next".into(),
        to_family: "Helvetica".into(),
        page_id: Some(page.into()),
        preview: true,
    }
}

#[test]
fn font_rows_refuse_bad_requests_without_a_change() {
    let (mut s, page, title, _) = session();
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
    let missing = "00000000-0000-0000-0000-000000000000";
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.text.set_family",
            json!({"from_family": " ", "to_family": "Helvetica"}),
            "/from_family",
            "range",
        ),
        (
            "art.text.set_family",
            json!({"from_family": "Aventa Next", "to_family": ""}),
            "/to_family",
            "range",
        ),
        (
            "art.text.set_family",
            json!({"from_family": "Aventa Next", "to_family": "Helvetica", "page_id": missing}),
            "/page_id",
            "missing_target",
        ),
        (
            "art.text.set_family",
            json!({"from_family": "Aventa Next"}),
            "/to_family",
            "missing_required",
        ),
        (
            "art.text_outline.add",
            json!({"art_ids": [title, rect]}),
            "/art_ids",
            "type",
        ),
        (
            "art.text_outline.add",
            json!({"art_ids": [title, missing]}),
            "/art_ids/1",
            "missing_target",
        ),
        (
            "art.text_outline.add",
            json!({"art_ids": "not a list"}),
            "/art_ids",
            "type",
        ),
    ] {
        match invoke_approved(&mut s, InvokeRequest::new(operation, args.clone())) {
            Outcome::ValidationError { errors } => {
                assert_eq!(
                    (errors[0].path.as_str(), errors[0].code.as_str()),
                    (path, code),
                    "{operation} {args}"
                );
            }
            other => panic!("{operation} {args}: {}", other.to_json()),
        }
    }
    // A locked text is denied.
    s.set_art_locked(&title, true).unwrap();
    let locked = s.revision();
    match invoke_approved(
        &mut s,
        InvokeRequest::new("art.text_outline.add", json!({"art_ids": [title]})),
    ) {
        Outcome::Denied { .. } => {}
        other => panic!("{}", other.to_json()),
    }
    assert_eq!(s.revision(), locked);
    assert_eq!(locked, revision + 1, "only the lock committed");
    s.undo().unwrap();
    assert_eq!(state(&s), before, "no refusal changed anything");
}
