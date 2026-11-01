//! `agent.*` context rows (#323): the project card, paged inspection,
//! reference resolution and user constraints. Constraint actions commit
//! nothing, so a change is reported as `success` explicitly; resolution's
//! questions are `needs_input`, never a guess.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::host_context::{MAX_CARD_CHARS, MIN_CARD_CHARS};
use crate::invoke::Outcome;
use crate::{
    ConstraintPatch, ConstraintRecord, ContextPageQuery, ContextSection, ConversationRef,
    DEFAULT_CARD_CHARS, RefKind, ReferenceQuery, ReferenceResolution, Session, SessionError,
};

fn range(path: &str, message: String) -> Result<Reply, SessionError> {
    Ok(Reply::Outcome(Outcome::problem(path, "range", message)))
}

fn success(s: &Session, result: serde_json::Value, summary: String) -> Reply {
    Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result,
        summary,
    })
}

fn card(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let max = args
        .opt_u64("max_chars")?
        .unwrap_or(DEFAULT_CARD_CHARS as u64);
    if !(MIN_CARD_CHARS as u64..=MAX_CARD_CHARS as u64).contains(&max) {
        return range(
            "/max_chars",
            format!("{max} is outside {MIN_CARD_CHARS} to {MAX_CARD_CHARS} characters"),
        );
    }
    let card = s.project_card(max as usize);
    let summary = format!(
        "Project card: {} characters, about {} tokens{}",
        card.chars,
        card.estimated_tokens,
        if card.over_budget {
            ", over budget"
        } else {
            ""
        }
    );
    Ok(Reply::value(result_json(&card)?, summary))
}

fn list(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let section: ContextSection = args.get("section")?;
    let layer_id = args.opt_layer_id("layer_id")?;
    let page_id = args.opt_str("page_id")?;
    let page = args.opt_u64("page")?.unwrap_or(1);
    let page_size = args
        .opt_u64("page_size")?
        .unwrap_or(u64::from(crate::host_context::DEFAULT_PAGE_SIZE));
    if page == 0 || page > u64::from(u32::MAX) {
        return range("/page", format!("page {page}: pages start at 1"));
    }
    let max = u64::from(crate::host_context::MAX_PAGE_SIZE);
    if page_size == 0 || page_size > max {
        return range(
            "/page_size",
            format!("page_size {page_size} is outside 1 to {max}"),
        );
    }
    if matches!(section, ContextSection::Features | ContextSection::Labels) && layer_id.is_none() {
        return Ok(Reply::Outcome(Outcome::problem(
            "/layer_id",
            "missing_required",
            "features and labels are paged per layer: give layer_id",
        )));
    }
    let page = s.context_page(ContextPageQuery {
        section,
        layer_id,
        page_id,
        page: page as u32,
        page_size: page_size as u32,
    })?;
    let summary = format!(
        "{} of {} item(s), page {}",
        page.items.len(),
        page.total,
        page.page
    );
    Ok(Reply::value(result_json(&page)?, summary))
}

fn reference(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let query = ReferenceQuery {
        phrase: args.str("phrase")?,
        kind: args.get("kind")?,
        name: args.opt_str("name")?,
        expected_revision: args.opt_u64("expected_revision")?,
        expected_layer_revision: args.opt_u64("expected_layer_revision")?,
        conversation_refs: args
            .opt::<Vec<ConversationRef>>("conversation_refs")?
            .unwrap_or_default(),
    };
    Ok(match s.resolve_reference(&query)? {
        ReferenceResolution::Resolved { target } => {
            let what = target
                .name
                .clone()
                .or_else(|| target.label.clone())
                .unwrap_or_else(|| "the target".into());
            let summary = format!(
                "\"{}\" is {what} at revision {}",
                query.phrase, target.revision
            );
            Reply::value(result_json(&target)?, summary)
        }
        ReferenceResolution::Ambiguous {
            field, question, ..
        }
        | ReferenceResolution::Unresolved { field, question } => {
            Reply::Outcome(Outcome::NeedsInput { field, question })
        }
        ReferenceResolution::Stale { removed, question } => {
            let field = match removed.kind {
                RefKind::Feature | RefKind::Label => "feature_ids",
                _ => "layer_id",
            };
            Reply::Outcome(Outcome::NeedsInput {
                field: field.into(),
                question,
            })
        }
    })
}

fn constraints(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let active_only = args.opt_bool("active_only")?.unwrap_or(true);
    let revision = s.revision();
    let records: Vec<&ConstraintRecord> = s
        .constraints()
        .iter()
        .filter(|c| !active_only || c.is_live(revision))
        .collect();
    let summary = format!("{} constraint(s)", records.len());
    Ok(Reply::value(result_json(&records)?, summary))
}

fn problem_at(prefix: &str, p: crate::host_context::RecordProblem) -> Reply {
    Reply::Outcome(Outcome::problem(
        &format!("{prefix}{}", p.path),
        p.code,
        p.message,
    ))
}

