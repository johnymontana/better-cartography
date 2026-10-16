//! Positive and refused calls use the actual controlled dispatcher and shared
//! comparison/render/job controllers. Fixture construction grants no dispatch bypass.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

const CEILING: Duration = Duration::from_secs(30);
const ROWS: [&str; 4] = [
    "terrain.compare.toggle",
    "terrain.render.cancel",
    "terrain.render.retry",
    "terrain.operation.cancel",
];
#[derive(Clone, Copy, Debug)]
enum Entry {
    Invoke,
    Prepare,
}
impl Entry {
    fn call(
        self,
        session: &mut Session,
        run: &crate::AgentRunControl,
        request: InvokeRequest,
    ) -> Outcome {
        match self {
            Self::Invoke => session.invoke_agent_controlled(run, request),
            Self::Prepare => match session.prepare_agent_invocation(run, request) {
                crate::PreparedInvocation::Complete(reply) => reply.outcome().clone(),
                _ => panic!("terrain controls finish synchronously"),
            },
        }
    }
}
fn run(session: &Session) -> crate::AgentRunControl {
    session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap()
}
fn render(session: &mut Session) -> String {
    session
        .synchronize_terrain_scene(TerrainQuality::Final)
        .unwrap();
    session.terrain_render_status()[0].request_id.clone()
}
fn owned_job(
    session: &Session,
    run: &crate::AgentRunControl,
    count: Arc<AtomicUsize>,
) -> crate::JobHandle {
    let spec =
        JobSpec::import("terrain.layer.import", JobRequest::default()).on_cancel(move || {
            count.fetch_add(1, Ordering::AcqRel);
        });
    let JobTicket::New(handle) = session.jobs().register_for_agent(spec, run).unwrap() else {
        panic!("new actual registration")
    };
    handle
}
fn gate(session: &mut Session) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (entered, reached) = mpsc::channel();
    let (release, receiver) = mpsc::channel();
    session.terrain_job_before_publication =
        Some(Arc::new(crate::jobs::TerrainJobPublicationGate {
            entered,
            release: Mutex::new(receiver),
        }));
    (reached, release)
}

#[test]
fn controlled_terrain_controls_run_through_both_entry_points_without_document_edits() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        let (_dir, mut session, id) = terrain_session();
        let run = run(&session);
        render(&mut session);
        session.take_change_events();
        let before = session.project_json().unwrap();
        let undo = session.can_undo();
        let redo = session.can_redo();
        assert_eq!(
            result(entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[0], json!({"layer_id":id,"enabled":true}))
            )),
            json!(true)
        );
        assert!(session.terrain_comparing_original(&id).unwrap());
        assert!(matches!(
            entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[0], json!({"layer_id":id,"enabled":true}))
            ),
            Outcome::Unchanged { .. }
        ));
        assert_eq!(
            result(entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[0], json!({"layer_id":id,"enabled":false}))
            )),
            json!(true)
        );
        assert!(!session.terrain_comparing_original(&id).unwrap());
        // Comparison may invalidate the old model request; use the actual new identity.
        let request = render(&mut session);
        assert_eq!(
            result(entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[1], json!({"layer_id":id,"request_id":request}))
            )),
            json!(true)
        );
        let status = &session.terrain_render_status()[0];
        assert_eq!(
            status.stage,
            crate::terrain_render::TerrainRenderStage::Cancelled
        );
        let request = status.request_id.clone();
        assert_eq!(
            result(entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[2], json!({"layer_id":id,"request_id":request}))
            )),
            json!(true)
        );
        assert_ne!(
            session.terrain_render_status()[0].stage,
            crate::terrain_render::TerrainRenderStage::Cancelled
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let handle = owned_job(&session, &run, calls.clone());
        handle.start().unwrap();
        let job = handle.id().to_string();
        assert_eq!(
            result(entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[3], json!({"job_id":job}))
            )),
            json!({"job_id":job,"acknowledged":true})
        );
        assert_eq!(
            session.job_record(&job).unwrap().state,
            JobState::Cancelling
        );
        assert_eq!(calls.load(Ordering::Acquire), 1);
        assert!(
            session
                .jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .contains(&job)
        );
        assert!(matches!(
            handle.finish::<()>(Err(crate::SessionError::Cancelled), Vec::new(), None),
            Err(crate::SessionError::Cancelled)
        ));
        assert_eq!(session.job_record(&job).unwrap().state, JobState::Cancelled);
        assert!(
            !session
                .jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .contains(&job)
        );
        assert_eq!(
            result(entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[3], json!({"job_id":job}))
            ))["acknowledged"],
            false
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.can_undo(), undo);
        assert_eq!(session.can_redo(), redo);
        assert!(session.take_change_events().is_empty());
        assert!(
            matches!(entry.call(&mut session, &run, InvokeRequest::new("agent.eval_fixture.run", json!({
                        "recipe": {"schema_version":1,"id":"blocked","package":"fixtures/blocked.bcarto",
                            "steps":[{"op":"new","name":"Blocked","crs":"EPSG:3857"}],"project_sha256":"0".repeat(64)},
                        "out":_dir.path().join("must-not-publish")
                    }))), Outcome::Unavailable { ref state, .. } if state == "pending-adapter")
        );
    }
}

