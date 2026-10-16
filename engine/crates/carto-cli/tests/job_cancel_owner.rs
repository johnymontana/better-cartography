//! Actual separate-process CLI cancellation of production staged exports. The
//! owner is this test executable in fixture mode, not an emulated job registry.
//! Readiness is an actual first-strip callback; deadlines only bound hangs.
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use carto_session::{ExportSize, JobRequest, JobState, RasterExportOptions, RasterFormat, Session};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(60);
const ENV: &str = "CARTO_683_OWNER_FIXTURE";
const PREFIX: &str = "CARTO_683 ";

fn emit(value: Value) {
    println!("{PREFIX}{value}");
    std::io::stdout().flush().unwrap();
}

#[test]
fn owner_fixture_process() {
    let Some(root) = std::env::var_os(ENV).map(PathBuf::from) else {
        return;
    };
    // The actual running-app handoff needs time for model generation and two
    // explicit user decisions. CI keeps its ordinary 60-second hang deadline.
    // This changes only the test publisher's first-strip barrier, never the
    // production cancellation or publication path.
    let hold = std::env::var("CARTO_TEST_OWNER_HOLD_SECONDS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map_or(WAIT, |seconds| Duration::from_secs(seconds.clamp(1, 300)));
    let package = root.join("Original.bcarto");
    let output = root.join("output.png");
    let source = root.join("square.geojson");
    std::fs::write(
        &source,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
    )
    .unwrap();
    std::fs::write(&output, b"existing destination generation").unwrap();
    let mut session = Session::new("Actual cancellation owner");
    session.import_vector(&source, None).unwrap();
    session.save_package(&package).unwrap();
    let document = session.document_id();
    session.set_job_journal_directory(Some(root.join("Jobs")));
    let job = session
        .prepare_raster_export(&RasterExportOptions {
            format: RasterFormat::Png,
            size: ExportSize::Pixels {
                width: 64,
                height: 2048,
                dpi: 72.0,
            },
            ..RasterExportOptions::default()
        })
        .unwrap();
    let jobs = session.jobs();
    let registry = jobs.clone();
    let target = output.clone();
    let (at_strip, reached) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = job.run_registered(
            &registry,
            JobRequest {
                idempotency_key: Some("683-real-export".into()),
                label: None,
            },
            &target,
            &mut |progress| {
                if progress.done_rows == 1 {
                    at_strip.send(()).unwrap();
                    released
                        .recv_timeout(hold)
                        .expect("owner callback released");
                }
                true
            },
        );
        done.send(result.is_ok()).unwrap();
    });
    reached
        .recv_timeout(WAIT)
        .expect("actual first strip reached");
    let record = jobs
        .list()
        .into_iter()
        .find(|record| record.state == JobState::Running)
        .unwrap();
    let id = record.id.to_string();
    let mut session = Some(session);
    let mut release = Some(release);
    emit(
        json!({"event":"ready","pid":std::process::id(),"id":id,"document_id":document,
        "package":package,"output":output,"hold_seconds":hold.as_secs(),"physical":jobs.retirement_snapshot().physical_live_job_ids}),
    );
    for line in std::io::stdin().lock().lines() {
        match line.unwrap().as_str() {
            "snapshot" => emit(json!({"event":"snapshot","record":jobs.record(&id),
                "physical":jobs.retirement_snapshot().physical_live_job_ids,
                "bytes":std::fs::read(&output).unwrap()})),
            "save_as" => {
                let current = session.as_mut().unwrap();
                current.fork_document_identity();
                let copy = root.join("Copy.bcarto");
                current.save_package(&copy).unwrap();
                emit(
                    json!({"event":"saved_as","package":copy,"document_id":current.document_id()}),
                );
            }
            "close" => {
                drop(session.take());
                emit(json!({"event":"closed","record":jobs.record(&id),
                    "physical":jobs.retirement_snapshot().physical_live_job_ids}));
            }
            "release" => {
                release.take().unwrap().send(()).unwrap();
                let success = finished.recv_timeout(WAIT).expect("actual export settled");
                emit(
                    json!({"event":"settled","success":success,"record":jobs.record(&id),
                    "physical":jobs.retirement_snapshot().physical_live_job_ids}),
                );
            }
            "exit" => std::process::exit(0),
            "quit" => break,
            command => panic!("unknown fixture command {command}"),
        }
    }
    if let Some(release) = release {
        let _ = release.send(());
    }
    worker.join().unwrap();
}

