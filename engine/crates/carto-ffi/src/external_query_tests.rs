//! Actual Engine controlled entry, private native SQL callbacks and owned child
//! process hang ceilings. No replacement executor or response-only Stop fixture.
use super::*;
use carto_session::{InvokeRequest, Outcome, PreparedInvocation, QueryTestConfiguration};
use carto_testkit::sql_probe::{AGGREGATE, CEILING, ExecutionProbe};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn database(path: &Path) {
    let db = carto_data::Database::open(path).unwrap();
    db.execute_batch("CREATE TABLE sample(value BIGINT); INSERT INTO sample VALUES (7), (9)")
        .unwrap();
}
fn invoke(engine: &Engine, run: Arc<AgentRunControl>, path: &Path, sql: &str) -> Value {
    serde_json::from_str(
        &engine
            .invoke_agent_controlled(
                run,
                "data.database.query".into(),
                json!({"database":path,"query":sql}).to_string(),
                None,
                Some("external-query-read".into()),
            )
            .unwrap(),
    )
    .unwrap()
}
fn prepared(
    engine: &Engine,
    run: &AgentRunControl,
    path: &Path,
    sql: &str,
) -> carto_session::DatabaseQueryInvocation {
    engine
        .with(|s| {
            let PreparedInvocation::DatabaseQuery(query) = s.prepare_agent_invocation(
                &run.control,
                InvokeRequest::new("data.database.query", json!({"database":path,"query":sql})),
            ) else {
                panic!("actual controlled query must return immutable work")
            };
            Ok(*query)
        })
        .unwrap()
}

struct Active {
    engine: Arc<Engine>,
    run: Arc<AgentRunControl>,
    probe: Arc<ExecutionProbe>,
    release: mpsc::Sender<()>,
    completed: mpsc::Receiver<Value>,
    raw_completed: mpsc::Receiver<Result<usize, String>>,
    worker: std::thread::JoinHandle<()>,
    _directory: tempfile::TempDir,
}
fn start(sql: &str) -> Active {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("query.duckdb");
    database(&path);
    let engine = Engine::new();
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    let (configured, configuration) = mpsc::channel();
    let (raw_complete, raw_completed) = mpsc::channel();
    engine
        .with(|session| {
            session.set_database_query_test_configuration(Some(QueryTestConfiguration {
                configure: Arc::new(move |db, control| {
                    let (probe, entered, release) =
                        ExecutionProbe::held(control.cancellation_token().clone());
                    probe
                        .install(db.conn())
                        .map_err(carto_data::DataError::from)?;
                    configured.send((probe, entered, release)).unwrap();
                    Ok(())
                }),
                settled: Some(Arc::new(move |result| {
                    raw_complete
                        .send(
                            result
                                .as_ref()
                                .map(|rows| rows.returned_rows)
                                .map_err(ToString::to_string),
                        )
                        .unwrap();
                })),
            }));
            Ok(())
        })
        .unwrap();
    let (complete, completed) = mpsc::channel();
    let worker_engine = engine.clone();
    let worker_run = run.clone();
    let sql = sql.to_string();
    let worker = std::thread::spawn(move || {
        let result = invoke(&worker_engine, worker_run, &path, &sql);
        complete.send(result).unwrap();
    });
    let (probe, entered, release) = configuration.recv_timeout(CEILING).unwrap();
    entered
        .recv_timeout(CEILING)
        .expect("the native SQL execution callback must actually run");
    assert!(probe.catalog_owners.load(Ordering::Acquire) > 0);
    assert!(
        matches!(completed.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "aggregate/fetch has no result before its native callback returns"
    );
    Active {
        engine,
        run,
        probe,
        release,
        completed,
        raw_completed,
        worker,
        _directory: directory,
    }
}
fn settle(active: Active) -> Value {
    let requires_interrupt = active.probe.token.load(Ordering::Acquire);
    active.release.send(()).unwrap();
    let result = active
        .completed
        .recv_timeout(CEILING)
        .expect("actual native query/watcher settlement after callback release");
    active.worker.join().unwrap();
    let native = active.raw_completed.recv_timeout(CEILING).unwrap();
    if requires_interrupt {
        let error = native.expect_err(
            "Stop must interrupt native execution, not just replace a successful result",
        );
        assert!(
            error.contains("INTERRUPT Error:"),
            "the actual pinned native query error is required: {error}"
        );
    } else {
        assert_eq!(native.unwrap(), 1);
    }
    assert_eq!(
        active.probe.catalog_owners.load(Ordering::Acquire),
        0,
        "native connection/catalog owners survive until actual settlement, then retire"
    );
    result
}

/// The child owns all threads/native connections. A broken interrupt never
/// leaves an endless aggregate behind in the main test process.
fn child_process(test: &str, body: impl FnOnce()) {
    const CHILD: &str = "CARTO_EXTERNAL_QUERY_STOP_CHILD";
    if std::env::var(CHILD).ok().as_deref() == Some(test) {
        body();
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let output_path = directory.path().join("child.log");
    let output = std::fs::File::create(&output_path).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, test)
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(
                status.success(),
                "owned native query child failed:\n{}",
                std::fs::read_to_string(&output_path).unwrap()
            );
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "owned native query child exceeded hang ceiling:\n{}",
                std::fs::read_to_string(&output_path).unwrap()
            );
        }
        std::thread::park_timeout(Duration::from_millis(10));
    }
}

