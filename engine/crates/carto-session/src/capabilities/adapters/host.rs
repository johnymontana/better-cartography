//! `host.*` (#323): the host context the app, the CLI or #331 pushes. Not
//! document state: a push commits nothing, so a changed context is reported
//! as `success` explicitly (a `Reply::Value` of an action that leaves the
//! revision would read as `unchanged`).

use serde_json::json;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{HostContext, Session, SessionError};

fn selection(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let stale = result_json(&s.stale_selection())?;
    let result = match s.host_context() {
        Some(h) => json!({
            "selected_layer_ids": h.selected_layer_ids,
            "selected_feature_ids": h.selected_feature_ids,
            "selected_label_ids": h.selected_label_ids,
            "selected_art_ids": h.selected_art_ids,
            "active_page_id": h.active_page_id,
            "selected_text_range": h.selected_text_range,
            "revision": h.revision,
            "stale": stale,
        }),
        None => json!({
            "selected_layer_ids": [],
            "selected_feature_ids": [],
            "selected_label_ids": [],
            "selected_art_ids": [],
            "active_page_id": null,
            "selected_text_range": null,
            "revision": null,
            "stale": stale,
        }),
    };
    let mut summary = format!(
        "{} layer(s), {} feature(s), {} label(s), {} page item(s) selected",
        result["selected_layer_ids"].as_array().map_or(0, Vec::len),
        result["selected_feature_ids"]
            .as_array()
            .map_or(0, Vec::len),
        result["selected_label_ids"].as_array().map_or(0, Vec::len),
        result["selected_art_ids"].as_array().map_or(0, Vec::len),
    );
    if let Some(r) = s
        .host_context()
        .and_then(|h| h.selected_text_range.as_ref())
    {
        summary.push_str(&format!(
            ", characters {}..{} of text {}",
            r.start, r.end, r.art_id
        ));
    }
    if let Some(page) = s.host_context().and_then(|h| h.active_page_id.as_deref()) {
        summary.push_str(&format!("; page {page} shown"));
    }
    Ok(Reply::value(result, summary))
}

fn set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let context: HostContext = args.get("context")?;
    let document = s.document_id().to_string();
    if context.document_id != document {
        return Ok(Reply::Outcome(Outcome::problem(
            "/context/document_id",
            "missing_target",
            format!(
                "the host context is for document {}; this is document {document}",
                context.document_id
            ),
        )));
    }
    if s.host_context() == Some(&context) {
        return Ok(Reply::value(
            result_json(&context)?,
            "Host context unchanged",
        ));
    }
    s.set_host_context(context)?;
    let stored = s.host_context();
    let summary = format!(
        "Host context at revision {}: {} layer(s), {} feature(s), {} label(s) selected",
        stored.map_or(0, |h| h.revision),
        stored.map_or(0, |h| h.selected_layer_ids.len()),
        stored.map_or(0, |h| h.selected_feature_ids.len()),
        stored.map_or(0, |h| h.selected_label_ids.len()),
    );
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: result_json(&stored)?,
        summary,
    }))
}

fn get(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let summary = if s.host_context().is_some() {
        "The host context"
    } else {
        "No host context was pushed"
    };
    Ok(Reply::value(result_json(&s.host_context())?, summary))
}