struct Owner {
    child: Child,
    input: ChildStdin,
    events: Receiver<Value>,
    reader: Option<std::thread::JoinHandle<()>>,
    ready: Value,
}

impl Owner {
    fn start(root: &Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "owner_fixture_process",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ENV, root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (send, events) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else {
                    break;
                };
                // libtest may prefix the first print with its test-name status.
                if let Some((_, value)) = line.split_once(PREFIX) {
                    let value = serde_json::from_str(value).unwrap();
                    if send.send(value).is_err() {
                        break;
                    }
                }
            }
        });
        let mut owner = Self {
            child,
            input,
            events,
            reader: Some(reader),
            ready: Value::Null,
        };
        owner.ready = owner.event("ready");
        assert_ne!(
            owner.ready["pid"].as_u64().unwrap(),
            std::process::id() as u64,
            "actual distinct owner PID"
        );
        owner
    }

    fn event(&self, name: &str) -> Value {
        let value = self
            .events
            .recv_timeout(WAIT)
            .expect("owned process event before hang deadline");
        assert_eq!(value["event"], name, "{value}");
        value
    }

    fn command(&mut self, command: &str, event: &str) -> Value {
        writeln!(self.input, "{command}").unwrap();
        self.input.flush().unwrap();
        self.event(event)
    }

    fn id(&self) -> &str {
        self.ready["id"].as_str().unwrap()
    }
    fn package(&self) -> &str {
        self.ready["package"].as_str().unwrap()
    }
    fn exit(&mut self) {
        writeln!(self.input, "exit").unwrap();
        self.input.flush().unwrap();
        assert!(wait_owned(&mut self.child).success());
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // Only this test's spawned process; no arbitrary PID or user process.
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn carto(root: &Path, arguments: &[&str]) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", root.join("Jobs"))
        .args(arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Each fixture has only a few small job records, below pipe capacity. The
    // outer deadline catches a broken production connect/I/O deadline too.
    wait_owned(&mut child);
    child.wait_with_output().unwrap()
}

fn wait_owned(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("owned process failed to settle before hang deadline: {result:?}");
            }
        }
    }
}

fn json_output(output: std::process::Output, success: bool) -> Value {
    assert_eq!(
        output.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn cancel(root: &Path, owner: &Owner, success: bool) -> Value {
    json_output(
        carto(
            root,
            &["job", "cancel", owner.package(), owner.id(), "--json"],
        ),
        success,
    )
}

fn no_staged_export(root: &Path) {
    assert!(
        !std::fs::read_dir(root).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".carto-export-")),
        "physical completion must remove the actual private staging directory"
    );
}

fn retry(root: &Path, owner: &Owner) -> std::process::Output {
    carto(
        root,
        &[
            "--events",
            "export",
            owner.package(),
            "-o",
            root.join("output.png").to_str().unwrap(),
            "--width",
            "64",
            "--height",
            "2048",
            "--idempotency-key",
            "683-real-export",
        ],
    )
}