#[test]
fn external_query_actual_ffi_stop_interrupts_aggregate_and_fetch_without_document_lock() {
    child_process(
        "agent_control::external_query_tests::external_query_actual_ffi_stop_interrupts_aggregate_and_fetch_without_document_lock",
        || {
            let positive =
                start("SELECT sum(carto_execution_probe(i)) AS total FROM range(128) q(i)");
            let result = settle(positive);
            assert_eq!(result["outcome"], "success");
            assert_eq!(result["result"]["rows"][0]["total"], 8128);
            for sql in [
                AGGREGATE,
                // The streamed output limit does not make native work cheap:
                // every retained row needs another million range inputs.
                "SELECT i AS value FROM range(1000000000) q(i) WHERE carto_execution_probe(i) % 1000000 = 0",
            ] {
                let first = start(sql);
                let second = start(AGGREGATE);
                let original = first.engine.project_json().unwrap();
                let jobs = first.engine.job_list();
                // The real native worker is entered. These actual Engine calls must
                // return while both callbacks remain held, without response polling.
                assert!(first.engine.set_crs("EPSG:2056".into()).unwrap());
                let edited = first.engine.project_json().unwrap();
                assert_ne!(edited, original);
                let listed: Value = serde_json::from_str(
                    &first
                        .engine
                        .invoke("layer.tree.list".into(), "{}".into(), None, None)
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(listed["outcome"], "success");
                assert!(first.run.stop());
                assert!(first.probe.token.load(Ordering::Acquire));
                assert!(
                    !second.probe.token.load(Ordering::Acquire),
                    "Stop cannot signal another document/connection"
                );
                assert!(first.probe.catalog_owners.load(Ordering::Acquire) > 0);
                assert!(
                    matches!(first.completed.try_recv(), Err(mpsc::TryRecvError::Empty)),
                    "Stop acknowledgement is not native completion"
                );
                assert!(first.engine.can_undo());
                assert_eq!(first.engine.project_json().unwrap(), edited);
                assert_eq!(first.engine.job_list(), jobs);
                let retained_engine = first.engine.clone();
                let result = settle(first);
                assert_eq!(
                    result["outcome"], "cancelled",
                    "native aggregate/fetch must be interrupted before its first result"
                );
                assert_eq!(
                    retained_engine.project_json().unwrap(),
                    edited,
                    "Stop cannot discard the concurrent manual edit"
                );
                let before_undo_revision = retained_engine.revision();
                retained_engine.undo().unwrap();
                assert_eq!(retained_engine.revision(), before_undo_revision + 1);
                let mut undone: Value =
                    serde_json::from_str(&retained_engine.project_json().unwrap()).unwrap();
                let mut original: Value = serde_json::from_str(&original).unwrap();
                undone.as_object_mut().unwrap().remove("revision");
                original.as_object_mut().unwrap().remove("revision");
                assert_eq!(
                    undone, original,
                    "Undo restores content and document identity while revision remains monotonic"
                );
                assert!(second.probe.catalog_owners.load(Ordering::Acquire) > 0);
                assert!(!second.probe.token.load(Ordering::Acquire));
                assert!(second.run.stop());
                assert!(second.probe.token.load(Ordering::Acquire));
                assert_eq!(settle(second)["outcome"], "cancelled");
            }
            for replace in [false, true] {
                let active = start(AGGREGATE);
                let original_id = active.engine.document_id();
                let original = active.engine.project_json().unwrap();
                if replace {
                    active.engine.load_project_json(original).unwrap();
                    assert_eq!(active.engine.document_id(), original_id);
                    let replacement = active
                        .engine
                        .begin_agent_run(active.engine.document_id())
                        .unwrap();
                    assert!(!replacement.is_stopped());
                } else {
                    active.engine.document_lifecycle_control().invalidate();
                }
                assert!(active.probe.token.load(Ordering::Acquire));
                assert!(active.probe.catalog_owners.load(Ordering::Acquire) > 0);
                assert!(matches!(
                    active.completed.try_recv(),
                    Err(mpsc::TryRecvError::Empty)
                ));
                let result = settle(active);
                assert_eq!(result["outcome"], "denied");
                assert_eq!(result["reason_code"], "host.document_closed_or_replaced");
            }
        },
    );
}

#[test]
fn external_query_controlled_authority_refuses_before_acquisition() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("query.duckdb");
    database(&path);
    let engine = Engine::new();
    let acquisitions = Arc::new(AtomicUsize::new(0));
    let calls = acquisitions.clone();
    engine
        .with(|session| {
            session.set_database_query_test_configuration(Some(QueryTestConfiguration {
                configure: Arc::new(move |_, _| {
                    calls.fetch_add(1, Ordering::AcqRel);
                    Ok(())
                }),
                settled: None,
            }));
            Ok(())
        })
        .unwrap();
    let before = engine.project_json().unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    run.stop();
    assert_eq!(
        invoke(&engine, run, &path, "SELECT 1")["outcome"],
        "cancelled"
    );
    let scoped = engine
        .begin_agent_run_scoped(
            engine.document_id(),
            Some(vec!["layer.tree.list".into()]),
            false,
        )
        .unwrap();
    assert_eq!(
        invoke(&engine, scoped, &path, "SELECT 1")["outcome"],
        "unavailable"
    );
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    let request = json!({"operation_id":"data.database.query","arguments":{"database":path,"query":"SELECT 1"},"expected_revision":engine.revision()+1});
    let result: Value = serde_json::from_str(
        &engine
            .invoke_agent_request_controlled(run.clone(), request.to_string())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result["outcome"], "stale_revision");
    let queued = prepared(&engine, &run, &path, "SELECT 1");
    run.stop();
    let completed = queued.run();
    let result = engine
        .with(|s| Ok(s.finish_database_query(completed)))
        .unwrap();
    assert!(matches!(result.outcome(), Outcome::Cancelled { .. }));
    assert_eq!(acquisitions.load(Ordering::Acquire), 0);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(engine.project_json().unwrap(), before);
    assert!(!engine.can_undo());
    assert!(engine.job_list().is_empty());
}

