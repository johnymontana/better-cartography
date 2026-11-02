//! Conformance for the `art.text.*` adapters (#845): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares, and refuses bad text at the
//! argument that holds it without a change.
use serde_json::{Value, json};

use carto_core::art::{FontSpec, PageSize, TextAlign, TextFrame, VAlign};
use carto_core::command::FontPatch;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, PageSpec, Session, TextPatch, TextSpec};

/// Decomposed Å, Greek with combining marks, and Japanese on a second line.
const MULTILINGUAL: &str = "A\u{30A}lesund Ο\u{313}\u{301}λυμπος\n槍ヶ岳";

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

fn spec(content: &str) -> TextSpec {
    TextSpec {
        name: Some("Title".into()),
        at_pt: [85.0, 71.0],
        content: content.into(),
        font: FontSpec::new("Georgia", 48.0),
        align: None,
        tracking_pt: None,
        fill: None,
        index: None,
        frame: None,
    }
}

/// A session with one A4 page holding one title: (session, page, art).
fn session() -> (Session, String, String) {
    let mut s = Session::new("Text");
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
    let art = s
        .add_text(&page, spec("Larkspur Range"))
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    (s, page, art)
}

fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    direct: fn(&mut Session),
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
fn art_text_adapters_match_session_and_one_history_step() {
    // A multilingual title with every argument.
    let (mut s, page, _) = session();
    let args = json!({"page_id": page, "at_pt": [100.0, 200.0], "content": MULTILINGUAL,
        "font": {"family": "Helvetica", "size_pt": 24.0, "weight": 700, "italic": true},
        "align": "center", "tracking_pt": 1.5, "name": "Places", "fill": "#336699",
        "index": 0, "frame": {"type": "area", "w": 300.0, "h": 120.0, "inset": 4.0,
            "valign": "center"}});
    fn add(s: &mut Session) {
        let page = s.page_list()[0].id.to_string();
        s.add_text(
            &page,
            TextSpec {
                name: Some("Places".into()),
                at_pt: [100.0, 200.0],
                content: MULTILINGUAL.into(),
                font: FontSpec {
                    weight: 700,
                    italic: true,
                    ..FontSpec::new("Helvetica", 24.0)
                },
                align: Some(TextAlign::Center),
                tracking_pt: Some(1.5),
                fill: Some(Color::rgb(0x33, 0x66, 0x99).into()),
                index: Some(0),
                frame: Some(TextFrame::Area {
                    w: 300.0,
                    h: 120.0,
                    inset: 4.0,
                    valign: VAlign::Center,
                }),
            },
        )
        .unwrap();
    }
    assert_edit_matches(&mut s, "art.text.add", args.clone(), add, state_renumbered);
    assert_eq!(s.undo_label(), Some("Add text “Places”"));
    let made = s.art_list(None).unwrap()[0].clone();
    assert_eq!(made.node.kind.kind_name(), "text");
    let content = &state(&s)["pages"][0]["items"][0]["kind"]["content"];
    assert_eq!(
        content.as_str().unwrap().as_bytes(),
        MULTILINGUAL.as_bytes()
    );
    s.undo().unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("art.text.add", args.clone()),
    ));
    let again = s.art_list(None).unwrap()[0].clone();
    assert_eq!(
        result,
        result_json(&again).unwrap(),
        "the result is the record"
    );
    s.undo().unwrap();
    let revision = s.revision();
    assert_reads_every_argument(&mut s, "art.text.add", args);
    s.undo().unwrap();
    assert_eq!(
        s.revision(),
        revision + 2,
        "the full call committed once more"
    );

    // Reading a text matches text_get, layout included.
    let (mut s, _, art) = session();
    let direct = result_json(&s.text_get(&art).unwrap()).unwrap();
    assert_eq!(direct["node"]["kind"]["content"], "Larkspur Range");
    assert_eq!(direct["layout"]["requested_family"], "Georgia");
    assert_eq!(direct["layout"]["lines"][0]["text"], "Larkspur Range");
    assert_inspect_matches(&mut s, "art.text.get", json!({"art_id": art}), direct);
    let range = json!({"art_id": art, "range": [0, 8]});
    let selected = result_json(&s.text_get_range(&art, Some([0, 8])).unwrap()).unwrap();
    assert_inspect_matches(&mut s, "art.text.get", range.clone(), selected);
    assert_reads_every_argument(&mut s, "art.text.get", range);

    // Editing content, font, alignment and tracking, one step; the same
    // again is unchanged.
    let (mut s, _, art) = session();
    let args = json!({"art_id": art, "content": "Larkspur\nRange",
        "font": {"size_pt": 36.0, "weight": 600}, "align": "right", "tracking_pt": -0.5});
    assert_edit_matches(
        &mut s,
        "art.text.set",
        args.clone(),
        |s| {
            let art = s.art_list(None).unwrap()[0].node.id.to_string();
            assert!(
                s.set_text(
                    &art,
                    TextPatch {
                        content: Some("Larkspur\nRange".into()),
                        font: Some(FontPatch {
                            size_pt: Some(36.0),
                            weight: Some(600),
                            ..FontPatch::default()
                        }),
                        align: Some(TextAlign::Right),
                        tracking_pt: Some(-0.5),
                    }
                )
                .unwrap()
            );
        },
        state,
    );
    let revision = s.revision();
    assert_eq!(
        invoke_approved(&mut s, InvokeRequest::new("art.text.set", args.clone())),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "art.text.set", args);
    assert_eq!(s.revision(), revision);
}