#[test]
fn controlled_terrain_controls_refuse_stopped_stale_closed_foreign_and_preview_calls() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for row in ROWS {
            for refusal in ["stop", "stale", "close", "foreign", "preview"] {
                let (_dir, mut session, id) = terrain_session();
                let request = render(&mut session);
                let mut run = run(&session);
                let count = Arc::new(AtomicUsize::new(0));
                // An unowned running fixture must remain untouched by rejected calls.
                let JobTicket::New(handle) = session
                    .register_job(
                        JobSpec::import("terrain.layer.import", JobRequest::default()).on_cancel({
                            let count = count.clone();
                            move || {
                                count.fetch_add(1, Ordering::AcqRel);
                            }
                        }),
                    )
                    .unwrap()
                else {
                    panic!("new actual job")
                };
                handle.start().unwrap();
                let args = match row {
                    "terrain.compare.toggle" => json!({"layer_id":id,"enabled":true}),
                    "terrain.operation.cancel" => json!({"job_id":handle.id()}),
                    _ => json!({"layer_id":id,"request_id":request}),
                };
                let mut invocation = InvokeRequest::new(row, args);
                match refusal {
                    "stop" => {
                        run.stop();
                    }
                    "stale" => invocation.expected_revision = Some(session.revision() + 1),
                    "close" => session.agent_document_control().invalidate(),
                    "foreign" => {
                        let other = Session::new("other");
                        run = run_other(&other);
                    }
                    "preview" => {
                        run = session
                            .begin_agent_run_scoped(
                                &session.document_id().to_string(),
                                Some(vec!["layer.tree.list".into()]),
                                true,
                            )
                            .unwrap()
                    }
                    _ => unreachable!(),
                }
                let before = session.project_json().unwrap();
                let statuses = session.terrain_render_status();
                let result = entry.call(&mut session, &run, invocation);
                assert!(
                    !matches!(result, Outcome::Success { .. } | Outcome::Unchanged { .. }),
                    "{entry:?}/{row}/{refusal}: {result:?}"
                );
                assert_eq!(session.project_json().unwrap(), before);
                assert_eq!(
                    result_json(&session.terrain_render_status()).unwrap(),
                    result_json(&statuses).unwrap()
                );
                assert!(!session.terrain_comparing_original(&id).unwrap());
                assert!(session.terrain_comparison_baseline(&id).is_none());
                assert_eq!(
                    session.job_record(handle.id().as_str()).unwrap().state,
                    JobState::Running
                );
                assert_eq!(count.load(Ordering::Acquire), 0);
                drop(handle);
            }
        }
    }
}
fn run_other(session: &Session) -> crate::AgentRunControl {
    run(session)
}

#[test]
fn controlled_comparison_and_render_refuse_stop_and_entered_close_at_final_publication() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for row in &ROWS[..3] {
            for close in [false, true] {
                let (_dir, mut session, id) = terrain_session();
                let request = render(&mut session);
                let run = run(&session);
                let document = session.agent_document_control();
                let before = session.project_json().unwrap();
                let statuses = session.terrain_render_status();
                let args = if *row == ROWS[0] {
                    json!({"layer_id":id,"enabled":true})
                } else {
                    json!({"layer_id":id,"request_id":request})
                };
                let (reached, release) = gate(&mut session);
                let outcome = std::thread::scope(|scope| {
                    let task = scope
                        .spawn(|| entry.call(&mut session, &run, InvokeRequest::new(*row, args)));
                    reached
                        .recv_timeout(CEILING)
                        .expect("actual prepared control boundary");
                    if close {
                        document.invalidate();
                    } else {
                        run.stop();
                    }
                    release.send(()).unwrap();
                    task.join().unwrap()
                });
                assert!(
                    matches!(outcome, Outcome::Cancelled { .. }),
                    "{row}: {outcome:?}"
                );
                assert_eq!(session.project_json().unwrap(), before);
                assert_eq!(
                    result_json(&session.terrain_render_status()).unwrap(),
                    result_json(&statuses).unwrap()
                );
                assert!(!session.terrain_comparing_original(&id).unwrap());
                assert!(session.terrain_comparison_baseline(&id).is_none());
            }
        }
    }
}