fn add(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let record: ConstraintRecord = args.get("record")?;
    if let Some(p) = s.constraint_problem(&record) {
        return Ok(problem_at("/record", p));
    }
    if !record.id.is_empty() && s.constraints().iter().any(|c| c.id == record.id) {
        return Ok(Reply::Outcome(Outcome::problem(
            "/record/id",
            "format",
            format!(
                "a constraint with the id {} exists; agent.constraint.set changes it",
                record.id
            ),
        )));
    }
    let stored = s.add_constraint(record)?;
    let summary = format!("Constraint {}: \"{}\"", stored.id, stored.text);
    Ok(success(s, result_json(&stored)?, summary))
}

fn missing(id: &str) -> Reply {
    Reply::Outcome(Outcome::problem(
        "/id",
        "missing_target",
        format!("no constraint has the id {id}; agent.constraint.list lists them"),
    ))
}

fn set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.str("id")?;
    let patch: ConstraintPatch = args.get("patch")?;
    let Some(next) = s.patched_constraint(&id, &patch) else {
        return Ok(missing(&id));
    };
    if let Some(p) = s.constraint_problem(&next) {
        return Ok(problem_at("/patch", p));
    }
    if s.constraints().contains(&next) {
        return Ok(Reply::value(result_json(&next)?, "Constraint unchanged"));
    }
    let stored = s.set_constraint(&id, patch)?;
    let summary = format!("Constraint {id} revised");
    Ok(success(s, result_json(&stored)?, summary))
}