#[test]
fn art_text_rows_refuse_bad_text_without_a_change() {
    let (mut s, page, art) = session();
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
    let font = json!({"family": "Georgia", "size_pt": 48.0});
    let add = |extra: Value| {
        let mut args = json!({"page_id": page, "at_pt": [10.0, 10.0], "content": "T",
            "font": font});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };
    let before = state(&s);
    let revision = s.revision();
    for (operation, args, path, code) in [
        (
            "art.text.add",
            add(json!({"content": ""})),
            "/content",
            "range",
        ),
        (
            "art.text.add",
            add(json!({"content": "a\u{0007}b"})),
            "/content",
            "range",
        ),
        (
            "art.text.add",
            add(json!({"font": {"family": "", "size_pt": 12.0}})),
            "/font/family",
            "range",
        ),
        (
            "art.text.add",
            add(json!({"font": {"family": "Georgia", "size_pt": 0.0}})),
            "/font/size_pt",
            "range",
        ),
        (
            "art.text.add",
            add(json!({"font": {"family": "Georgia"}})),
            "/font/size_pt",
            "missing_required",
        ),
        (
            "art.text.add",
            add(json!({"font": {"family": "Georgia", "size_pt": 9, "slant": 1}})),
            "/font/slant",
            "unknown_field",
        ),
        (
            "art.text.add",
            add(json!({"align": "justify"})),
            "/align",
            "enum",
        ),
        (
            "art.text.add",
            add(json!({"at_pt": [1e300, 0.0]})),
            "/at_pt",
            "range",
        ),
        (
            "art.text.add",
            add(json!({"page_id": missing})),
            "/page_id",
            "missing_target",
        ),
        (
            "art.text.get",
            json!({"art_id": missing}),
            "/art_id",
            "missing_target",
        ),
        ("art.text.get", json!({"art_id": rect}), "/art_id", "type"),
        (
            "art.text.set",
            json!({"art_id": rect, "content": "x"}),
            "/art_id",
            "type",
        ),
        (
            "art.text.set",
            json!({"art_id": art, "content": ""}),
            "/content",
            "range",
        ),
        (
            "art.text.set",
            json!({"art_id": art, "font": {"weight": 0}}),
            "/font/weight",
            "range",
        ),
        (
            "art.node.set",
            json!({"art_id": art, "stroke": "#000000"}),
            "/stroke",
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
    // A locked text is denied for `unlocked`.
    s.set_art_locked(&art, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("art.text.set", json!({"art_id": art, "content": "x"}))
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "art.text.set".into(),
        }
    );
}

/// #851: an arc path under the session's title, as (path id).
fn arc(s: &mut Session, page: &str) -> String {
    let id = s
        .add_path(
            page,
            crate::PathSpec {
                name: Some("Arc".into()),
                subpaths: None,
                svg_d: Some("M0 120 C150 0 270 0 420 120".into()),
                at_pt: Some([85.0, 120.0]),
                fill_rule: None,
                fill: None,
                stroke: Some(Color::rgb(0x88, 0x88, 0x88).into()),
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.take_change_events();
    id
}

#[test]
fn art_text_frame_rows_match_session_and_one_history_step() {
    // A box too small for the title, then a path: each one step, matching
    // the direct call, undone in one.
    let (mut s, page, _) = session();
    let path = arc(&mut s, &page);
    let boxed = json!({"type": "area", "w": 120.0, "h": 20.0, "inset": 2.0, "valign": "top"});
    let args = json!({"art_id": s.art_list(None).unwrap()[0].node.id.to_string(),
        "frame": boxed});
    assert_edit_matches(
        &mut s,
        "art.text.set_frame",
        args.clone(),
        |s| {
            let art = s.art_list(None).unwrap()[0].node.id.to_string();
            let frame = TextFrame::Area {
                w: 120.0,
                h: 20.0,
                inset: 2.0,
                valign: VAlign::Top,
            };
            assert!(s.set_text_frame(&art, frame).unwrap());
        },
        state,
    );
    let art = args["art_id"].as_str().unwrap().to_string();
    // The layout row reports the overset box, as text_layout does.
    let direct = result_json(&s.text_layout(&art).unwrap()).unwrap();
    assert_eq!(direct["frame"], "area");
    assert_eq!(direct["overset"], true, "{direct}");
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "art.text_layout.get",
        json!({"art_id": art}),
        direct,
    );
    assert_reads_every_argument(&mut s, "art.text_layout.get", json!({"art_id": art}));
    // The same frame again is unchanged; every argument is read.
    let revision = s.revision();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new("art.text.set_frame", args.clone())
        ),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "art.text.set_frame", args);
    assert_eq!(s.revision(), revision);
    // A bigger box clears overset; along the path, the title fits.
    for frame in [
        json!({"type": "area", "w": 500.0, "h": 200.0}),
        // The left-aligned 48 pt title starts 40 pt along the 470 pt arc.
        json!({"type": "on_path", "path": path, "offset": 40.0}),
    ] {
        successful(invoke_approved(
            &mut s,
            InvokeRequest::new("art.text.set_frame", json!({"art_id": art, "frame": frame})),
        ));
        let layout = successful(invoke_approved(
            &mut s,
            InvokeRequest::new("art.text_layout.get", json!({"art_id": art})),
        ));
        assert_eq!(layout["overset"], false, "{frame}: {layout}");
    }
    assert_eq!(
        s.text_layout(&art).unwrap().frame,
        crate::LayoutFrame::OnPath
    );
}