#[test]
fn second_cli_cancels_real_export_before_publication_and_duplicate_retry_does_not_run() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Owner::start(root.path());
    let listed = json_output(
        carto(root.path(), &["job", "list", owner.package(), "--json"]),
        true,
    );
    assert_eq!(listed[0]["id"], owner.id());
    assert_eq!(listed[0]["state"], "running");
    let first = cancel(root.path(), &owner, true);
    assert_eq!(first["acknowledged"], true);
    assert_eq!(first["state"], "cancelling");
    assert_eq!(first["physical_completion"], "pending");
    assert_eq!(
        cancel(root.path(), &owner, true),
        first,
        "duplicate cancel preserves one actual job"
    );
    let held = owner.command("snapshot", "snapshot");
    assert_eq!(held["physical"].as_array().unwrap().len(), 1);
    assert_eq!(
        std::fs::read(root.path().join("output.png")).unwrap(),
        b"existing destination generation"
    );
    let settled = owner.command("release", "settled");
    assert_eq!(settled["success"], false);
    assert_eq!(settled["record"]["state"], "cancelled");
    assert!(settled["physical"].as_array().unwrap().is_empty());
    no_staged_export(root.path());
    assert_eq!(
        std::fs::read(root.path().join("output.png")).unwrap(),
        b"existing destination generation"
    );
    let replay = retry(root.path(), &owner);
    assert!(!replay.status.success());
    let stdout = String::from_utf8(replay.stdout).unwrap();
    assert_eq!(
        stdout.trim(),
        format!("existing job {} cancelled", owner.id())
    );
    assert!(!stdout.contains("\"state\""), "no second job events");
    assert_eq!(
        cancel(root.path(), &owner, true)["physical_completion"],
        "settled"
    );
}

#[test]
fn committed_export_reports_finished_and_retry_publishes_nothing_again() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Owner::start(root.path());
    let settled = owner.command("release", "settled");
    assert_eq!(settled["success"], true);
    assert_eq!(settled["record"]["state"], "completed");
    let bytes = std::fs::read(root.path().join("output.png")).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let receipt = cancel(root.path(), &owner, true);
    assert_eq!(receipt["acknowledged"], false);
    assert_eq!(receipt["state"], "completed");
    assert_eq!(receipt["physical_completion"], "settled");
    assert!(retry(root.path(), &owner).status.success());
    assert_eq!(
        std::fs::read(root.path().join("output.png")).unwrap(),
        bytes
    );
    let listed = json_output(
        carto(root.path(), &["job", "list", owner.package(), "--json"]),
        true,
    );
    assert_eq!(
        listed.as_array().unwrap().len(),
        1,
        "one key, one actual output job"
    );
    no_staged_export(root.path());
}

#[test]
fn save_as_keeps_old_export_addressed_only_through_original_document() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Owner::start(root.path());
    let copy = owner.command("save_as", "saved_as");
    assert_ne!(copy["document_id"], owner.ready["document_id"]);
    let wrong = carto(
        root.path(),
        &[
            "job",
            "cancel",
            copy["package"].as_str().unwrap(),
            owner.id(),
            "--json",
        ],
    );
    assert!(!wrong.status.success());
    assert_eq!(cancel(root.path(), &owner, true)["acknowledged"], true);
    let settled = owner.command("release", "settled");
    assert_eq!(settled["record"]["state"], "cancelled");
    no_staged_export(root.path());
}