#[test]
fn controlled_terrain_cancellation_cannot_target_another_run_or_replacement_registry() {
    let (_dir, mut session, _) = terrain_session();
    let first = run(&session);
    let second = run(&session);
    let count = Arc::new(AtomicUsize::new(0));
    let handle = owned_job(&session, &first, count.clone());
    handle.start().unwrap();
    let id = handle.id().to_string();
    for entry in [Entry::Invoke, Entry::Prepare] {
        let refused = entry.call(
            &mut session,
            &second,
            InvokeRequest::new(ROWS[3], json!({"job_id":id})),
        );
        assert!(
            matches!(refused, Outcome::ValidationError { .. }),
            "{refused:?}"
        );
        assert_eq!(session.job_record(&id).unwrap().state, JobState::Running);
    }
    let project = session.project_json().unwrap();
    let mut replacement = Session::new("replacement");
    replacement.load_project_json(&project).unwrap();
    assert_eq!(replacement.document_id(), session.document_id());
    assert!(matches!(
        replacement
            .invoke_agent_controlled(&first, InvokeRequest::new(ROWS[3], json!({"job_id":id}))),
        Outcome::Denied { .. }
    ));
    assert_eq!(count.load(Ordering::Acquire), 0);
    // Host cleanup is deliberately still permitted after Stop and remains
    // scoped to the old actual owner; it cannot select the replacement registry.
    first.stop();
    assert!(first.cancel_job(&id).unwrap());
    assert!(replacement.job_record(&id).is_none());
    let _ = handle.finish::<()>(Err(crate::SessionError::Cancelled), Vec::new(), None);
}

struct HeldCancellation {
    reached: Mutex<Option<mpsc::Sender<()>>>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl JobObserver for HeldCancellation {
    fn job_event(&self, event: &JobEvent) {
        if event.job.state == JobState::Cancelling
            && let Some(reached) = self.reached.lock().unwrap().take()
        {
            reached.send(()).unwrap();
            self.release.lock().unwrap().recv_timeout(CEILING).unwrap();
        }
    }
}
#[test]
fn controlled_cancellation_callbacks_hold_physical_ownership_but_not_stop_admission() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        let (_dir, mut session, _) = terrain_session();
        let run = run(&session);
        let count = Arc::new(AtomicUsize::new(0));
        let handle = owned_job(&session, &run, count.clone());
        handle.start().unwrap();
        let id = handle.id().to_string();
        let token = Arc::new(AtomicBool::new(false));
        let _lease = run.track_read_cancellation(&token).unwrap();
        let registry = session.jobs();
        let (entered, reached) = mpsc::channel();
        let (release, receiver) = mpsc::channel();
        session.set_job_observer(Some(Arc::new(HeldCancellation {
            reached: Mutex::new(Some(entered)),
            release: Mutex::new(receiver),
        })));
        let outcome = std::thread::scope(|scope| {
            let task = scope.spawn(|| {
                entry.call(
                    &mut session,
                    &run,
                    InvokeRequest::new(ROWS[3], json!({"job_id":id})),
                )
            });
            reached
                .recv_timeout(CEILING)
                .expect("actual cancellation observer");
            let (stopped, completion) = mpsc::channel();
            let stop_run = run.clone();
            let stop = scope.spawn(move || {
                stop_run.stop();
                stopped.send(()).unwrap();
            });
            completion
                .recv_timeout(CEILING)
                .expect("Stop must not wait for held cancellation observer");
            assert!(token.load(Ordering::Acquire));
            assert!(
                registry
                    .retirement_snapshot()
                    .physical_live_job_ids
                    .contains(&id)
            );
            assert_eq!(registry.record(&id).unwrap().state, JobState::Cancelling);
            release.send(()).unwrap();
            stop.join().unwrap();
            task.join().unwrap()
        });
        assert_eq!(
            result(outcome),
            json!({"job_id":id,"acknowledged":true}),
            "published cancellation remains factual after Stop"
        );
        assert_eq!(count.load(Ordering::Acquire), 1);
        let _ = handle.finish::<()>(Err(crate::SessionError::Cancelled), Vec::new(), None);
        assert!(
            !registry
                .retirement_snapshot()
                .physical_live_job_ids
                .contains(&id)
        );
    }
}