fn remove(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.str("id")?;
    if !s.remove_constraint(&id)? {
        return Ok(missing(&id));
    }
    Ok(success(s, true.into(), format!("Constraint {id} removed")))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("agent.constraint.add", add),
    ("agent.constraint.list", constraints),
    ("agent.constraint.remove", remove),
    ("agent.constraint.set", set),
    ("agent.context.get", card),
    ("agent.context.list", list),
    ("agent.reference.query", reference),
];

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::host::tests::{context, push};
    use crate::capabilities::conformance::{self, assert_inspect_matches};
    use crate::capabilities::registry::result_json;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::{
        Bbox, ChangeOrigin, ConstraintRecord, ContextPageQuery, ContextSection, Session, TableQuery,
    };

    /// Three squares side by side: x 0–1, 2–3 and 4–5.
    const SQUARES: &str = r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"name":"a"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}},
        {"type":"Feature","properties":{"name":"b"},"geometry":{"type":"Polygon","coordinates":[[[2,0],[3,0],[3,1],[2,1],[2,0]]]}},
        {"type":"Feature","properties":{"name":"c"},"geometry":{"type":"Polygon","coordinates":[[[4,0],[5,0],[5,1],[4,1],[4,0]]]}}]}"#;

    /// A session in EPSG:4326 with one three-square layer per name.
    fn session(names: &[&str]) -> (Session, tempfile::TempDir, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("squares.geojson");
        std::fs::write(&path, SQUARES).unwrap();
        let mut s = Session::new("Context");
        s.set_crs("EPSG:4326").unwrap();
        let ids = names
            .iter()
            .map(|n| s.import_vector(&path, Some(n)).unwrap().id)
            .collect();
        s.take_change_events();
        (s, dir, ids)
    }

    fn feature_ids(s: &Session, layer: &str) -> Vec<i64> {
        s.query_table(layer, &TableQuery::default())
            .unwrap()
            .rows
            .iter()
            .map(|r| r.feature_id)
            .collect()
    }

    fn query(s: &mut Session, args: Value) -> Outcome {
        s.invoke(InvokeRequest::new("agent.reference.query", args))
    }

    fn needs_input(outcome: Outcome) -> (String, String) {
        match outcome {
            Outcome::NeedsInput { field, question } => (field, question),
            other => panic!("not a question: {}", other.to_json()),
        }
    }

    fn resolved(outcome: Outcome) -> Value {
        match outcome {
            Outcome::Success { result, .. } => result,
            other => panic!("not resolved: {}", other.to_json()),
        }
    }

    fn constraint(s: &Session, kind: &str, text: &str, value: Value) -> Value {
        json!({
            "id": "",
            "kind": kind,
            "text": text,
            "value": value,
            "scope": {"document_id": s.document_id().to_string(), "layer_ids": [], "region": null, "stale_layer_ids": []},
            "provenance": {"source": "user_explicit", "event_id": 7, "stated_at_revision": 0},
            "lifetime": {"kind": "document", "expires_at_revision": null},
            "active": true,
        })
    }

    #[test]
    fn duplicate_rivers_asks_which_layer() {
        let (mut s, _dir, ids) = session(&["Rivers", "Rivers", "Lakes"]);
        let args = json!({"phrase": "these rivers", "kind": "layer", "name": "Rivers"});
        let (field, question) = needs_input(query(&mut s, args.clone()));
        assert_eq!(field, "layer_id");
        assert!(
            question.contains(&format!("Rivers ({})", ids[0])),
            "{question}"
        );
        assert!(
            question.contains(&format!("Rivers ({})", ids[1])),
            "{question}"
        );
        assert!(!question.contains(&ids[2]), "{question}");
        // Case does not matter; a unique name resolves.
        let lakes = resolved(query(
            &mut s,
            json!({"phrase": "the lakes", "kind": "layer", "name": "lakes"}),
        ));
        assert_eq!(lakes["layer_id"], ids[2]);
        // With one of them selected, "these rivers" is that one.
        let ctx = context(&s, &[&ids[1]], &[], &[]);
        assert!(matches!(push(&mut s, &ctx), Outcome::Success { .. }));
        let target = resolved(query(&mut s, args));
        assert_eq!(target["layer_id"], ids[1]);
        assert_eq!(target["kind"], "layer");
        assert_eq!(target["document_id"], s.document_id().to_string());
        assert_eq!(target["revision"], s.revision());
        assert_eq!(target["layer_revision"], s.layer_revision(&ids[1]).unwrap());
        assert_eq!(target["name"], "Rivers");
        let revision = s.revision();
        conformance::assert_reads_every_argument(
            &mut s,
            "agent.reference.query",
            json!({"phrase": "these rivers", "kind": "layer", "name": "Rivers",
                   "expected_revision": revision, "expected_layer_revision": 3,
                   "conversation_refs": []}),
        );
    }

    #[test]
    fn this_layer_resolves_the_single_selection() {
        let (mut s, _dir, ids) = session(&["Rivers", "Lakes"]);
        let this = json!({"phrase": "this layer", "kind": "layer"});
        // Nothing selected: a question, not the first layer.
        let (field, question) = needs_input(query(&mut s, this.clone()));
        assert_eq!(field, "layer_id");
        assert!(question.contains("Nothing is selected"), "{question}");
        let ctx = context(&s, &[&ids[0]], &[], &[]);
        push(&mut s, &ctx);
        let target = resolved(query(&mut s, this.clone()));
        assert_eq!(target["layer_id"], ids[0]);
        let direct = result_json(&match s
            .resolve_reference(&serde_json::from_value(this.clone()).unwrap())
            .unwrap()
        {
            crate::ReferenceResolution::Resolved { target } => target,
            other => panic!("{other:?}"),
        })
        .unwrap();
        assert_inspect_matches(&mut s, "agent.reference.query", this.clone(), direct);
        // Two selected: which one.
        let ctx = context(&s, &[&ids[0], &ids[1]], &[], &[]);
        push(&mut s, &ctx);
        let (_, question) = needs_input(query(&mut s, this));
        assert!(
            question.contains(&format!("Rivers ({})", ids[0])),
            "{question}"
        );
        assert!(
            question.contains(&format!("Lakes ({})", ids[1])),
            "{question}"
        );
    }

    #[test]
    fn deleted_selection_asks_instead_of_guessing() {
        let (mut s, _dir, ids) = session(&["Rivers", "Rivers"]);
        let features = feature_ids(&s, &ids[0]);
        let ctx = context(&s, &[&ids[0]], &[(&ids[0], features[0])], &[]);
        push(&mut s, &ctx);
        s.remove_layer(&ids[0]).unwrap();
        let removed_at = s.revision();
        s.take_change_events();

        let (field, question) = needs_input(query(
            &mut s,
            json!({"phrase": "this layer", "kind": "layer"}),
        ));
        assert_eq!(field, "layer_id");
        assert!(question.contains("\"Rivers\""), "{question}");
        assert!(question.contains(&ids[0]), "{question}");
        assert!(
            question.contains(&format!("removed at revision {removed_at}")),
            "{question}"
        );
        let (field, _) = needs_input(query(
            &mut s,
            json!({"phrase": "these features", "kind": "feature"}),
        ));
        assert_eq!(field, "feature_ids");
        // The selection no longer holds it; host.selection.get reports it stale.
        let selection = resolved(s.invoke(InvokeRequest::new("host.selection.get", json!({}))));
        assert_eq!(selection["selected_layer_ids"], json!([]));
        assert_eq!(selection["stale"][0]["layer_id"], ids[0]);
        assert_eq!(selection["stale"][0]["last_name"], "Rivers");
        assert_eq!(selection["stale"][0]["removed_at_revision"], removed_at);
        // The removed id can never be a target: the name finds the other.
        let target = resolved(query(
            &mut s,
            json!({"phrase": "the rivers", "kind": "layer", "name": "Rivers"}),
        ));
        assert_eq!(target["layer_id"], ids[1]);
        let card = s.project_card(crate::DEFAULT_CARD_CHARS);
        assert!(card.text.contains("stale layer: Rivers"), "{}", card.text);
        // An undo restores it: no longer stale (but no longer selected).
        s.undo().unwrap();
        s.take_change_events();
        assert!(s.stale_selection().is_empty());
    }

    #[test]
    fn only_this_valley_resolves_selected_features_then_region_constraint_then_asks() {
        let (mut s, _dir, ids) = session(&["Valleys"]);
        let features = feature_ids(&s, &ids[0]);
        let valley = json!({"phrase": "only this valley", "kind": "region"});
        // (1) The selected feature's extent.
        let ctx = context(&s, &[], &[(&ids[0], features[1])], &[]);
        push(&mut s, &ctx);
        let target = resolved(query(&mut s, valley.clone()));
        assert_eq!(target["kind"], "region");
        assert_eq!(target["feature_ids"], json!([features[1]]));
        assert_eq!(target["layer_id"], ids[0]);
        let region: Bbox = serde_json::from_value(target["region"].clone()).unwrap();
        assert!(
            (region.min_x - 2.0).abs() < 1e-6 && (region.max_x - 3.0).abs() < 1e-6,
            "{region:?}"
        );
        // (2) No selection: the active restrict_region constraint.
        let ctx = context(&s, &[], &[], &[]);
        push(&mut s, &ctx);
        let record = constraint(
            &s,
            "restrict_region",
            "only work in the northern valley",
            json!({"min_x": 4, "min_y": 0, "max_x": 5, "max_y": 1}),
        );
        let added = resolved(conformance::invoke_approved(
            &mut s,
            InvokeRequest::new("agent.constraint.add", json!({ "record": record })),
        ));
        let target = resolved(query(&mut s, valley.clone()));
        assert_eq!(target["region"]["min_x"], 4.0);
        assert_eq!(target["label"], "only work in the northern valley");
        // (3) Neither: ask, never the whole view.
        s.remove_constraint(added["id"].as_str().unwrap()).unwrap();
        let (field, question) = needs_input(query(&mut s, valley));
        assert_eq!(field, "region");
        assert!(question.contains("only this valley"), "{question}");
    }

    #[test]
    fn manual_edit_during_inference_is_stale_revision() {
        let (mut s, _dir, ids) = session(&["Rivers", "Lakes"]);
        let ctx = context(&s, &[&ids[0]], &[], &[]);
        push(&mut s, &ctx);
        let r = s.revision();
        let built = json!({"phrase": "this layer", "kind": "layer", "expected_revision": r});
        assert_eq!(resolved(query(&mut s, built.clone()))["layer_id"], ids[0]);
        let lakes_revision = s.layer_revision(&ids[1]).unwrap();
        let rivers_revision = s.layer_revision(&ids[0]).unwrap();
        // The user edits by hand while the model is thinking.
        s.set_change_origin(ChangeOrigin::Manual);
        s.set_layer_opacity(&ids[0], 0.4).unwrap();
        let events = s.take_change_events();
        assert_eq!(events[0].origin, ChangeOrigin::Manual);
        assert_eq!(
            query(&mut s, built),
            Outcome::StaleRevision {
                expected: r,
                actual: r + 1
            }
        );
        // The edited layer at its old revision is stale too...
        assert_eq!(
            query(
                &mut s,
                json!({"phrase": "this layer", "kind": "layer",
                       "expected_layer_revision": rivers_revision}),
            ),
            Outcome::StaleRevision {
                expected: rivers_revision,
                actual: r + 1
            }
        );
        // ...an untouched layer is not.
        let lakes = resolved(query(
            &mut s,
            json!({"phrase": "the lakes", "kind": "layer", "name": "Lakes",
                   "expected_layer_revision": lakes_revision}),
        ));
        assert_eq!(lakes["layer_id"], ids[1]);
        assert_eq!(lakes["revision"], r + 1);
        // The card tells manual edits from agent commits.
        s.set_change_origin(ChangeOrigin::Agent);
        s.set_layer_visibility(&ids[1], false).unwrap();
        s.take_change_events();
        let origins: Vec<ChangeOrigin> =
            s.recent_changes(Some(r)).iter().map(|e| e.origin).collect();
        assert_eq!(origins, [ChangeOrigin::Manual, ChangeOrigin::Agent]);
        let card = s.project_card(crate::DEFAULT_CARD_CHARS);
        assert!(
            card.text.contains(&format!("r{} manual apply", r + 1)),
            "{}",
            card.text
        );
        assert!(
            card.text.contains(&format!("r{} agent apply", r + 2)),
            "{}",
            card.text
        );
    }

    #[test]
    fn previous_variant_resolves_in_this_document_only() {
        let (mut s, _dir, ids) = session(&["Rivers"]);
        let doc = s.document_id().to_string();
        let other = crate::Session::new("Other").document_id().to_string();
        let refs = json!([
            {"label": "Variant A", "kind": "variant", "document_id": doc, "revision": 1, "layer_id": ids[0]},
            {"label": "Variant B", "kind": "variant", "document_id": doc, "revision": 2, "layer_id": ids[0]},
            {"label": "Variant C", "kind": "variant", "document_id": other, "revision": 9},
        ]);
        let target = resolved(query(
            &mut s,
            json!({"phrase": "the previous variant", "kind": "variant", "conversation_refs": refs}),
        ));
        assert_eq!(target["label"], "Variant B");
        assert_eq!(target["document_id"], doc);
        let only_other =
            json!([{"label": "Variant C", "kind": "variant", "document_id": other, "revision": 9}]);
        let (field, question) = needs_input(query(
            &mut s,
            json!({"phrase": "the previous variant", "kind": "variant", "conversation_refs": only_other}),
        ));
        assert_eq!(field, "variant");
        assert!(question.contains("another document"), "{question}");
    }

    #[test]
    fn card_never_drops_locks_constraints_or_selection() {
        let names: Vec<String> = (0..30).map(|i| format!("Layer {i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let (mut s, _dir, ids) = session(&refs);
        s.set_layer_locked(&ids[3], true).unwrap();
        let group = s.group_layers(&[ids[5].clone()], "Basemap").unwrap().id;
        s.set_layer_locked(&group, true).unwrap();
        s.take_change_events();
        let ctx = context(&s, &[&ids[7]], &[], &[]);
        push(&mut s, &ctx);
        s.add_constraint(
            serde_json::from_value(constraint(
                &s,
                "units",
                "use metres",
                json!({"unit": "metres"}),
            ))
            .unwrap(),
        )
        .unwrap();
        let required = |text: &str| {
            for needle in [
                format!("({}) locked", ids[3]),
                format!("({}) locked by group Basemap", ids[5]),
                "\"use metres\"".to_string(),
                format!("layers: Layer 07 ({})", ids[7]),
                "## Warnings".to_string(),
            ] {
                assert!(text.contains(&needle), "{needle:?} missing:\n{text}");
            }
        };
        // A budget below the required sections: they stay, flagged.
        let tiny = s.project_card(200);
        required(&tiny.text);
        assert!(tiny.over_budget);
        assert_eq!(tiny.omitted[0].section, "layers");
        assert_eq!(tiny.omitted[0].shown, 0);
        assert_eq!(tiny.omitted[0].total, 31);
        assert_eq!(
            tiny.omitted[0].next,
            "agent.context.list section=layers page=1 page_size=50"
        );
        // A budget with room for some layers: the rest are paged.
        let some = s.project_card(tiny.chars + 600);
        required(&some.text);
        assert!(!some.over_budget);
        assert!(some.chars <= tiny.chars + 600, "{} > budget", some.chars);
        let layers = some.omitted.iter().find(|o| o.section == "layers").unwrap();
        assert!(layers.shown > 0 && layers.shown < 31, "{layers:?}");
        assert_eq!(
            layers.next,
            format!(
                "agent.context.list section=layers page=2 page_size={}",
                layers.shown
            )
        );
        assert!(
            some.text
                .contains(&format!("... {} more: {}", 31 - layers.shown, layers.next))
        );
        // The default budget (1500 tokens) pages part of a 31-layer tree; a
        // large budget holds all of it.
        let full = s.project_card(crate::DEFAULT_CARD_CHARS);
        required(&full.text);
        assert!(!full.over_budget);
        assert!(full.chars <= crate::DEFAULT_CARD_CHARS);
        assert!(full.estimated_tokens <= crate::CARD_TOKENS);
        let all = s.project_card(16_000);
        assert!(
            all.omitted.iter().all(|o| o.section == "changes"),
            "{:?}",
            all.omitted
        );
        // The card shows the newest changes only and pages the older ones.
        assert_eq!(all.omitted[0].shown, crate::host_context::CARD_CHANGES);
        assert!(all.text.contains(&format!("Layer 29 ({})", ids[29])));
        assert_eq!(
            full.estimated_tokens,
            (full.chars as f64 / crate::CHARS_PER_TOKEN).ceil() as usize
        );
        assert_eq!(
            full,
            s.project_card(crate::DEFAULT_CARD_CHARS),
            "deterministic"
        );
        // Order of sections.
        let at = |h: &str| full.text.find(h).unwrap_or_else(|| panic!("{h}"));
        assert!(at("## View") < at("## Selection"));
        assert!(at("## Selection") < at("## Locks"));
        assert!(at("## Locks") < at("## Constraints"));
        assert!(at("## Constraints") < at("## Warnings"));
        assert!(at("## Warnings") < at("## Jobs"));
        assert!(at("## Jobs") < at("## Layers"));
    }

    /// #508: the model is told which layers are protected from it, a child
    /// of a protected group included, and a staged protection question is
    /// required context with its summary.
    #[test]
    fn card_lists_layers_protected_from_the_assistant_and_their_question() {
        let (mut s, _dir, ids) = session(&["Towns", "Rivers", "Lakes"]);
        s.set_layer_locked(&ids[0], true).unwrap();
        s.set_layer_assistant_protected(&ids[0], true).unwrap();
        let group = s.group_layers(&[ids[1].clone()], "Water").unwrap().id;
        s.set_layer_assistant_protected(&group, true).unwrap();
        s.take_change_events();
        let snap = s.context_snapshot();
        let card = |id: &str| snap.layers.iter().find(|l| l.id == id).unwrap();
        assert!(card(&ids[0]).assistant_protected && card(&ids[0]).locked);
        assert!(card(&ids[1]).assistant_protected, "in a protected group");
        assert!(!card(&ids[1]).locked);
        assert!(!card(&ids[2]).assistant_protected);
        let text = s.project_card(16_000).text;
        let line = |id: &str| {
            text.lines()
                .find(|l| l.contains(&format!("({id}) vector r")))
                .unwrap_or_else(|| panic!("{id} missing:\n{text}"))
                .to_string()
        };
        assert!(
            line(&ids[0]).ends_with(", locked, protected from assistant"),
            "{text}"
        );
        assert!(
            line(&ids[1]).ends_with(", protected from assistant"),
            "{text}"
        );
        assert!(!line(&ids[2]).contains("protected"), "{text}");
        let opacity = InvokeRequest::new(
            "layer.opacity.set",
            json!({"layer_id": ids[1], "opacity": 0.5}),
        );
        assert!(matches!(s.invoke(opacity), Outcome::NeedsApproval { .. }));
        let text = s.project_card(16_000).text;
        assert!(text.contains("## Pending approvals (1)"), "{text}");
        assert!(
            text.contains("layer.opacity.set at revision")
                && text.contains("protected from the assistant"),
            "{text}"
        );
    }

    #[test]
    fn card_keeps_current_pending_approval_when_required_context_exceeds_budget() {
        let mut session = Session::new("Approval context");
        let pending = session.invoke(InvokeRequest::new(
            "agent.constraint.add",
            json!({"record":constraint(&session,"units","use metres",json!({"unit":"metres"}))}),
        ));
        assert!(matches!(pending, Outcome::NeedsApproval { .. }));
        let card = session.project_card(1);
        assert!(card.over_budget);
        assert!(card.text.contains("## Pending approvals (1)"));
        assert!(card.text.contains("agent.constraint.add at revision 0"));
        // A current fact cannot make an earlier revision's decision current.
        session.set_crs("EPSG:4326").unwrap();
        assert!(
            session
                .project_card(1)
                .text
                .contains("## Pending approvals (0)")
        );
    }

    #[test]
    fn foreign_document_at_equal_revision_cannot_inherit_pending_card_decisions() {
        let mut session = Session::new("Original");
        let request = InvokeRequest::new(
            "agent.constraint.add",
            json!({"record":constraint(&session,"units","use metres",json!({"unit":"metres"}))}),
        );
        let Outcome::NeedsApproval { approval_id, .. } = session.invoke(request) else {
            panic!("constraint must require a real user approval");
        };
        assert!(
            session
                .project_card(1)
                .text
                .contains("## Pending approvals (1)")
        );
        let foreign = Session::new("Other UUID, same revision");
        assert_eq!(session.revision(), foreign.revision());
        session
            .load_project_json(&foreign.project_json().unwrap())
            .unwrap();
        assert!(session.pending_approvals().is_empty());
        assert!(session.grant_approval(&approval_id).is_err());
        assert!(
            session
                .project_card(1)
                .text
                .contains("## Pending approvals (0)")
        );
        assert!(
            !session
                .project_card(1)
                .text
                .contains("agent.constraint.add")
        );
    }

    #[test]
    fn context_reports_running_jobs() {
        let (mut s, _dir, _) = session(&["Rivers"]);
        let crate::JobTicket::New(handle) = s
            .register_job(crate::JobSpec::import(
                "data.vector.import",
                crate::JobRequest::default(),
            ))
            .unwrap()
        else {
            panic!("no new job");
        };
        handle.start().unwrap();
        assert!(handle.progress("rows", 3, Some(10)));
        let snapshot = s.context_snapshot();
        // The fixture's own import is a finished `data.vector.import` job
        // (#505): counted, not listed, on the card.
        let live: Vec<_> = snapshot.jobs.iter().filter(|j| !j.finished()).collect();
        assert_eq!(live.len(), 1);
        assert_eq!(snapshot.jobs.len(), 2);
        let job = live[0];
        assert_eq!(job.job_id, handle.id().to_string());
        assert_eq!(
            (job.kind.as_str(), job.state.as_str()),
            ("import", "running")
        );
        assert_eq!((job.done, job.total), (Some(3), Some(10)));
        let card = s.project_card(crate::DEFAULT_CARD_CHARS);
        assert!(card.text.contains("## Jobs (1 running)"), "{}", card.text);
        assert!(
            card.text.contains(&format!(
                "- {} data.vector.import running rows 3/10",
                job.job_id
            )),
            "{}",
            card.text
        );
        let page = resolved(s.invoke(InvokeRequest::new(
            "agent.context.list",
            json!({"section": "jobs"}),
        )));
        assert_eq!(page["total"], 2);
        let items = page["items"].as_array().unwrap();
        assert!(
            items
                .iter()
                .any(|i| i["job_id"] == job.job_id.as_str() && i["state"] == "running"),
            "{page}"
        );
        assert!(card.text.contains("1 finished"), "{}", card.text);
    }

    #[test]
    fn agent_context_get_matches_session() {
        let (mut s, _dir, ids) = session(&["Rivers"]);
        let ctx = context(&s, &[&ids[0]], &[], &[]);
        push(&mut s, &ctx);
        let direct = result_json(&s.project_card(crate::DEFAULT_CARD_CHARS)).unwrap();
        assert_inspect_matches(&mut s, "agent.context.get", json!({}), direct);
        let direct = result_json(&s.project_card(800)).unwrap();
        assert_inspect_matches(
            &mut s,
            "agent.context.get",
            json!({"max_chars": 800}),
            direct,
        );
        conformance::assert_reads_every_argument(
            &mut s,
            "agent.context.get",
            json!({"max_chars": 800}),
        );
        let Outcome::ValidationError { errors } = s.invoke(InvokeRequest::new(
            "agent.context.get",
            json!({"max_chars": 100}),
        )) else {
            panic!("a 100-character card was built");
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/max_chars", "range")
        );
    }

    #[test]
    fn context_list_pages_layers_and_features_deterministically() {
        let (mut s, _dir, ids) = session(&["A", "B", "C", "D", "E"]);
        let list = |s: &mut Session, args: Value| {
            resolved(s.invoke(InvokeRequest::new("agent.context.list", args)))
        };
        let mut seen = Vec::new();
        for page in 1..=3 {
            let p = list(
                &mut s,
                json!({"section": "layers", "page": page, "page_size": 2}),
            );
            assert_eq!(p["total"], 5);
            for item in p["items"].as_array().unwrap() {
                seen.push(item["id"].as_str().unwrap().to_string());
            }
        }
        assert_eq!(seen, ids, "every layer once, in drawing order");
        let args = json!({"section": "layers", "page": 2, "page_size": 2});
        let direct = result_json(
            &s.context_page(ContextPageQuery {
                section: ContextSection::Layers,
                layer_id: None,
                page_id: None,
                page: 2,
                page_size: 2,
            })
            .unwrap(),
        )
        .unwrap();
        assert_inspect_matches(&mut s, "agent.context.list", args, direct);
        // Features of one layer, by feature id, values marked untrusted.
        let features = feature_ids(&s, &ids[0]);
        let first = list(
            &mut s,
            json!({"section": "features", "layer_id": ids[0], "page_size": 2}),
        );
        let second = list(
            &mut s,
            json!({"section": "features", "layer_id": ids[0], "page": 2, "page_size": 2}),
        );
        assert_eq!(first["total"], 3);
        let paged: Vec<i64> = first["items"]
            .as_array()
            .unwrap()
            .iter()
            .chain(second["items"].as_array().unwrap())
            .map(|i| i["feature_id"].as_i64().unwrap())
            .collect();
        assert_eq!(paged, features);
        assert_eq!(first["items"][0]["untrusted"], true);
        assert_eq!(
            first["items"][0]["provenance"]["provenance"],
            "imported_data"
        );
        assert_eq!(first["items"][0]["content"]["name"], "a");
        assert_eq!(
            first,
            list(
                &mut s,
                json!({"section": "features", "layer_id": ids[0], "page_size": 2})
            )
        );
        conformance::assert_reads_every_argument(
            &mut s,
            "agent.context.list",
            // page_id is read for every section; only art and frames use it.
            json!({"section": "features", "layer_id": ids[0], "page_id": "p", "page": 1, "page_size": 2}),
        );
        // Changes, after a drained commit.
        s.set_layer_opacity(&ids[1], 0.5).unwrap();
        s.take_change_events();
        let changes = list(&mut s, json!({"section": "changes", "page_size": 200}));
        let items = changes["items"].as_array().unwrap();
        assert_eq!(changes["total"], items.len());
        assert_eq!(items.last().unwrap()["label"], "Change opacity");
        assert_eq!(items.last().unwrap()["revision"], s.revision());
        // Problems.
        for (args, path, code) in [
            (
                json!({"section": "features"}),
                "/layer_id",
                "missing_required",
            ),
            (json!({"section": "layers", "page": 0}), "/page", "range"),
            (
                json!({"section": "layers", "page_size": 201}),
                "/page_size",
                "range",
            ),
            (json!({"section": "nope"}), "/section", "enum"),
        ] {
            let Outcome::ValidationError { errors } =
                s.invoke(InvokeRequest::new("agent.context.list", args.clone()))
            else {
                panic!("{args} was accepted");
            };
            assert_eq!(
                (errors[0].path.as_str(), errors[0].code.as_str()),
                (path, code),
                "{args}"
            );
        }
    }

    #[test]
    fn constraints_round_trip_json_and_survive_replace() {
        let (mut s, dir, ids) = session(&["Rivers", "Lakes"]);
        let mut record = constraint(
            &s,
            "preserve_manual_labels",
            "keep my labels where I put them",
            Value::Null,
        );
        record["scope"]["layer_ids"] = json!([ids[0]]);
        let added = resolved(conformance::invoke_approved(
            &mut s,
            InvokeRequest::new("agent.constraint.add", json!({"record": record})),
        ));
        let id = added["id"].as_str().unwrap().to_string();
        assert_eq!(id.len(), 36, "a UUID: {id}");
        assert_eq!(added["provenance"]["stated_at_revision"], s.revision());
        assert_eq!(s.revision(), 3, "nothing committed");
        assert!(s.take_change_events().is_empty());
        let direct = result_json(&s.constraints()).unwrap();
        assert_inspect_matches(&mut s, "agent.constraint.list", json!({}), direct);
        conformance::assert_reads_every_argument(
            &mut s,
            "agent.constraint.list",
            json!({"active_only": false}),
        );
        // Revise: deactivate; the same patch again is unchanged.
        let patch = json!({"id": id, "patch": {"active": false}});
        let set = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new("agent.constraint.set", patch.clone()),
        );
        assert_eq!(resolved(set)["active"], false);
        assert_eq!(
            conformance::invoke_approved(
                &mut s,
                InvokeRequest::new("agent.constraint.set", patch.clone())
            ),
            Outcome::Unchanged { revision: 3 }
        );
        conformance::assert_reads_every_argument(&mut s, "agent.constraint.set", patch);
        assert_inspect_matches(&mut s, "agent.constraint.list", json!({}), json!([]));
        s.set_constraint(
            &id,
            crate::ConstraintPatch {
                active: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        // JSON round trip: the text #536 stores.
        let records: Vec<ConstraintRecord> = s.constraints().to_vec();
        let text = serde_json::to_string(&records).unwrap();
        let back: Vec<ConstraintRecord> = serde_json::from_str(&text).unwrap();
        assert_eq!(back, records);
        // Save and reopen: constraints are not in the package; the runtime
        // restores them, and records of another document are dropped.
        let package = dir.path().join("Map.bcarto");
        s.save_package(&package).unwrap();
        let project = std::fs::read_to_string(package.join("project.json")).unwrap();
        assert!(
            !project.contains("keep my labels"),
            "constraints are not document state"
        );
        let mut reopened = Session::open_package(&package).unwrap();
        assert!(reopened.constraints().is_empty());
        let mut foreign = back[0].clone();
        foreign.id = String::new();
        foreign.scope.document_id = Session::new("x").document_id().to_string();
        reopened.replace_constraints([back.clone(), vec![foreign]].concat());
        assert_eq!(reopened.constraints(), back.as_slice());
        // The scoped layer is removed: the scope records it as stale.
        reopened.remove_layer(&ids[0]).unwrap();
        reopened.take_change_events();
        assert!(reopened.constraints()[0].scope.layer_ids.is_empty());
        assert_eq!(
            reopened.constraints()[0].scope.stale_layer_ids,
            [ids[0].clone()]
        );
        // Remove; again is missing_target.
        let remove = json!({"id": id});
        assert_eq!(
            resolved(conformance::invoke_approved(
                &mut reopened,
                InvokeRequest::new("agent.constraint.remove", remove.clone())
            )),
            true
        );
        let Outcome::ValidationError { errors } = conformance::invoke_approved(
            &mut reopened,
            InvokeRequest::new("agent.constraint.remove", remove.clone()),
        ) else {
            panic!("removed twice");
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/id", "missing_target")
        );
        conformance::assert_reads_every_argument(&mut reopened, "agent.constraint.remove", remove);
        let Outcome::ValidationError { errors } = conformance::invoke_approved(
            &mut reopened,
            InvokeRequest::new("agent.constraint.set", json!({"id": "nope", "patch": {}})),
        ) else {
            panic!("an unknown id was revised");
        };
        assert_eq!(errors[0].path, "/id");
        // A palette must be colours.
        let bad = constraint(
            &reopened,
            "maintain_palette",
            "keep these colours",
            json!(["blue"]),
        );
        let Outcome::ValidationError { errors } = conformance::invoke_approved(
            &mut reopened,
            InvokeRequest::new("agent.constraint.add", json!({"record": bad})),
        ) else {
            panic!("a palette of names was accepted");
        };
        assert_eq!(errors[0].path, "/record/value");
    }

    #[test]
    fn constraint_provenance_is_user_only() {
        let (mut s, _dir, _) = session(&["Rivers"]);
        let mut record = constraint(&s, "units", "use metres", json!({"unit": "metres"}));
        record["provenance"]["source"] = json!("agent_inferred");
        let Outcome::ValidationError { errors } = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new("agent.constraint.add", json!({"record": record.clone()})),
        ) else {
            panic!("an agent-inferred constraint was stored");
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/record/provenance/source", "enum")
        );
        assert!(
            serde_json::from_value::<ConstraintRecord>(record).is_err(),
            "no agent value exists"
        );
        assert!(s.constraints().is_empty());
        // Another document's scope.
        let mut record = constraint(&s, "units", "use metres", json!({"unit": "metres"}));
        record["scope"]["document_id"] = json!(Session::new("x").document_id().to_string());
        let Outcome::ValidationError { errors } = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new("agent.constraint.add", json!({"record": record})),
        ) else {
            panic!("another document's constraint was stored");
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/record/scope/document_id", "missing_target")
        );
        let ok = constraint(&s, "units", "use metres", json!({"unit": "metres"}));
        conformance::assert_reads_every_argument(
            &mut s,
            "agent.constraint.add",
            json!({"record": ok}),
        );
        assert_eq!(s.constraints().len(), 1);
    }
}