#[test]
fn external_query_settled_result_survives_later_stop_but_not_stale_or_replaced_context() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("query.duckdb");
    database(&path);
    let engine = Engine::new();
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    let completed = prepared(
        &engine,
        &run,
        &path,
        "SELECT value FROM sample ORDER BY value",
    )
    .run();
    run.stop();
    let result = engine
        .with(|s| Ok(s.finish_database_query(completed)))
        .unwrap();
    assert!(
        matches!(result.outcome(), Outcome::Success { .. }),
        "a later Stop preserves an actual accepted native completion"
    );
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    let completed = prepared(&engine, &run, &path, "SELECT 1 AS value").run();
    engine.set_crs("EPSG:2056".into()).unwrap();
    let result = engine
        .with(|s| Ok(s.finish_database_query(completed)))
        .unwrap();
    assert!(matches!(result.outcome(), Outcome::StaleRevision { .. }));
    for close_before_run in [true, false] {
        let run = engine.begin_agent_run(engine.document_id()).unwrap();
        let work = prepared(&engine, &run, &path, "SELECT 1 AS value");
        let document = engine.document_id();
        let project = engine.project_json().unwrap();
        if close_before_run {
            engine.load_project_json(project).unwrap();
            assert_eq!(
                engine.document_id(),
                document,
                "same UUID has a new native incarnation"
            );
            let completed = work.run();
            let result = engine
                .with(|s| Ok(s.finish_database_query(completed)))
                .unwrap();
            assert!(matches!(result.outcome(), Outcome::Denied { .. }));
        } else {
            let completed = work.run();
            engine.document_lifecycle_control().invalidate();
            let result = engine
                .with(|s| Ok(s.finish_database_query(completed)))
                .unwrap();
            assert!(matches!(result.outcome(), Outcome::Denied { .. }));
        }
    }
}