#[test]
fn controlled_cancellation_stop_before_publication_has_only_the_independent_stop_effect() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        for close in [false, true] {
            let (_dir, mut session, _) = terrain_session();
            let run = run(&session);
            let document = session.agent_document_control();
            let (cancelled, observed) = mpsc::channel();
            let count = Arc::new(AtomicUsize::new(0));
            let hook_count = count.clone();
            let spec = JobSpec::import("terrain.layer.import", JobRequest::default()).on_cancel(
                move || {
                    hook_count.fetch_add(1, Ordering::AcqRel);
                    cancelled.send(()).unwrap();
                },
            );
            let JobTicket::New(handle) = session.jobs().register_for_agent(spec, &run).unwrap()
            else {
                panic!("new job")
            };
            handle.start().unwrap();
            let id = handle.id().to_string();
            let (reached, release) = gate(&mut session);
            let outcome = std::thread::scope(|scope| {
                let task = scope.spawn(|| {
                    entry.call(
                        &mut session,
                        &run,
                        InvokeRequest::new(ROWS[3], json!({"job_id":id})),
                    )
                });
                reached
                    .recv_timeout(CEILING)
                    .expect("prepared logical cancellation");
                if close {
                    document.invalidate();
                } else {
                    run.stop();
                }
                release.send(()).unwrap();
                task.join().unwrap()
            });
            assert!(matches!(outcome, Outcome::Cancelled { .. }), "{outcome:?}");
            observed
                .recv_timeout(CEILING)
                .expect("independent owned Stop cancellation");
            assert_eq!(
                count.load(Ordering::Acquire),
                1,
                "refused tool added no second cancellation hook"
            );
            assert_eq!(session.job_record(&id).unwrap().state, JobState::Cancelling);
            assert!(
                session
                    .jobs()
                    .retirement_snapshot()
                    .physical_live_job_ids
                    .contains(&id)
            );
            let _ = handle.finish::<()>(Err(crate::SessionError::Cancelled), Vec::new(), None);
        }
    }
}

#[test]
fn controlled_queued_cancellation_retains_terminal_identity_until_physical_settlement() {
    for entry in [Entry::Invoke, Entry::Prepare] {
        let (_dir, mut session, _) = terrain_session();
        let run = run(&session);
        let count = Arc::new(AtomicUsize::new(0));
        let handle = owned_job(&session, &run, count.clone());
        let id = handle.id().to_string();
        assert_eq!(
            result(entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[3], json!({"job_id":id}))
            ))["acknowledged"],
            true
        );
        assert_eq!(session.job_record(&id).unwrap().state, JobState::Cancelled);
        assert_eq!(count.load(Ordering::Acquire), 1);
        assert!(
            session
                .jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .contains(&id)
        );
        drop(handle);
        assert!(
            !session
                .jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .contains(&id)
        );
        assert_eq!(
            result(entry.call(
                &mut session,
                &run,
                InvokeRequest::new(ROWS[3], json!({"job_id":id}))
            ))["acknowledged"],
            false
        );
    }
}

#[test]
fn controlled_comparison_refuses_entered_close_before_run_stop_delivery() {
    let (_dir, mut session, id) = terrain_session();
    let run = run(&session);
    let epoch = session.agent_epoch.clone();
    let before = session.project_json().unwrap();
    let (reached, release) = gate(&mut session);
    let outcome = std::thread::scope(|scope| {
        let task = scope.spawn(|| {
            session.invoke_agent_controlled(
                &run,
                InvokeRequest::new(
                    "terrain.compare.toggle",
                    json!({"layer_id":id,"enabled":true}),
                ),
            )
        });
        reached.recv_timeout(CEILING).expect("prepared comparison");
        // The real Close/replacement protocol marks the epoch under this
        // publication lock, then delivers run Stop afterward. Hold that exact
        // intermediate state so the epoch check, rather than Stop, must refuse.
        {
            let _publication = epoch.publication();
            epoch.mark_invalidated();
        }
        assert!(!run.is_stopped());
        release.send(()).unwrap();
        task.join().unwrap()
    });
    epoch.finish_invalidation();
    assert!(matches!(outcome, Outcome::Cancelled { .. }), "{outcome:?}");
    assert_eq!(session.project_json().unwrap(), before);
    assert!(!session.terrain_comparing_original(&id).unwrap());
    assert!(session.terrain_comparison_baseline(&id).is_none());
}
