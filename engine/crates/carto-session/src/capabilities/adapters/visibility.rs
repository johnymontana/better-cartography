use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn get(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let inspection = s.visibility_settings();
    let summary = if inspection.saved {
        "Saved visibility declaration"
    } else {
        "Proposed Montana atlas declaration"
    };
    Ok(Reply::value(result_json(&inspection)?, summary))
}

fn set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let assumptions = args.get("assumptions")?;
    let revision = args.u64("expected_revision")?;
    let changed = s.set_visibility_settings(assumptions, revision)?;
    Ok(Reply::value(
        changed,
        if changed {
            "Visibility declaration saved"
        } else {
            "Visibility declaration unchanged"
        },
    ))
}

fn scenario(s: &mut Session, a: &mut Arguments, row: &str) -> Result<Reply, SessionError> {
    let (value, msg) = crate::observer_cohorts::ScenarioCall::capture(s, a, row)?
        .prepare()?
        .finish(s)?;
    Ok(Reply::value(value, msg))
}
fn season_link(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.preview_lookout_season_link(a.get("draft")?)?)?,
        "Attached the source observation to the proposed draft",
    ))
}
fn season_sources(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(s.documented_lookout_seasons()?)?,
        "Inspected the reference-season sources and coverage gaps",
    ))
}
fn scenario_audit(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    scenario(s, a, "terrain.visibility.scenario.audit")
}
fn scenario_get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    scenario(s, a, "terrain.visibility.scenario.get")
}
fn scenario_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    scenario(s, a, "terrain.visibility.scenario.preview")
}
fn scenario_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    scenario(s, a, "terrain.visibility.scenario.apply")
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.visibility.reference.link", season_link),
    ("terrain.visibility.reference.sources", season_sources),
    ("terrain.visibility.scenario.audit", scenario_audit),
    ("terrain.visibility.scenario.get", scenario_get),
    ("terrain.visibility.scenario.preview", scenario_preview),
    ("terrain.visibility.scenario.apply", scenario_apply),
    ("terrain.visibility.get", get),
    ("terrain.visibility.set", set),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::assert_inspect_matches;
    use crate::invoke::{InvokeRequest, Outcome};
    use serde_json::{Value, json};

    fn args(expected_revision: u64) -> Value {
        json!({"assumptions": {
            "observer_height_m": null, "target_height_m": 12.5,
            "max_distance_m": 20_000, "curvature_coefficient": 0.8
        }, "expected_revision": expected_revision})
    }

    #[test]
    fn inspect_and_declare_visibility_through_controlled_tools() {
        let mut s = Session::new("Visibility");
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let before = s.visibility_settings();
        assert!(!before.saved && !before.calculation_available);
        assert_eq!(before.region_estimates.len(), before.settings.regions.len());
        assert!(before.region_estimates.iter().all(Option::is_none));
        assert_inspect_matches(
            &mut s,
            "terrain.visibility.get",
            json!({}),
            result_json(&before).unwrap(),
        );

        let request = InvokeRequest::new("terrain.visibility.set", args(before.document_revision));
        let outcome = s.invoke_agent_controlled(&control, request);
        assert!(
            matches!(
                outcome,
                Outcome::Success {
                    result: Value::Bool(true),
                    ..
                }
            ),
            "{outcome:?}"
        );
        let first = s.visibility_settings();
        assert!(first.saved);
        assert_eq!(first.settings.analysis_id, before.settings.analysis_id);
        assert_eq!(first.settings.target_height_m, 12.5);
        assert_eq!(first.document_revision, before.document_revision + 1);
        assert_eq!(first.settings.revision, 1);

        let mut edited = args(first.document_revision);
        edited["assumptions"]["observer_height_m"] = json!(0);
        let outcome = s.invoke_agent_controlled(
            &control,
            InvokeRequest::new("terrain.visibility.set", edited.clone()),
        );
        assert!(outcome.is_ok(), "{outcome:?}");
        let second = s.visibility_settings();
        assert_eq!(second.settings.observer_height_m, Some(0.0));
        assert_eq!(second.settings.revision, 2);
        s.undo().unwrap();
        assert_eq!(s.visibility_settings().settings, first.settings);
        s.redo().unwrap();
        assert_eq!(s.visibility_settings().settings, second.settings);
        let revision = s.revision();
        edited["expected_revision"] = json!(revision);
        let same = s.invoke_agent_controlled(
            &control,
            InvokeRequest::new("terrain.visibility.set", edited),
        );
        assert_eq!(same, Outcome::Unchanged { revision });

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("settings.bcarto");
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.visibility_settings().settings, second.settings);
        assert_eq!(reopened.revision(), s.revision());

        control.stop();
        let cancelled = s.invoke_agent_controlled(
            &control,
            InvokeRequest::new("terrain.visibility.set", args(revision)),
        );
        assert!(matches!(cancelled, Outcome::Cancelled { .. }));
        assert_eq!(s.revision(), revision);
        s.undo().unwrap();
        s.undo().unwrap();
        assert!(!s.visibility_settings().saved);
    }

    #[test]
    fn visibility_history_replays_after_save_as_forks_the_document() {
        let mut session = Session::new("Original");
        let revision = session.revision();
        let outcome = session.invoke(InvokeRequest::new("terrain.visibility.set", args(revision)));
        assert!(matches!(outcome, Outcome::Success { .. }));
        let declaration = session.visibility_settings().settings;
        let copy = session.fork_document_identity();
        assert_ne!(copy.0, declaration.analysis_id);
        session.undo().unwrap();
        assert!(!session.visibility_settings().saved);
        session.redo().unwrap();
        assert_eq!(session.visibility_settings().settings, declaration);
        assert_eq!(session.document_id(), copy);
    }

    #[test]
    fn visibility_settings_reject_invalid_stale_and_locked_edits() {
        let mut s = Session::new("Validation");
        let revision = s.revision();
        let mut body = args(revision);
        body["assumptions"]["max_distance_m"] = json!(-1);
        let outcome = s.invoke(InvokeRequest::new("terrain.visibility.set", body));
        assert!(
            matches!(outcome, Outcome::ValidationError { errors } if errors.iter().any(|e| e.path == "/assumptions/max_distance_m"))
        );
        let mut forged = args(revision);
        forged["assumptions"]["processing_crs"] = json!("imaginary:unknown");
        assert!(matches!(
            s.invoke(InvokeRequest::new("terrain.visibility.set", forged)),
            Outcome::ValidationError { .. }
        ));
        let mut omitted = args(revision);
        omitted["assumptions"]
            .as_object_mut()
            .unwrap()
            .remove("observer_height_m");
        assert!(matches!(
            s.invoke(InvokeRequest::new("terrain.visibility.set", omitted)),
            Outcome::ValidationError { .. }
        ));
        assert!(matches!(
            s.invoke(InvokeRequest::new(
                "terrain.visibility.set",
                args(revision + 1)
            )),
            Outcome::StaleRevision { .. }
        ));
        s.set_terrain_edit_permission(false);
        let outcome = s.invoke(InvokeRequest::new("terrain.visibility.set", args(revision)));
        assert!(
            matches!(outcome, Outcome::Denied { ref reason_code, .. } if reason_code == "prerequisite.terrain_writable"),
            "{outcome:?}"
        );
        assert!(!s.visibility_settings().saved);
        assert_eq!(s.revision(), revision);
        assert!(!s.can_undo());
    }
}
