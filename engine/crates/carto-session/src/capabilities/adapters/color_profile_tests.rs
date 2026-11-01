//! Conformance for the `color.profile.*` adapters (#860): each row's path
//! through `invoke` does what the direct `Session` call does, as one undo
//! step, reads every argument it declares and refuses a profile that does
//! not resolve at `/to`. The edits need a CMYK ICC profile: macOS's Generic
//! CMYK Profile, read at run time (they skip, and pass, where it is absent).
use serde_json::{Value, json};

use carto_core::color::ColorValue;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::capabilities::registry::result_json;
use crate::invoke::{InvokeRequest, Outcome};
use crate::{ProfileRequest, Session, SwatchSpec};

fn generic_cmyk() -> Option<Vec<u8>> {
    let bytes = std::fs::read("/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc").ok();
    if bytes.is_none() {
        eprintln!("skipped: no Generic CMYK Profile.icc");
    }
    bytes
}

/// A session with a navy CMYK swatch and, when given, two copies of a CMYK
/// profile among its assets.
fn session(profile: Option<&[u8]>) -> Session {
    let mut s = Session::new("Profiles");
    s.swatch_add(SwatchSpec {
        name: "Navy".into(),
        value: ColorValue::cmyk(100.0, 72.0, 0.0, 6.0),
        global: true,
    })
    .unwrap();
    if let Some(bytes) = profile {
        s.add_asset("a.icc", bytes.to_vec()).unwrap();
        s.add_asset("b.icc", bytes.to_vec()).unwrap();
    }
    s.take_change_events();
    s
}

fn request(to: &str) -> ProfileRequest {
    ProfileRequest {
        to: to.into(),
        intent: None,
    }
}

fn state(s: &Session) -> Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

/// The edit `direct` makes, made through `invoke` instead: the same state
/// and report after, the same undo label, one undo step and one revision.
fn assert_edit_matches(
    s: &mut Session,
    operation: &str,
    args: Value,
    direct: fn(&mut Session) -> Value,
) {
    let before = state(s);
    let report = direct(s);
    let after = state(s);
    assert_ne!(
        after, before,
        "{operation}: the direct call changed nothing"
    );
    let label = s.undo_label().unwrap().to_string();
    s.undo().unwrap();
    assert_eq!(state(s), before, "{operation}");
    let revision = s.revision();
    let result = successful(invoke_approved(s, InvokeRequest::new(operation, args)));
    assert_eq!(result, report, "{operation}: the reports differ");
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
fn color_profile_get_matches_session() {
    let mut s = session(None);
    let direct = result_json(&s.color_profile_inspect()).unwrap();
    assert_eq!(direct["working_rgb"]["state"], "ok");
    assert_eq!(direct["working_cmyk_values"], 1);
    assert_inspect_matches(&mut s, "color.profile.get", json!({}), direct);
    assert_reads_every_argument(&mut s, "color.profile.get", json!({}));
}

#[test]
fn color_profile_preview_matches_session_and_changes_nothing() {
    let Some(bytes) = generic_cmyk() else { return };
    let mut s = session(Some(&bytes));
    let direct = result_json(
        &s.color_profile_assign(request("asset:a.icc"), true)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(direct["applied"], false);
    let args = json!({"operation": "assign", "to": "asset:a.icc"});
    assert_inspect_matches(&mut s, "color.profile.preview", args, direct);
    s.color_profile_assign(request("asset:a.icc"), false)
        .unwrap();
    s.take_change_events();
    let direct = result_json(
        &s.color_profile_convert(request("asset:b.icc"), true)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(direct["values"].as_array().unwrap().len(), 1);
    let args = json!({"operation": "convert", "to": "asset:b.icc",
        "intent": "relative_colorimetric"});
    assert_inspect_matches(&mut s, "color.profile.preview", args.clone(), direct);
    assert_reads_every_argument(&mut s, "color.profile.preview", args);
}

#[test]
fn color_profile_adapters_match_session_and_one_history_step() {
    let Some(bytes) = generic_cmyk() else { return };
    let mut s = session(Some(&bytes));
    let args = json!({"to": "asset:a.icc", "intent": "perceptual"});
    assert_edit_matches(&mut s, "color.profile.set_assign", args.clone(), |s| {
        let report = s
            .color_profile_assign(
                ProfileRequest {
                    to: "asset:a.icc".into(),
                    intent: Some(carto_core::color_profile::RenderingIntent::Perceptual),
                },
                false,
            )
            .unwrap();
        result_json(&report).unwrap()
    });
    assert_eq!(s.undo_label(), Some("Assign colour profile"));
    // The same again is unchanged.
    let revision = s.revision();
    assert_eq!(
        s.invoke(InvokeRequest::new("color.profile.set_assign", args.clone())),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "color.profile.set_assign", args);
    // Convert, from a.icc to b.icc.
    let args = json!({"to": "asset:b.icc", "intent": "perceptual"});
    assert_edit_matches(&mut s, "color.profile.set_convert", args.clone(), |s| {
        let report = s
            .color_profile_convert(
                ProfileRequest {
                    to: "asset:b.icc".into(),
                    intent: Some(carto_core::color_profile::RenderingIntent::Perceptual),
                },
                false,
            )
            .unwrap();
        result_json(&report).unwrap()
    });
    assert_eq!(s.undo_label(), Some("Convert to colour profile"));
    s.undo().unwrap();
    assert_reads_every_argument(&mut s, "color.profile.set_convert", args);
}

#[test]
fn color_profile_rows_report_missing_and_wrong_profiles() {
    let mut s = session(None);
    s.add_asset("junk.icc", b"not a profile".to_vec()).unwrap();
    let revision = s.revision();
    for (operation, args, code) in [
        (
            "color.profile.set_assign",
            json!({"to": "asset:press.icc"}),
            "missing_target",
        ),
        (
            "color.profile.set_assign",
            json!({"to": "builtin:srgb"}),
            "range",
        ),
        (
            "color.profile.set_assign",
            json!({"to": "asset:junk.icc"}),
            "format",
        ),
        (
            "color.profile.set_assign",
            json!({"to": "/tmp/x.icc"}),
            "format",
        ),
        ("color.profile.set_convert", json!({"to": "none"}), "range"),
        (
            "color.profile.preview",
            json!({"operation": "convert", "to": "asset:press.icc"}),
            "missing_target",
        ),
    ] {
        let outcome = invoke_approved(&mut s, InvokeRequest::new(operation, args));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{operation}: {}", outcome.to_json());
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/to", code),
            "{operation}"
        );
    }
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new(
            "color.profile.set_assign",
            json!({"to": "none", "intent": "vivid"}),
        ),
    );
    let Outcome::ValidationError { errors } = &outcome else {
        panic!("{}", outcome.to_json());
    };
    assert_eq!(errors[0].path, "/intent");
    assert_eq!(s.revision(), revision, "nothing was committed");
    let Some(bytes) = generic_cmyk() else { return };
    s.add_asset("press.icc", bytes).unwrap();
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new(
            "color.profile.set_convert",
            json!({"to": "asset:press.icc"}),
        ),
    );
    let Outcome::ValidationError { errors } = &outcome else {
        panic!("{}", outcome.to_json());
    };
    assert_eq!(
        (errors[0].path.as_str(), errors[0].code.as_str()),
        ("/to", "conflict")
    );
}
