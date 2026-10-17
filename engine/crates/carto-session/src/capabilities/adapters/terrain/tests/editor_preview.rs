//! Actual controlled editor dispatch shares the native Command, without using
//! a native gesture as unpublished scratch state.
use super::*;
use std::time::Duration;

const ROW: &str = "terrain.editor.preview";
#[derive(Clone, Copy, Debug)]
enum Entry {
    Invoke,
    Prepare,
}
impl Entry {
    fn call(
        self,
        s: &mut Session,
        run: &crate::AgentRunControl,
        request: InvokeRequest,
    ) -> Outcome {
        match self {
            Self::Invoke => s.invoke_agent_controlled(run, request),
            Self::Prepare => match s.prepare_agent_invocation(run, request) {
                crate::PreparedInvocation::Complete(reply) => reply.outcome().clone(),
                _ => panic!("editor candidates commit synchronously"),
            },
        }
    }
}
fn run(s: &Session) -> crate::AgentRunControl {
    s.begin_agent_run(&s.document_id().to_string()).unwrap()
}
fn request(s: &Session, id: &str) -> InvokeRequest {
    InvokeRequest::new(ROW, json!({"layer_id":id,"pipeline":turned(s,id)}))
}
fn native_preview(s: &mut Session, id: &str) -> TerrainEditToken {
    let original = s.capture_terrain_editor_baseline(id).unwrap();
    s.set_terrain_compare_original(&original, true).unwrap();
    let token = s.begin_terrain_edit(id).unwrap();
    let mut pipeline = turned(s, id);
    pipeline["nodes"][0]["operation"]["azimuth_deg"] = json!(270.0);
    s.preview_terrain_candidate(token, serde_json::from_value(pipeline).unwrap(), 40_000.0)
        .unwrap();
    token
}
struct State {
    project: String,
    undo: Option<String>,
    redo: Option<String>,
    generation: u64,
    preview: Option<TerrainDocument>,
    comparison: bool,
}
impl State {
    fn capture(s: &mut Session, id: &str, token: TerrainEditToken) -> Self {
        s.take_change_events();
        Self {
            project: s.project_json().unwrap(),
            undo: s.undo_label().map(str::to_owned),
            redo: s.redo_label().map(str::to_owned),
            generation: s.terrain_generation(),
            preview: s.terrain_preview(token).ok(),
            comparison: s.terrain_comparing_original(id).unwrap(),
        }
    }
    fn assert_preserved(&self, s: &mut Session, id: &str, token: TerrainEditToken) {
        assert_eq!(s.project_json().unwrap(), self.project);
        assert_eq!(s.undo_label(), self.undo.as_deref());
        assert_eq!(s.redo_label(), self.redo.as_deref());
        assert_eq!(s.terrain_generation(), self.generation);
        assert_eq!(s.terrain_preview(token).ok(), self.preview);
        assert_eq!(s.terrain_comparing_original(id).unwrap(), self.comparison);
        assert!(s.take_change_events().is_empty());
    }
}

#[test]
fn controlled_editor_candidate_commits_once_through_both_entry_points() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for override_scale in [None, Some(50_000.0)] {
            let (_dir, mut s, id) = terrain_session();
            s.set_terrain_settings(
                &id,
                TerrainSettings {
                    map_scale_denominator: 36_000.0,
                },
            )
            .unwrap();
            let before = s.terrain_document(&id).unwrap();
            let revision = s.revision();
            let token = native_preview(&mut s, &id);
            s.take_change_events();
            let run = run(&s);
            let mut req = request(&s, &id);
            if let Some(scale) = override_scale {
                req.arguments["map_scale_denominator"] = json!(scale);
            }
            assert_eq!(result(entry.call(&mut s, &run, req.clone())), json!(true));
            let after = s.terrain_document(&id).unwrap();
            assert_eq!(
                after.map_scale_denominator,
                Some(override_scale.unwrap_or(36_000.0))
            );
            assert_eq!(s.revision(), revision + 1);
            assert_eq!(s.take_change_events().len(), 1);
            assert!(s.terrain_preview(token).is_err());
            assert!(!s.terrain_comparing_original(&id).unwrap());
            s.undo().unwrap();
            assert_eq!(s.terrain_document(&id).unwrap(), before);
            s.redo().unwrap();
            assert_eq!(s.terrain_document(&id).unwrap(), after);
            // Compare the actual durable result to the unchanged native path,
            // using the same source and durable node IDs rather than mocks.
            s.undo().unwrap();
            let pipeline = serde_json::from_value(req.arguments["pipeline"].clone()).unwrap();
            if let Some(scale) = override_scale {
                let edit = s.begin_terrain_edit(&id).unwrap();
                s.preview_terrain_candidate(edit, pipeline, scale).unwrap();
                assert!(s.commit_terrain_edit(edit).unwrap());
            } else {
                assert!(s.set_terrain_editor_pipeline(&id, pipeline).unwrap());
            }
            assert_eq!(s.terrain_document(&id).unwrap(), after);
            // Stop after accepted publication keeps the factual success.
            assert!(run.stop());
            assert_eq!(s.terrain_document(&id).unwrap(), after);
        }
    }
}