#[test]
fn closed_owner_reports_unknown_with_real_physical_pending_until_callback_finishes() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Owner::start(root.path());
    let closed = owner.command("close", "closed");
    assert_eq!(closed["record"]["state"], "unknown_effect");
    assert_eq!(closed["physical"].as_array().unwrap().len(), 1);
    let journal = std::fs::read_dir(
        root.path()
            .join("Jobs")
            .join(owner.ready["document_id"].as_str().unwrap()),
    )
    .unwrap()
    .map(|entry| entry.unwrap().path())
    .find(|path| {
        path.extension()
            .is_some_and(|extension| extension == "jsonl")
    })
    .unwrap();
    let journal = std::fs::File::open(journal).unwrap();
    // SAFETY: the parent owns this descriptor, distinct from the real child
    // writer. Logical Close must not release the original physical file lock.
    assert_ne!(
        unsafe { libc::flock(journal.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
        0
    );
    let receipt = cancel(root.path(), &owner, false);
    assert_eq!(receipt["acknowledged"], false);
    assert_eq!(receipt["state"], "unknown_effect");
    assert_eq!(receipt["physical_completion"], "pending");
    let settled = owner.command("release", "settled");
    assert_eq!(
        settled["success"], true,
        "Close does not invent cancellation of issued output"
    );
    assert_eq!(
        settled["record"]["state"], "completed",
        "actual known publisher completion reconciles the original journal"
    );
    assert!(settled["physical"].as_array().unwrap().is_empty());
    // SAFETY: actual callback/physical lease has now ended in the owner process.
    assert_eq!(
        unsafe { libc::flock(journal.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
        0
    );
    assert!(
        std::fs::read(root.path().join("output.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    no_staged_export(root.path());
}

#[test]
fn owner_exit_leaves_unknown_and_never_retries_or_publishes_late_output() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Owner::start(root.path());
    owner.exit();
    let listed = json_output(
        carto(root.path(), &["job", "list", owner.package(), "--json"]),
        true,
    );
    assert_eq!(listed[0]["state"], "unknown_effect");
    assert!(
        !carto(
            root.path(),
            &["job", "cancel", owner.package(), owner.id(), "--json"]
        )
        .status
        .success()
    );
    let replay = retry(root.path(), &owner);
    assert!(!replay.status.success());
    assert_eq!(
        String::from_utf8(replay.stdout).unwrap().trim(),
        format!("existing job {} unknown_effect", owner.id())
    );
    assert_eq!(
        std::fs::read(root.path().join("output.png")).unwrap(),
        b"existing destination generation"
    );
    // A process exit skips destructors. Its private staged directory may remain;
    // that is unknown-effect recovery evidence, not clean-cancel qualification.
}

// The same real, separate-process publisher is also driven through the opaque
// native proof used by FFI. No model-controlled address or transport is accepted.
fn native_cancel_proof(
    reader: &mut Session,
    id: &str,
    key: &str,
) -> carto_session::AgentNativeEffectProof {
    use carto_session::{InvokeRequest, Outcome};
    let control = reader
        .begin_agent_run(&reader.document_id().to_string())
        .unwrap();
    let mut request = InvokeRequest {
        expected_revision: Some(reader.revision()),
        idempotency_key: Some(key.into()),
        ..InvokeRequest::new("job.owner.cancel", json!({"job_id":id}))
    };
    let prepared = reader.prepare_native_host_request_controlled(&control, request.clone());
    if let Outcome::NeedsApproval { approval_id, .. } = prepared.outcome {
        reader.grant_agent_approval(&control, &approval_id).unwrap();
        request.approval_id = Some(approval_id);
    }
    reader
        .prepare_native_effect(&control, request, "primary")
        .unwrap()
}

fn native_reader(root: &Path, package: &str) -> Session {
    let mut reader = Session::open_package(Path::new(package)).unwrap();
    reader.set_job_journal_directory(Some(root.join("Jobs")));
    reader
}

fn native_value(outcome: carto_session::Outcome) -> Value {
    match outcome {
        carto_session::Outcome::Success { result, .. } => result,
        other => panic!("expected real owner receipt: {other:?}"),
    }
}

#[test]
fn native_control_cancels_separate_process_export_and_cli_observes_same_physical_result() {
    let root = tempfile::tempdir().unwrap();
    let mut owner = Owner::start(root.path());
    let mut reader = native_reader(root.path(), owner.package());
    let before = reader.project_json().unwrap();
    let proof = native_cancel_proof(&mut reader, owner.id(), "native-export-stop");
    let actual = proof.cancel_owner_job();
    let first = native_value(actual.clone());
    assert_eq!(first["acknowledged"], true);
    assert_eq!(first["state"], "cancelling");
    assert_eq!(first["physical_completion"], "pending");
    assert_eq!(first["target"]["document_id"], owner.ready["document_id"]);
    assert_eq!(proof.cancel_owner_job(), actual);
    assert_eq!(cancel(root.path(), &owner, true), first);
    let settled = owner.command("release", "settled");
    assert_eq!(settled["success"], false);
    assert_eq!(settled["record"]["state"], "cancelled");
    assert!(settled["physical"].as_array().unwrap().is_empty());
    assert_eq!(
        std::fs::read(root.path().join("output.png")).unwrap(),
        b"existing destination generation"
    );
    no_staged_export(root.path());
    assert_eq!(reader.project_json().unwrap(), before);
    let terminal = native_value(
        native_cancel_proof(&mut reader, owner.id(), "native-settled").cancel_owner_job(),
    );
    assert_eq!(terminal, cancel(root.path(), &owner, true));
    assert_eq!(terminal["acknowledged"], false);
    assert_eq!(terminal["physical_completion"], "settled");
    assert!(!retry(root.path(), &owner).status.success());
    assert_eq!(
        reader.job_list().len(),
        1,
        "one original keyed export, no retry effect"
    );
}

#[test]
fn native_control_preserves_save_as_close_exit_and_already_published_truth() {
    for lifecycle in ["save_as", "close", "exit", "published"] {
        let root = tempfile::tempdir().unwrap();
        let mut owner = Owner::start(root.path());
        let mut reader = native_reader(root.path(), owner.package());
        let proof = native_cancel_proof(&mut reader, owner.id(), lifecycle);
        match lifecycle {
            "save_as" => {
                let copy = owner.command("save_as", "saved_as");
                let mut wrong = native_reader(root.path(), copy["package"].as_str().unwrap());
                let wrong_proof = native_cancel_proof(&mut wrong, owner.id(), "wrong-copy");
                assert!(matches!(
                    wrong_proof.cancel_owner_job(),
                    carto_session::Outcome::Failed { .. }
                ));
                let actual = native_value(proof.cancel_owner_job());
                assert_eq!(actual["target"]["document_id"], owner.ready["document_id"]);
                assert_eq!(actual["acknowledged"], true);
                let settled = owner.command("release", "settled");
                assert_eq!(settled["success"], false);
                no_staged_export(root.path());
            }
            "close" => {
                owner.command("close", "closed");
                let outcome = proof.cancel_owner_job();
                assert!(
                    matches!(outcome, carto_session::Outcome::Denied { ref reason_code, .. }
                    if reason_code == "host.owner_cancellation_unacknowledged")
                );
                let text = serde_json::to_string(&outcome).unwrap();
                assert!(
                    text.contains("unknown") && text.contains("pending"),
                    "{text}"
                );
                assert_eq!(
                    proof.cancel_owner_job(),
                    outcome,
                    "uncertain original callback is never repeated"
                );
                let settled = owner.command("release", "settled");
                assert_eq!(
                    settled["success"], true,
                    "logical Close never invents cancellation"
                );
                assert!(
                    std::fs::read(root.path().join("output.png"))
                        .unwrap()
                        .starts_with(b"\x89PNG")
                );
                no_staged_export(root.path());
            }
            "exit" => {
                owner.exit();
                let outcome = proof.cancel_owner_job();
                assert!(matches!(outcome, carto_session::Outcome::Failed { .. }));
                assert_eq!(proof.cancel_owner_job(), outcome);
                assert_eq!(
                    std::fs::read(root.path().join("output.png")).unwrap(),
                    b"existing destination generation"
                );
                assert!(!retry(root.path(), &owner).status.success());
            }
            _ => {
                assert_eq!(owner.command("release", "settled")["success"], true);
                let bytes = std::fs::read(root.path().join("output.png")).unwrap();
                let actual = native_value(proof.cancel_owner_job());
                assert_eq!(actual["state"], "completed");
                assert_eq!(actual["acknowledged"], false);
                assert_eq!(actual["physical_completion"], "settled");
                assert_eq!(actual, cancel(root.path(), &owner, true));
                assert!(retry(root.path(), &owner).status.success());
                assert_eq!(
                    std::fs::read(root.path().join("output.png")).unwrap(),
                    bytes
                );
                assert_eq!(reader.job_list().len(), 1);
                no_staged_export(root.path());
            }
        }
    }
}