#[test]
fn external_query_actual_ffi_bounds_numeric_fidelity_errors_and_read_only_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("query.duckdb");
    database(&path);
    let bytes = std::fs::read(&path).unwrap();
    let engine = Engine::new();
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    let success = invoke(
        &engine,
        run.clone(),
        &path,
        "SELECT value FROM sample ORDER BY value",
    );
    assert_eq!(success["outcome"], "success");
    assert_eq!(success["result"]["rows"], json!([{"value":7},{"value":9}]));
    let bounded = invoke(
        &engine,
        run.clone(),
        &path,
        "SELECT i FROM range(1001) q(i)",
    );
    assert_eq!(bounded["result"]["returned_rows"], 1000);
    assert_eq!(bounded["result"]["truncated"], true);
    let number = invoke(
        &engine,
        run.clone(),
        &path,
        "SELECT 9223372036854775808::UBIGINT AS value",
    );
    assert_eq!(number["result"]["truncation_reason"], "numeric_precision");
    assert_eq!(
        invoke(&engine, run.clone(), &path, "DELETE FROM sample")["outcome"],
        "validation_error"
    );
    assert_eq!(
        invoke(
            &engine,
            run.clone(),
            &path,
            "SELECT CAST(value || 'x' AS INTEGER) FROM sample"
        )["outcome"],
        "failed"
    );
    assert_eq!(
        invoke(&engine, run.clone(), &path, "SELECT * FROM missing_table")["outcome"],
        "validation_error"
    );
    let absent = directory.path().join("absent.duckdb");
    assert_eq!(
        invoke(&engine, run, &absent, "SELECT 1")["outcome"],
        "failed"
    );
    assert!(!absent.exists());
    let corrupt = directory.path().join("corrupt.duckdb");
    std::fs::write(&corrupt, b"not a DuckDB database").unwrap();
    let run = engine.begin_agent_run(engine.document_id()).unwrap();
    let failed = invoke(&engine, run, &corrupt, "SELECT 1");
    assert_eq!(failed["outcome"], "failed");
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("opening database")
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert!(!engine.can_undo());
    assert!(engine.job_list().is_empty());
}