#[test]
fn controlled_editor_refusals_and_noops_preserve_native_preview() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for invalid in [false, true] {
            let (_dir, mut s, id) = terrain_session();
            let token = native_preview(&mut s, &id);
            let before = State::capture(&mut s, &id, token);
            let run = run(&s);
            let mut req =
                InvokeRequest::new(ROW, json!({"layer_id":id,"pipeline":pipeline_json(&s,&id)}));
            if invalid {
                req.arguments["pipeline"]["nodes"] = json!([]);
            }
            let outcome = entry.call(&mut s, &run, req);
            assert!(
                if invalid {
                    matches!(
                        outcome,
                        Outcome::ValidationError { .. } | Outcome::Failed { .. }
                    )
                } else {
                    matches!(outcome, Outcome::Unchanged { .. })
                },
                "{outcome:?}"
            );
            before.assert_preserved(&mut s, &id, token);
        }
    }
}

#[test]
fn controlled_editor_stop_and_close_after_preparation_preserve_native_preview() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for close in [false, true] {
            let (_dir, mut s, id) = terrain_session();
            let token = native_preview(&mut s, &id);
            let before = State::capture(&mut s, &id, token);
            let run = run(&s);
            let document = s.agent_document_control();
            let req = request(&s, &id);
            let (entered, reached) = mpsc::channel();
            let (release, receiver) = mpsc::channel();
            s.terrain_job_before_publication =
                Some(Arc::new(crate::jobs::TerrainJobPublicationGate {
                    entered,
                    release: Mutex::new(receiver),
                }));
            let outcome = std::thread::scope(|scope| {
                let task = scope.spawn(|| entry.call(&mut s, &run, req));
                reached
                    .recv_timeout(Duration::from_secs(30))
                    .expect("candidate prepared before History admission");
                if close {
                    document.invalidate();
                } else {
                    assert!(run.stop());
                }
                release.send(()).unwrap();
                task.join().unwrap()
            });
            assert!(matches!(outcome, Outcome::Cancelled { .. }), "{outcome:?}");
            before.assert_preserved(&mut s, &id, token);
        }
    }
}

#[test]
fn controlled_editor_candidate_obeys_run_scope_and_mutation_guards() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for refusal in [
            "stop",
            "stale",
            "close",
            "foreign",
            "scope",
            "preview",
            "locked",
            "group",
            "readonly",
            "constraint",
            "preview_constraints",
        ] {
            let (_dir, mut s, id) = terrain_session();
            let token = native_preview(&mut s, &id);
            let candidate = s.terrain_preview(token).unwrap();
            let mut run = run(&s);
            let mut req = request(&s, &id);
            let mut group = None;
            match refusal {
                "stop" => {
                    run.stop();
                }
                "stale" => req.expected_revision = Some(s.revision() - 1),
                "close" => s.agent_document_control().invalidate(),
                "foreign" => run = self::run(&Session::new("Foreign")),
                "scope" | "preview" => {
                    run = s
                        .begin_agent_run_scoped(
                            &s.document_id().to_string(),
                            Some(vec!["layer.tree.list".into()]),
                            refusal == "scope",
                        )
                        .unwrap()
                }
                "locked" => {
                    s.set_layer_locked(&id, true).unwrap();
                }
                "group" => {
                    let parent = s
                        .group_layers(std::slice::from_ref(&id), "Locked parent")
                        .unwrap()
                        .id;
                    s.set_layer_locked(&parent, true).unwrap();
                    group = Some(parent);
                }
                "readonly" => s.set_terrain_edit_permission(false),
                "constraint" | "preview_constraints" => {
                    let constraint = serde_json::from_value(json!({"id":"","kind":"restrict_region","text":"Keep other terrain unchanged",
                        "scope":{"document_id":s.document_id().to_string(),"layer_ids":[id],"region":{"min_x":0,"min_y":0,"max_x":1,"max_y":1}},
                        "provenance":{"source":"user_explicit","event_id":1},"lifetime":{"kind":"until_revoked"},"active":true})).unwrap();
                    s.add_constraint(constraint).unwrap();
                    if refusal == "preview_constraints" {
                        run = s
                            .begin_agent_run_scoped(
                                &s.document_id().to_string(),
                                Some(vec![ROW.into()]),
                                true,
                            )
                            .unwrap();
                    }
                }
                _ => unreachable!(),
            }
            let before = State::capture(&mut s, &id, token);
            let outcome = entry.call(&mut s, &run, req);
            assert!(
                match refusal {
                    "stop" => matches!(outcome, Outcome::Cancelled { .. }),
                    "stale" => matches!(outcome, Outcome::StaleRevision { .. }),
                    "preview_constraints" =>
                        matches!(outcome, Outcome::Unavailable { ref state, .. } if state == "preview-active-constraints"),
                    "scope" | "preview" =>
                        matches!(outcome, Outcome::Unavailable { ref state, .. } if state == "outside-interactive-preview"),
                    _ => matches!(outcome, Outcome::Denied { .. }),
                },
                "{entry:?} {refusal}: {outcome:?}"
            );
            before.assert_preserved(&mut s, &id, token);
            // Manual locking/read-only transitions already retire their native
            // gestures. Refused dispatch must not change that established state.
            if refusal == "locked" {
                s.set_layer_locked(&id, false).unwrap();
            }
            if let Some(parent) = group {
                s.set_layer_locked(&parent, false).unwrap();
            }
            if refusal == "readonly" {
                s.set_terrain_edit_permission(true);
            }
            if matches!(refusal, "locked" | "group" | "readonly") {
                assert!(s.terrain_preview(token).is_err());
            } else {
                assert_eq!(s.terrain_preview(token).unwrap(), candidate);
            }
        }
    }
}
