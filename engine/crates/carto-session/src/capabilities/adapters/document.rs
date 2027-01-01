//! `document.*` inspections over #496's identity and revisions.

use serde_json::json;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn identity(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let result = json!({
        "document_id": s.document_id(),
        "parent_document_id": s.parent_document_id(),
    });
    Ok(Reply::value(result, "Document identity"))
}

fn revision(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(match args.opt_layer_id("layer_id")? {
        Some(id) => {
            let revision = s.layer_revision(&id)?;
            Reply::value(revision, format!("Layer revision {revision}"))
        }
        None => {
            let revision = s.revision();
            Reply::value(revision, format!("Project revision {revision}"))
        }
    })
}

fn info(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let info = s.document_info();
    let summary = format!(
        "{}: revision {}, {} layer(s)",
        info.name,
        info.revision,
        info.layers.len()
    );
    Ok(Reply::value(result_json(&info)?, summary))
}

/// `null` when current; a stale revision is the `stale_revision` outcome.
fn check(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let expected = args.opt_u64("expected_revision")?;
    match args.opt_layer_id("layer_id")? {
        Some(id) => s.check_layer_revision(&id, expected)?,
        None => s.check_revision(expected)?,
    }
    Ok(Reply::value(json!(null), "The revision is current"))
}

/// The delivered events kept in the ring (#323), oldest first; reading
/// them drains nothing.
fn changes(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let since = args.opt_u64("since_revision")?;
    let events = s.recent_changes(since);
    let summary = format!("{} change event(s)", events.len());
    Ok(Reply::value(result_json(&events)?, summary))
}

fn project(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        serde_json::from_str::<serde_json::Value>(&s.project_json()?)?,
        "Project model",
    ))
}
fn history(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        json!({"can_undo":s.can_undo(), "can_redo":s.can_redo(),
        "undo_label":s.undo_label(), "redo_label":s.redo_label()}),
        "Document history",
    ))
}
fn undo(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.undo()?)?,
        "Document history undone",
    ))
}
fn redo(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.redo()?)?,
        "Document history redone",
    ))
}

fn absolute_package(args: &mut Arguments, key: &str) -> Result<std::path::PathBuf, SessionError> {
    let path = std::path::PathBuf::from(args.local_path(key)?);
    if !path.is_absolute() {
        return Err(args.refuse(
            key,
            "format",
            "package path must be absolute and local".into(),
        ));
    }
    Ok(path)
}
fn package_check(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let report = Session::package_compatibility(&absolute_package(args, "path")?)?;
    Ok(Reply::value(result_json(&report)?, "Package compatibility"))
}