/// The agent delivers a result of at most 8192 bytes
/// (`ResultDelivery.resultLimit`); `art` rows are in its output phase.
const AGENT_RESULT_LIMIT: usize = 8192;

/// #851 review: a paragraph's layout is read whole by the agent. The
/// per-glyph runs stay on the struct (the export agreement tests use them)
/// and out of the result, so `art.text.get` and `art.text_layout.get` on a
/// wrapped paragraph of several hundred characters stay under the limit.
#[test]
fn a_paragraph_layout_fits_the_agent_result_limit() {
    let (mut s, page, _) = session();
    let paragraph = "The Larkspur Range rises east of the valley in a chain of granite \
        summits, the highest of them snow-covered into July. Trails climb from the \
        river through aspen and pine to the passes, where the view opens over the \
        lakes below. Hikers should carry water and expect storms in the afternoon.\n\
        The range was surveyed in 1872 and named for the flowers in its meadows.";
    assert!(paragraph.chars().count() > 350);
    let art = s
        .add_text(
            &page,
            TextSpec {
                font: FontSpec::new("Helvetica", 11.0),
                frame: Some(TextFrame::Area {
                    w: 240.0,
                    h: 400.0,
                    inset: 4.0,
                    valign: VAlign::Top,
                }),
                ..spec(paragraph)
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    assert!(!s.text_layout(&art).unwrap().glyph_runs.is_empty());
    for operation in ["art.text_layout.get", "art.text.get"] {
        let result = successful(invoke_approved(
            &mut s,
            InvokeRequest::new(operation, json!({"art_id": art})),
        ));
        let layout = if operation == "art.text.get" {
            &result["layout"]
        } else {
            &result
        };
        assert!(layout["line_count"].as_u64().unwrap() > 5, "{result}");
        assert!(layout.get("glyph_runs").is_none(), "{operation}: {result}");
        let bytes = serde_json::to_string(&result).unwrap().len();
        assert!(
            bytes <= AGENT_RESULT_LIMIT,
            "{operation}: {bytes} bytes, past the agent's {AGENT_RESULT_LIMIT}"
        );
    }
}

#[test]
fn art_text_frame_rows_refuse_bad_frames_without_a_change() {
    let (mut s, page, art) = session();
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
    let frame = |f: Value| json!({"art_id": art, "frame": f});
    for (operation, args, path, code) in [
        (
            "art.text.set_frame",
            frame(json!({"type": "area", "w": 0.0, "h": 10.0})),
            "/frame/w",
            "range",
        ),
        (
            "art.text.set_frame",
            frame(json!({"type": "area", "w": 10.0, "h": 10.0, "inset": 5.0})),
            "/frame/inset",
            "range",
        ),
        (
            "art.text.set_frame",
            frame(json!({"type": "on_path", "path": missing})),
            "/frame/path",
            "missing_target",
        ),
        (
            "art.text.set_frame",
            frame(json!({"type": "on_path", "path": rect})),
            "/frame/path",
            "type",
        ),
        (
            "art.text.set_frame",
            frame(json!({"type": "on_path", "path": rect, "offset": 1e300})),
            "/frame/offset",
            "range",
        ),
        ("art.text.set_frame", frame(json!("area")), "/frame", "type"),
        (
            "art.text.set_frame",
            json!({"art_id": rect, "frame": {"type": "point"}}),
            "/art_id",
            "type",
        ),
        (
            "art.text.add",
            json!({"page_id": page, "at_pt": [10.0, 10.0], "content": "T",
                "font": {"family": "Georgia", "size_pt": 9.0},
                "frame": {"type": "on_path", "path": missing}}),
            "/frame/path",
            "missing_target",
        ),
        (
            "art.text_layout.get",
            json!({"art_id": rect}),
            "/art_id",
            "type",
        ),
        (
            "art.text_layout.get",
            json!({"art_id": missing}),
            "/art_id",
            "missing_target",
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
    s.set_art_locked(&art, true).unwrap();
    assert_eq!(
        invoke_approved(
            &mut s,
            InvokeRequest::new(
                "art.text.set_frame",
                json!({"art_id": art, "frame": {"type": "point"}})
            )
        ),
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.unlocked".into(),
            scope: "art.text.set_frame".into(),
        }
    );
}