fn tile_cache(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = local_directory(args)?;
    s.set_tile_cache_directory(path.clone());
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: json!({"path":path}),
        summary: "Tile-cache directory updated".into(),
    }))
}
fn journal(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = local_directory(args)?;
    s.set_job_journal_directory(path.clone());
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: json!({"path":path}),
        summary: "Job-journal directory updated".into(),
    }))
}
fn local_directory(args: &mut Arguments) -> Result<Option<std::path::PathBuf>, SessionError> {
    let path = args.opt_str("path")?;
    let Some(path) = path else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(path);
    if !path.is_absolute() {
        return Err(args.refuse(
            "path",
            "format",
            "directory must be an absolute local path".into(),
        ));
    }
    // Read again with the shared local-only path guard; no URL, remote VSI or connection string.
    args.local_path("path")?;
    Ok(Some(path))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("host.settings.set_tile_cache_directory", tile_cache),
    ("host.settings.set_job_journal_directory", journal),
    ("host.context.get", get),
    ("host.context.set", set),
    ("host.selection.get", selection),
];

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::{Value, json};

    use crate::capabilities::conformance::{self, assert_inspect_matches};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::{Bbox, HostContext, Session};

    /// A host context of `s` at its revision with these selections.
    pub(crate) fn context(
        s: &Session,
        layers: &[&str],
        features: &[(&str, i64)],
        labels: &[(&str, i64)],
    ) -> HostContext {
        HostContext {
            document_id: s.document_id().to_string(),
            revision: s.revision(),
            selected_layer_ids: layers.iter().map(|l| l.to_string()).collect(),
            selected_feature_ids: features.iter().map(|(l, f)| (l.to_string(), *f)).collect(),
            selected_label_ids: labels.iter().map(|(l, f)| (l.to_string(), *f)).collect(),
            selected_art_ids: Vec::new(),
            active_page_id: None,
            selected_text_range: None,
            view_extent: Bbox::new(-1.0, -1.0, 2.0, 2.0),
            canvas_size: (800, 600),
        }
    }

    /// Push through `invoke`, approved: `host.context.set` is a settings
    /// change the policy stages (#322); the app pushes through
    /// `Engine.set_host_context` instead.
    pub(crate) fn push(s: &mut Session, context: &HostContext) -> Outcome {
        conformance::invoke_approved(
            s,
            InvokeRequest::new(
                "host.context.set",
                json!({ "context": serde_json::to_value(context).unwrap() }),
            ),
        )
    }

    #[test]
    fn host_selection_get_reports_the_pushed_context() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        // Before any push: empty lists, no revision.
        let empty = json!({
            "selected_layer_ids": [], "selected_feature_ids": [], "selected_label_ids": [],
            "selected_art_ids": [], "active_page_id": null, "selected_text_range": null,
            "revision": null, "stale": [],
        });
        assert_inspect_matches(&mut s, "host.selection.get", json!({}), empty);
        assert_inspect_matches(&mut s, "host.context.get", json!({}), Value::Null);

        let ctx = context(&s, &[&layer], &[(&layer, 1)], &[(&layer, 1)]);
        let undo = s.undo_label().map(str::to_string);
        assert!(undo.is_some());
        let Outcome::Success {
            revision, result, ..
        } = push(&mut s, &ctx)
        else {
            panic!("the push was refused");
        };
        assert_eq!(revision, 1, "a push commits nothing");
        assert_eq!(result, serde_json::to_value(&ctx).unwrap());
        assert_eq!(s.host_context(), Some(&ctx));
        assert!(s.take_change_events().is_empty(), "a push is no event");
        // Undo still undoes the import: the push recorded no step.
        assert_eq!(s.undo_label().map(str::to_string), undo);
        // The same context again changes nothing.
        assert_eq!(push(&mut s, &ctx), Outcome::Unchanged { revision: 1 });

        let direct = json!({
            "selected_layer_ids": [layer],
            "selected_feature_ids": [[layer, 1]],
            "selected_label_ids": [[layer, 1]],
            "selected_art_ids": [],
            "active_page_id": null,
            "selected_text_range": null,
            "revision": 1,
            "stale": [],
        });
        assert_inspect_matches(&mut s, "host.selection.get", json!({}), direct);
        assert_inspect_matches(
            &mut s,
            "host.context.get",
            json!({}),
            serde_json::to_value(&ctx).unwrap(),
        );
        conformance::assert_reads_every_argument(&mut s, "host.selection.get", json!({}));
        conformance::assert_reads_every_argument(&mut s, "host.context.get", json!({}));
        conformance::assert_reads_every_argument(
            &mut s,
            "host.context.set",
            json!({ "context": serde_json::to_value(&ctx).unwrap() }),
        );
        // A host behind the project is reported, not refused.
        s.set_layer_opacity(&layer, 0.5).unwrap();
        s.take_change_events();
        let snapshot = s.context_snapshot();
        assert!(snapshot.host_is_stale);
        assert_eq!(snapshot.view.canvas_size, Some((800, 600)));
        assert!(snapshot.view.scale_denominator.is_some());
        // Malformed: a feature pair is [layer_id, feature_id].
        let document_id = s.document_id().to_string();
        let Outcome::ValidationError { errors } = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(
                "host.context.set",
                json!({"context": {"document_id": document_id, "revision": 0,
                "selected_layer_ids": [], "selected_feature_ids": [{"layer_id": layer}],
                "selected_label_ids": [], "view_extent": {"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1},
                "canvas_size": [1, 1]}}),
            ),
        ) else {
            panic!("a malformed context was accepted");
        };
        assert!(
            errors[0].path.starts_with("/context/selected_feature_ids"),
            "{errors:?}"
        );
    }

    /// "Two open documents": the context of one is never applied to the
    /// other, and nothing of the first changes.
    #[test]
    fn host_context_set_refuses_another_document() {
        let (mut a, _dir_a, layer_a) = conformance::session_with_layer();
        let (mut b, _dir_b, _) = conformance::session_with_layer();
        assert_ne!(a.document_id(), b.document_id());
        let of_b = context(&b, &[], &[], &[]);
        b.set_host_context(of_b.clone()).unwrap();
        let mine = context(&a, &[&layer_a], &[], &[]);
        a.set_host_context(mine.clone()).unwrap();

        let Outcome::ValidationError { errors } = push(&mut a, &of_b) else {
            panic!("another document's context was applied");
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/context/document_id", "missing_target")
        );
        assert!(errors[0].message.contains(&b.document_id().to_string()));
        assert_eq!(
            a.host_context(),
            Some(&mine),
            "the first document's context is kept"
        );
        assert!(
            a.set_host_context(of_b).is_err(),
            "the direct call refuses too"
        );
        // A reference resolved in A is scoped to A.
        let target = match a
            .resolve_reference(&crate::ReferenceQuery {
                phrase: "this layer".into(),
                kind: crate::RefKind::Layer,
                name: None,
                expected_revision: None,
                expected_layer_revision: None,
                conversation_refs: vec![],
            })
            .unwrap()
        {
            crate::ReferenceResolution::Resolved { target } => target,
            other => panic!("{other:?}"),
        };
        assert_eq!(target.document_id, a.document_id().to_string());
        assert_eq!(target.layer_id.as_deref(), Some(layer_a.as_str()));
        b.clear_host_context();
        assert!(b.host_context().is_none());
    }
}