fn open(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = absolute_package(args, "path")?;
    let replacement = Session::open_package(&path)?;
    s.replace_document(replacement)?;
    // A different document may have the same revision; replacement still succeeded.
    Ok(Reply::Outcome(crate::invoke::Outcome::Success {
        revision: s.revision(),
        result: result_json(&s.document_info())?,
        summary: "Document package opened".into(),
    }))
}
fn blank(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let name = args
        .opt_str("name")?
        .unwrap_or_else(|| "Untitled Map".into());
    let crs = args.opt_str("crs")?;
    let destination = args.opt_str("package_path")?;
    let mut replacement = Session::new(name);
    if let Some(crs) = crs {
        replacement.set_crs(&crs)?;
    }
    let destination = destination
        .map(|_| absolute_package(args, "package_path"))
        .transpose()?;
    s.replace_document_with_destination(replacement, destination.as_deref())?;
    Ok(Reply::Outcome(crate::invoke::Outcome::Success {
        revision: s.revision(),
        result: result_json(&s.document_info())?,
        summary: "Blank document opened".into(),
    }))
}
fn save(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = absolute_package(args, "path")?;
    let manifest = match s.save_package_job(&path, super::data::job_request(args))? {
        crate::Started::New(manifest) => manifest,
        crate::Started::Existing(record) => {
            return Ok(Reply::Outcome(super::data::existing(s, &record)));
        }
    };
    Ok(Reply::Outcome(crate::invoke::Outcome::Success {
        revision: s.revision(),
        result: serde_json::from_str::<serde_json::Value>(&manifest.to_json()?)?,
        summary: "Document package saved".into(),
    }))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("document.package.check", package_check),
    ("document.package.open", open),
    ("document.package.save", save),
    ("document.project.open_blank", blank),
    ("document.project.get", project),
    ("document.history.get", history),
    ("document.history.undo", undo),
    ("document.history.redo", redo),
    ("document.identity.get", identity),
    ("document.info.describe", info),
    ("document.revision.check", check),
    ("document.revision.get", revision),
    ("document.changes.observe", changes),
];

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::capabilities::conformance::{self, assert_inspect_matches};
    use crate::capabilities::registry::result_json;
    use crate::invoke::{InvokeRequest, Outcome};

    #[test]
    fn package_compatibility_matches_session() {
        let (mut s, dir, _) = conformance::session_with_layer();
        let path = dir.path().join("inspect.bcarto");
        s.save_package(&path).unwrap();
        let direct = result_json(&crate::Session::package_compatibility(&path).unwrap()).unwrap();
        assert_eq!(direct["stamp"], "consistent");
        let args = json!({"path":path});
        assert_inspect_matches(&mut s, "document.package.check", args.clone(), direct);
        conformance::assert_reads_every_argument(&mut s, "document.package.check", args);
    }

    #[test]
    fn package_lifecycle_adapters_revalidate_and_preserve_session_behavior() {
        use crate::capabilities::conformance::invoke_approved;
        let (mut s, dir, layer) = conformance::session_with_layer();
        let path = dir.path().join("saved.bcarto");
        let original = s.document_id();
        let revision = s.revision();
        let project = s.project_json().unwrap();
        let save = InvokeRequest {
            expected_revision: Some(revision),
            ..InvokeRequest::new("document.package.save", json!({"path":path}))
        };
        assert!(matches!(
            s.invoke(save.clone()),
            Outcome::NeedsApproval { .. }
        ));
        assert!(!path.exists());
        assert!(matches!(
            invoke_approved(&mut s, save),
            Outcome::Success { .. }
        ));
        assert_eq!(s.project_json().unwrap(), project);
        assert_eq!(s.document_id(), original);
        assert_eq!(s.revision(), revision);
        let saved_name = s.list_layers()[0].name.clone();
        s.rename_layer(&layer, "Unsaved edit").unwrap();
        let before_open = s.revision();
        assert!(matches!(
            invoke_approved(
                &mut s,
                InvokeRequest::new("document.package.open", json!({"path":path}))
            ),
            Outcome::Success { .. }
        ));
        assert_eq!(s.document_id(), original);
        assert!(s.revision() > before_open);
        assert_eq!(s.list_layers()[0].name, saved_name);
        assert!(!s.can_undo());
        let stale = InvokeRequest {
            expected_revision: Some(revision),
            ..InvokeRequest::new("document.package.open", json!({"path":path}))
        };
        let before = s.project_json().unwrap();
        assert!(matches!(
            invoke_approved(&mut s, stale),
            Outcome::StaleRevision { .. }
        ));
        for args in [
            json!({"path":"relative.bcarto"}),
            json!({"path":"https://example.com/a.bcarto"}),
            json!({"path":path,"extra":true}),
        ] {
            assert!(matches!(
                invoke_approved(&mut s, InvokeRequest::new("document.package.open", args)),
                Outcome::ValidationError { .. }
            ));
        }
        assert!(matches!(
            invoke_approved(
                &mut s,
                InvokeRequest::new(
                    "document.package.open",
                    json!({"path":dir.path().join("missing.bcarto")})
                )
            ),
            Outcome::Failed { .. }
        ));
        assert_eq!(s.project_json().unwrap(), before);
        let old_registry = s.jobs();
        let blocked = dir.path().join("not-a-directory");
        std::fs::write(&blocked, "file").unwrap();
        assert!(matches!(
            invoke_approved(
                &mut s,
                InvokeRequest::new(
                    "document.project.open_blank",
                    json!({"name":"Candidate","crs":"EPSG:4326","package_path":blocked.join("a.bcarto")})
                )
            ),
            Outcome::Failed { .. }
        ));
        assert_eq!(s.project_json().unwrap(), before);
        let crate::jobs::JobTicket::New(handle) = old_registry
            .register(crate::jobs::JobSpec::export(
                "export.raster.run",
                Default::default(),
            ))
            .unwrap()
        else {
            panic!("new job")
        };
        handle.start().unwrap();
        let busy_destination = dir.path().join("busy.bcarto");
        assert!(matches!(
            invoke_approved(
                &mut s,
                InvokeRequest::new(
                    "document.project.open_blank",
                    json!({"package_path":busy_destination})
                )
            ),
            Outcome::Failed { .. }
        ));
        assert!(!busy_destination.exists());
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(
            old_registry.record(&handle.id().to_string()).unwrap().state,
            crate::jobs::JobState::Running
        );
        handle.finish(Ok(()), vec![], None).unwrap();
        let blank = dir.path().join("blank.bcarto");
        assert!(matches!(
            invoke_approved(
                &mut s,
                InvokeRequest::new(
                    "document.project.open_blank",
                    json!({"name":"New map","crs":"EPSG:4326","package_path":blank})
                )
            ),
            Outcome::Success { .. }
        ));
        assert_ne!(s.document_id(), original);
        assert!(s.list_layers().is_empty());
        assert_eq!(s.crs(), "EPSG:4326");
        let reopened = crate::Session::open_package(&blank).unwrap();
        assert_eq!(reopened.document_id(), s.document_id());
        assert_eq!(reopened.document_info().name, "New map");
        assert!(
            old_registry
                .register(crate::jobs::JobSpec::export(
                    "export.raster.run",
                    Default::default()
                ))
                .is_err()
        );
        conformance::assert_reads_every_argument(
            &mut s,
            "document.package.save",
            json!({"path":dir.path().join("all-save.bcarto")}),
        );
        conformance::assert_reads_every_argument(
            &mut s,
            "document.package.open",
            json!({"path":blank}),
        );
        conformance::assert_reads_every_argument(
            &mut s,
            "document.project.open_blank",
            json!({"name":"Full args","crs":"EPSG:4326","package_path":dir.path().join("all-blank.bcarto")}),
        );
    }

    #[test]
    fn document_identity_get_matches_session() {
        let (mut s, _dir, _) = conformance::session_with_layer();
        let forked = s.fork_document_identity();
        let direct = json!({
            "document_id": forked.to_string(),
            "parent_document_id": s.parent_document_id().map(|p| p.to_string()),
        });
        assert!(direct["parent_document_id"].is_string());
        s.take_change_events();
        assert_inspect_matches(&mut s, "document.identity.get", json!({}), direct);
        conformance::assert_reads_every_argument(&mut s, "document.identity.get", json!({}));
    }

    #[test]
    fn document_revision_get_matches_session() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        s.set_crs("EPSG:4326").unwrap();
        s.take_change_events();
        assert_eq!(s.revision(), 2);
        let direct = json!(s.revision());
        assert_inspect_matches(&mut s, "document.revision.get", json!({}), direct);
        let direct = json!(s.layer_revision(&layer).unwrap());
        assert_eq!(direct, 1, "the CRS change did not touch the layer");
        let args = json!({ "layer_id": layer });
        assert_inspect_matches(&mut s, "document.revision.get", args.clone(), direct);
        conformance::assert_reads_every_argument(&mut s, "document.revision.get", args);
    }

    #[test]
    fn document_info_describe_matches_session() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        let direct = result_json(&s.document_info()).unwrap();
        assert_eq!(direct["layers"][0]["id"], Value::String(layer));
        assert_eq!(direct["revision"], 1);
        assert_inspect_matches(&mut s, "document.info.describe", json!({}), direct);
        conformance::assert_reads_every_argument(&mut s, "document.info.describe", json!({}));
    }

    #[test]
    fn document_revision_check_reports_stale_through_invoke() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        let check = |s: &mut crate::Session, args: Value| {
            s.invoke(InvokeRequest::new("document.revision.check", args))
        };
        assert_inspect_matches(
            &mut s,
            "document.revision.check",
            json!({"expected_revision": 1}),
            Value::Null,
        );
        assert_eq!(
            check(&mut s, json!({"expected_revision": 0})),
            Outcome::StaleRevision {
                expected: 0,
                actual: 1
            }
        );
        // As the direct call refuses.
        assert!(s.check_revision(Some(0)).is_err());
        s.set_crs("EPSG:4326").unwrap();
        s.take_change_events();
        // The CRS change did not touch the layer: still current at 1.
        let args = json!({"expected_revision": 1, "layer_id": layer});
        assert_inspect_matches(&mut s, "document.revision.check", args.clone(), Value::Null);
        conformance::assert_reads_every_argument(&mut s, "document.revision.check", args);
        assert_eq!(
            check(&mut s, json!({"expected_revision": 1})),
            Outcome::StaleRevision {
                expected: 1,
                actual: 2
            }
        );
        // No expected revision: nothing to check.
        assert_inspect_matches(&mut s, "document.revision.check", json!({}), Value::Null);
        let missing = "0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10";
        let Outcome::ValidationError { errors } = check(&mut s, json!({ "layer_id": missing }))
        else {
            panic!("a missing layer was checked");
        };
        assert_eq!(errors[0].code, "missing_target");
        assert_eq!(errors[0].path, "/layer_id");
    }

    #[test]
    fn document_changes_observe_lists_delivered_events_since_revision() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        // The import was drained by session_with_layer: delivered, kept.
        s.set_layer_opacity(&layer, 0.5).unwrap();
        // Not drained yet: not listed (the observer has not seen it).
        assert_eq!(s.recent_changes(None).len(), 1, "only the import");
        let delivered = s.take_change_events();
        assert_eq!(delivered.len(), 1);
        let all = result_json(&s.recent_changes(None)).unwrap();
        assert_eq!(all[1]["revision"], 2);
        assert_eq!(all[1]["label"], "Change opacity");
        assert_inspect_matches(&mut s, "document.changes.observe", json!({}), all.clone());
        // Calling it again lists the same: nothing was drained.
        assert_inspect_matches(&mut s, "document.changes.observe", json!({}), all.clone());
        let since = json!({"since_revision": 1});
        assert_inspect_matches(
            &mut s,
            "document.changes.observe",
            since.clone(),
            json!([all[1].clone()]),
        );
        conformance::assert_reads_every_argument(&mut s, "document.changes.observe", since);
        // At most RECENT_CHANGES, the newest.
        for i in 0..70 {
            s.set_layer_opacity(&layer, if i % 2 == 0 { 0.3 } else { 0.7 })
                .unwrap();
        }
        s.take_change_events();
        let kept = s.recent_changes(None);
        assert_eq!(kept.len(), crate::RECENT_CHANGES);
        assert_eq!(kept.last().unwrap().revision, s.revision());
    }
}
