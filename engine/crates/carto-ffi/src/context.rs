//! Shared document context through the FFI (#323): the app pushes its
//! host context (selection, view, canvas size) on every change, and reads
//! the snapshot and the project card. JSON text, as `capability.rs` passes
//! outcomes: Swift encodes `HostContextPayload` with the Rust field names.
//! Constraints and reference resolution go through `Engine.invoke` only.

use carto_session::HostContext;

use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    /// Host-only eval turn (#331). Convert through the shared schema and fill
    /// document identity/revision under the same lock as actual publication.
    /// This is trusted scripted user input, never a model tool or policy grant.
    pub fn set_eval_host_context_record(&self, json: String) -> Result<String, EngineError> {
        let record: carto_core::eval::HostContextRecord = serde_json::from_str(&json)
            .map_err(|e| EngineError::Failed(format!("not an eval host context: {e}")))?;
        if record.document_id.is_some() {
            return Err(EngineError::Failed(
                "An eval host context leaves document_id to the actual session".into(),
            ));
        }
        self.with(|s| {
            let context = carto_session::eval::host_context_from_record(
                &record,
                &s.document_id().to_string(),
                s.revision(),
            )
            .map_err(|report| {
                carto_session::SessionError::Other(format!("Invalid eval host context: {report:?}"))
            })?;
            let expected = context.revision;
            Ok(s.set_native_host_context(context, expected).to_json())
        })
    }

    /// Store the host context (`schemas/context.schema.json#/$defs/HostContext`).
    /// Fails for JSON that is not one, or for another document's context.
    /// Commits nothing and emits no change event.
    pub fn set_host_context(&self, json: String) -> Result<(), EngineError> {
        let context: HostContext = serde_json::from_str(&json)
            .map_err(|e| EngineError::Failed(format!("not a host context: {e}")))?;
        self.with(|s| s.set_host_context(context))
    }

    /// Publish an admitted native selection with its frozen document/revision.
    pub fn set_native_host_context(
        &self,
        json: String,
        expected_revision: u64,
    ) -> Result<String, EngineError> {
        let context: HostContext = serde_json::from_str(&json)
            .map_err(|e| EngineError::Failed(format!("not a host context: {e}")))?;
        self.with(|s| {
            Ok(s.set_native_host_context(context, expected_revision)
                .to_json())
        })
    }

    /// The host context last pushed (stale ids removed), or `None`.
    pub fn host_context_json(&self) -> Option<String> {
        self.with_infallible(|s| s.host_context().and_then(|h| serde_json::to_string(h).ok()))
    }

    /// The context snapshot (`#/$defs/ContextSnapshot`).
    pub fn context_snapshot_json(&self) -> String {
        self.with_infallible(|s| serde_json::to_string(&s.context_snapshot()).unwrap_or_default())
    }

    /// The project card within `max_chars` characters (`#/$defs/ProjectCard`).
    pub fn project_card_json(&self, max_chars: u32) -> String {
        self.with_infallible(|s| {
            serde_json::to_string(&s.project_card(max_chars as usize)).unwrap_or_default()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use crate::{ChangeEvent, ChangeObserver, Engine};

    #[derive(Default)]
    struct Events(Mutex<Vec<ChangeEvent>>);

    impl ChangeObserver for Events {
        fn document_changed(&self, event: ChangeEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    fn outcome(text: &str) -> Value {
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    /// Uses the same Engine.open_package replacement as native Revert. The
    /// constraint fact survives; a layer that only existed after Save does not
    /// remain a selected or enforceable target in the restored document.
    #[test]
    fn same_document_reopen_preserves_constraints_context_and_change_ring() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let source = path.to_string_lossy().into_owned();
        let saved = engine
            .import_vector(source.clone(), Some("Saved".into()))
            .unwrap()
            .id;
        let package = dir.path().join("Map.bcarto").to_string_lossy().into_owned();
        engine.save_package(package.clone()).unwrap();
        let unsaved = engine
            .import_vector(source, Some("Unsaved".into()))
            .unwrap()
            .id;
        let document = engine.document_id();
        let record = serde_json::from_value(json!({
            "kind":"preserve_manual_labels", "text":"keep my placements", "active":true,
            "scope":{"document_id":document,"layer_ids":[saved,unsaved]},
            "provenance":{"source":"user_explicit","event_id":7},
            "lifetime":{"kind":"until_revoked"}
        }))
        .unwrap();
        let record = engine
            .with(|session| session.add_constraint(record))
            .unwrap();
        engine
            .set_host_context(
                json!({
                    "document_id":document, "revision":engine.revision(),
                    "selected_layer_ids":[saved,unsaved], "selected_feature_ids":[[unsaved,0]],
                    "selected_label_ids":[],
                    "view_extent":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},
                    "canvas_size":[640,480]
                })
                .to_string(),
            )
            .unwrap();
        engine.set_layer_opacity(saved.clone(), 0.5).unwrap();
        let before: Value = serde_json::from_str(&engine.context_snapshot_json()).unwrap();
        let old_revision = engine.revision();
        // A failed load must keep even the unsaved context intact.
        assert!(
            engine
                .open_package(dir.path().join("missing").to_string_lossy().into_owned())
                .is_err()
        );
        assert_eq!(
            serde_json::from_str::<Value>(&engine.context_snapshot_json()).unwrap(),
            before
        );

        engine.open_package(package.clone()).unwrap();
        assert_eq!(engine.document_id(), document);
        assert!(engine.revision() > old_revision);
        let listed = outcome(
            &engine
                .invoke("agent.constraint.list".into(), "{}".into(), None, None)
                .unwrap(),
        );
        assert_eq!(listed["result"][0]["id"], record.id);
        assert_eq!(listed["result"][0]["scope"]["layer_ids"], json!([saved]));
        assert_eq!(
            listed["result"][0]["scope"]["stale_layer_ids"],
            json!([unsaved])
        );
        assert_eq!(listed["result"][0]["provenance"]["event_id"], 7);
        let restored: Value = serde_json::from_str(&engine.context_snapshot_json()).unwrap();
        assert_eq!(restored["host"]["selected_layer_ids"], json!([saved]));
        assert_eq!(restored["host"]["selected_feature_ids"], json!([]));
        assert_eq!(restored["host_is_stale"], true);
        let stale = restored["selection"]["stale"].as_array().unwrap();
        assert_eq!(stale.len(), 2);
        assert!(stale.iter().all(|reference| {
            reference["layer_id"] == unsaved
                && reference["last_name"] == "Unsaved"
                && reference["removed_at_revision"] == engine.revision()
        }));
        let changes = restored["recent_changes"].as_array().unwrap();
        assert!(changes.starts_with(before["recent_changes"].as_array().unwrap()));
        assert_eq!(
            changes.len(),
            before["recent_changes"].as_array().unwrap().len() + 1
        );

        // Repeating Revert preserves a single record and its stale target.
        engine.open_package(package).unwrap();
        assert_eq!(engine.with(|s| Ok(s.constraints().len())).unwrap(), 1);
        let again: Value = serde_json::from_str(&engine.context_snapshot_json()).unwrap();
        assert_eq!(again["selection"]["stale"], restored["selection"]["stale"]);
        let other = Engine::new();
        let other_package = dir
            .path()
            .join("Other.bcarto")
            .to_string_lossy()
            .into_owned();
        other.save_package(other_package.clone()).unwrap();
        engine.open_package(other_package).unwrap();
        assert!(engine.host_context_json().is_none());
        assert_eq!(engine.with(|s| Ok(s.constraints().len())).unwrap(), 0);
        let fresh: Value = serde_json::from_str(&engine.context_snapshot_json()).unwrap();
        assert_eq!(fresh["recent_changes"], json!([]));
    }

    #[test]
    fn json_replacement_preserves_same_document_constraints_and_clears_foreign_context() {
        let engine = Engine::new();
        let record = serde_json::from_value(json!({
            "kind":"units", "text":"use metres", "value":{"unit":"metres"}, "active":true,
            "scope":{"document_id":engine.document_id()},
            "provenance":{"source":"user_explicit","event_id":7},
            "lifetime":{"kind":"until_revoked"}
        }))
        .unwrap();
        let record = engine
            .with(|session| session.add_constraint(record))
            .unwrap();
        engine
            .load_project_json(engine.project_json().unwrap())
            .unwrap();
        assert_eq!(
            engine.with(|s| Ok(s.constraints().to_vec())).unwrap(),
            vec![record]
        );
        engine
            .load_project_json(Engine::new().project_json().unwrap())
            .unwrap();
        assert!(engine.with(|s| Ok(s.constraints().is_empty())).unwrap());
    }

    #[test]
    fn eval_context_uses_actual_identity_and_refuses_stale_or_injected_records() {
        let engine = Engine::new();
        let record = json!({
            "view_extent":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},
            "canvas_size":[640,480]
        });
        let accepted = outcome(
            &engine
                .set_eval_host_context_record(record.to_string())
                .unwrap(),
        );
        assert_eq!(accepted["outcome"], "success");
        let actual: Value = serde_json::from_str(&engine.host_context_json().unwrap()).unwrap();
        assert_eq!(actual["document_id"], engine.document_id());
        assert_eq!(actual["revision"], engine.revision());
        let before = engine.host_context_json();
        for invalid in [
            json!({"document_id":engine.document_id(),"view_extent":record["view_extent"],"canvas_size":[640,480]}),
            json!({"view_extent":record["view_extent"],"canvas_size":[0,480]}),
            json!({"view_extent":record["view_extent"],"canvas_size":[640,480],"approval_id":"injected"}),
        ] {
            assert!(
                engine
                    .set_eval_host_context_record(invalid.to_string())
                    .is_err()
            );
            assert_eq!(engine.host_context_json(), before);
        }
        engine.set_crs("EPSG:4326".into()).unwrap();
        let mut stale = record;
        stale["revision"] = json!(0);
        let refused = outcome(
            &engine
                .set_eval_host_context_record(stale.to_string())
                .unwrap(),
        );
        assert_eq!(refused["outcome"], "stale_revision");
        assert_eq!(engine.host_context_json(), before);
    }

    /// The pushed context reaches `host.selection.get`; observing changes
    /// through `invoke` drains nothing, so the observer still sees each
    /// event exactly once.
    #[test]
    fn host_context_reaches_invoke_and_observe_leaves_the_observer_its_events() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("square.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let events = Arc::new(Events::default());
        engine.set_change_observer(Some(events.clone()));
        let layer = engine
            .import_vector(path.to_string_lossy().into_owned(), Some("Square".into()))
            .unwrap()
            .id;
        assert!(engine.host_context_json().is_none());
        let context = json!({
            "document_id": engine.document_id(),
            "revision": engine.revision(),
            "selected_layer_ids": [layer],
            "selected_feature_ids": [[layer, 0]],
            "selected_label_ids": [],
            "view_extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 1.0, "max_y": 1.0},
            "canvas_size": [640, 480],
        });
        engine.set_host_context(context.to_string()).unwrap();
        let back: Value = serde_json::from_str(&engine.host_context_json().unwrap()).unwrap();
        assert_eq!(back, context);
        let selection = outcome(
            &engine
                .invoke("host.selection.get".into(), "{}".into(), None, None)
                .unwrap(),
        );
        assert_eq!(selection["outcome"], "success");
        assert_eq!(selection["result"]["selected_layer_ids"], json!([layer]));
        // Another document's context and malformed JSON are refused.
        let mut other = context.clone();
        other["document_id"] = json!(Engine::new().document_id());
        assert!(engine.set_host_context(other.to_string()).is_err());
        assert!(engine.set_host_context("{}".into()).is_err());

        engine.set_layer_opacity(layer.clone(), 0.5).unwrap();
        let seen = |events: &Events| events.0.lock().unwrap().len();
        assert_eq!(seen(&events), 2, "the import and the opacity change");
        for _ in 0..2 {
            let observed = outcome(
                &engine
                    .invoke("document.changes.observe".into(), "{}".into(), None, None)
                    .unwrap(),
            );
            assert_eq!(observed["result"].as_array().unwrap().len(), 2);
        }
        assert_eq!(seen(&events), 2, "observing redelivers nothing");
        let snapshot: Value = serde_json::from_str(&engine.context_snapshot_json()).unwrap();
        assert_eq!(snapshot["selection"]["layers"][0]["id"], json!(layer));
        assert_eq!(snapshot["host_is_stale"], true);
        assert_eq!(snapshot["recent_changes"].as_array().unwrap().len(), 2);
        let card: Value = serde_json::from_str(&engine.project_card_json(2175)).unwrap();
        assert!(card["text"].as_str().unwrap().contains(&layer));
        assert!(card["chars"].as_u64().unwrap() <= 2175);
        // The context is not document state: no revision moved.
        assert_eq!(engine.revision(), 2);
    }

    /// #849: the Layout canvas pushes its selected artwork as
    /// `selected_art_ids`; the engine keeps it, prints it on the card and
    /// drops an id when its node is removed.
    #[test]
    fn host_context_carries_selected_art_ids_through_the_ffi() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let add = |name: &str| -> String {
            let r: Value = serde_json::from_str(
                &engine
                    .art_add_rect(
                        page_id.clone(),
                        json!({"name": name, "at_pt": [10.0, 10.0], "size_pt": [20.0, 20.0]})
                            .to_string(),
                    )
                    .unwrap(),
            )
            .unwrap();
            r["node"]["id"].as_str().unwrap().to_string()
        };
        let (a, b) = (add("Box A"), add("Box B"));
        let context = json!({
            "document_id": engine.document_id(), "revision": engine.revision(),
            "selected_layer_ids": [], "selected_feature_ids": [], "selected_label_ids": [],
            "selected_art_ids": [a, b],
            "view_extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 1.0, "max_y": 1.0},
            "canvas_size": [640, 480],
        });
        engine.set_host_context(context.to_string()).unwrap();
        let back: Value = serde_json::from_str(&engine.host_context_json().unwrap()).unwrap();
        assert_eq!(back, context);
        let card: Value = serde_json::from_str(&engine.project_card_json(2175)).unwrap();
        let text = card["text"].as_str().unwrap();
        assert!(
            text.contains(&format!("art: Box A ({a}), Box B ({b})")),
            "{text}"
        );

        assert_eq!(engine.art_remove(vec![a.clone()]).unwrap(), 1);
        let back: Value = serde_json::from_str(&engine.host_context_json().unwrap()).unwrap();
        assert_eq!(back["selected_art_ids"], json!([b]));
    }

    /// #911: the Layout workspace pushes the page it shows and a text
    /// node's selected characters; both round-trip through the FFI, the
    /// card names the text by id with its range, and a removed page drops
    /// `active_page_id`.
    #[test]
    fn host_context_round_trips_active_page_id_and_text_range() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"name": "Poster", "size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let text: Value = serde_json::from_str(
            &engine
                .art_add_text(
                    page_id.clone(),
                    json!({"name": "Title", "at_pt": [40.0, 60.0], "content": "Larkspur Range",
                           "font": {"family": "Helvetica", "size_pt": 24.0}})
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let title = text["node"]["id"].as_str().unwrap().to_string();
        let context = json!({
            "document_id": engine.document_id(), "revision": engine.revision(),
            "selected_layer_ids": [], "selected_feature_ids": [], "selected_label_ids": [],
            "selected_art_ids": [title],
            "active_page_id": page_id,
            "selected_text_range": {"art_id": title, "start": 0, "end": 8},
            "view_extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 1.0, "max_y": 1.0},
            "canvas_size": [640, 480],
        });
        engine.set_host_context(context.to_string()).unwrap();
        let back: Value = serde_json::from_str(&engine.host_context_json().unwrap()).unwrap();
        assert_eq!(back, context);
        let snapshot: Value = serde_json::from_str(&engine.context_snapshot_json()).unwrap();
        assert_eq!(snapshot["page"]["id"], json!(page_id));
        assert_eq!(snapshot["page"]["active"], true);
        assert_eq!(snapshot["selection"]["art"][0]["selected_text"], "Larkspur");
        let card: Value = serde_json::from_str(&engine.project_card_json(2175)).unwrap();
        let text = card["text"].as_str().unwrap();
        assert!(
            text.contains(&format!(
                "- text Title ({title}), text range 0..8 \"Larkspur\""
            )),
            "{text}"
        );

        engine.page_remove(page_id).unwrap();
        let back: Value = serde_json::from_str(&engine.host_context_json().unwrap()).unwrap();
        assert!(back.get("active_page_id").is_none(), "{back}");
        assert!(back.get("selected_text_range").is_none(), "{back}");
    }
}
