//! Actual-process ownership negatives, including deliberately colliding UUIDs.
//! The private test-only allocator hook changes UUID input; registration,
//! controller, journal, physical leases and staged export are production code.
use super::*;
use crate::{ExportSize, RasterExportOptions, RasterFormat};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;

const ENV: &str = "CARTO_683_COLLIDING_OWNER_FIXTURE";
const PREFIX: &str = "CARTO_683_COLLISION ";
const WAIT: Duration = Duration::from_secs(60);
const COLLISION: &str = "00000000-0000-4000-8000-000000000683";

fn emit(value: Value) {
    println!("{PREFIX}{value}");
    std::io::stdout().flush().unwrap();
}

struct Work {
    release: Option<mpsc::Sender<()>>,
    finished: mpsc::Receiver<bool>,
    worker: Option<std::thread::JoinHandle<()>>,
    jobs: Arc<crate::JobRegistry>,
    address: JobCancelAddress,
    id: JobId,
}

fn start(session: &Session, root: &Path, output: &Path) -> Work {
    start_with_id(session, root, output, JobId::from_raw(COLLISION))
}

fn start_with_id(session: &Session, root: &Path, output: &Path, id: JobId) -> Work {
    let options = RasterExportOptions {
        format: RasterFormat::Png,
        size: ExportSize::Pixels {
            width: 64,
            height: 2048,
            dpi: 72.0,
        },
        ..Default::default()
    };
    let job = session.prepare_raster_export(&options).unwrap();
    let work = crate::jobs::with_test_job_id(id.clone(), || {
        match session
            .register_job(JobSpec::export_to(
                "export.raster.run",
                output,
                JobRequest::default(),
            ))
            .unwrap()
        {
            JobTicket::New(work) => work,
            JobTicket::Existing(_) => panic!("new unkeyed export"),
        }
    });
    assert_eq!(work.id(), &id);
    let jobs = session.jobs();
    let output = output.to_path_buf();
    let (at_strip, reached) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = job.run_job(work, &output, &mut |progress| {
            if progress.done_rows == 1 {
                at_strip.send(()).unwrap();
                released.recv_timeout(WAIT).unwrap();
            }
            true
        });
        done.send(result.is_ok()).unwrap();
    });
    reached.recv_timeout(WAIT).unwrap();
    // Same-PID journals deliberately coexist. Resolve the address whose target
    // registry is the one the actual handle registered in, not a PID guess.
    let registry = jobs.admission_snapshot().registry_id;
    let incarnation = session.agent_document_control().incarnation_id();
    let address = std::fs::read_dir(root.join("Jobs").join(session.document_id().to_string()))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path
                .extension()
                .is_none_or(|extension| extension != "jsonl")
            {
                return None;
            }
            let text = std::fs::read_to_string(path).ok()?;
            serde_json::from_str::<JournalHeader>(text.lines().next()?)
                .ok()?
                .cancel
        })
        .find(|address| address.registry_id == registry && address.incarnation_id == incarnation)
        .unwrap();
    Work {
        release: Some(release),
        finished,
        worker: Some(worker),
        jobs,
        address,
        id,
    }
}

impl Work {
    fn finish(&mut self) -> Value {
        self.release.take().unwrap().send(()).unwrap();
        let success = self.finished.recv_timeout(WAIT).unwrap();
        self.worker.take().unwrap().join().unwrap();
        json!({"success":success,"record":self.jobs.record(self.id.as_str()),
            "physical":self.jobs.retirement_snapshot().physical_live_job_ids})
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[test]
fn colliding_owner_fixture_process() {
    let Some(root) = std::env::var_os(ENV).map(PathBuf::from) else {
        return;
    };
    let package = root.join("Original.bcarto");
    let mut first = Session::open_package(&package).unwrap();
    let mut second = Session::open_package(&package).unwrap();
    first.set_job_journal_directory(Some(root.join("Jobs")));
    second.set_job_journal_directory(Some(root.join("Jobs")));
    let mut first_work = start(&first, &root, &root.join("first.png"));
    let mut second_work = start(&second, &root, &root.join("second.png"));
    let mut reloaded_work = None::<Work>;
    emit(
        json!({"event":"ready","pid":std::process::id(),"first":first_work.address,"second":second_work.address}),
    );
    for command in std::io::stdin().lock().lines() {
        match command.unwrap().as_str() {
            "snapshot" => emit(
                json!({"event":"snapshot","first":first_work.jobs.record(COLLISION),"second":second_work.jobs.record(COLLISION),
                    "reloaded":reloaded_work.as_ref().and_then(|work| work.jobs.record(work.id.as_str()))}),
            ),
            "finish_first" => emit(json!({"event":"first_settled","actual":first_work.finish()})),
            "replace_first" => {
                // The actual same-document replacement is allowed only after
                // the old worker physically settles; no fake quiescence.
                first
                    .replace_document(Session::open_package(&package).unwrap())
                    .unwrap();
                first_work = start(&first, &root, &root.join("replacement.png"));
                emit(json!({"event":"replaced","first":first_work.address}));
            }
            "reload_first" => {
                // Actual in-place same-UUID JSON replacement keeps the registry
                // and the original worker, but rotates its document epoch.
                let project = first.project_json().unwrap();
                first.load_project_json(&project).unwrap();
                let work = start_with_id(
                    &first,
                    &root,
                    &root.join("reloaded.png"),
                    JobId::from_raw("00000000-0000-4000-8000-000000000684"),
                );
                emit(json!({"event":"reloaded","address":work.address,"id":work.id}));
                reloaded_work = Some(work);
            }
            "finish_reloaded" => emit(
                json!({"event":"reloaded_settled","actual":reloaded_work.as_mut().unwrap().finish()}),
            ),
            "finish_second" => {
                emit(json!({"event":"second_settled","actual":second_work.finish()}))
            }
            "quit" => break,
            _ => panic!("unknown fixture command"),
        }
    }
}

struct Owner {
    child: Child,
    input: ChildStdin,
    events: mpsc::Receiver<Value>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Owner {
    fn command(&mut self, command: &str, event: &str) -> Value {
        writeln!(self.input, "{command}").unwrap();
        self.input.flush().unwrap();
        self.event(event)
    }
    fn event(&self, event: &str) -> Value {
        let value = self.events.recv_timeout(WAIT).unwrap();
        assert_eq!(value["event"], event);
        value
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn spawn_owner(root: &Path) -> (Session, Owner, Value) {
    let source = root.join("square.geojson");
    std::fs::write(
        &source,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
    )
    .unwrap();
    let mut reader = Session::new("Process collision fixture");
    reader.import_vector(&source, None).unwrap();
    reader.save_package(&root.join("Original.bcarto")).unwrap();
    reader.set_job_journal_directory(Some(root.join("Jobs")));
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "job_cancel::tests::process::colliding_owner_fixture_process",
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
    let thread = std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Some((_, value)) = line.split_once(PREFIX) {
                if send.send(serde_json::from_str(value).unwrap()).is_err() {
                    break;
                }
            }
        }
    });
    let owner = Owner {
        child,
        input,
        events,
        reader: Some(thread),
    };
    let ready = owner.event("ready");
    assert_ne!(ready["pid"].as_u64().unwrap(), std::process::id() as u64);
    (reader, owner, ready)
}

#[test]
fn actual_process_collision_and_same_uuid_replacement_refuse_old_targets() {
    let root = tempfile::tempdir().unwrap();
    let (mut reader, mut owner, ready) = spawn_owner(root.path());
    let first: JobCancelAddress = serde_json::from_value(ready["first"].clone()).unwrap();
    let second: JobCancelAddress = serde_json::from_value(ready["second"].clone()).unwrap();
    assert_ne!(first.registry_id, second.registry_id);
    assert_ne!(first.incarnation_id, second.incarnation_id);
    let id = JobId::from_raw(COLLISION);
    let original_target = target(&first, &id);
    // A real colliding ID exists in the second registry, in the very same owner
    // PID. A target for the first registry still cannot cancel it.
    refused(
        exchange(
            &second,
            Action::Cancel {
                target: original_target.clone(),
            },
        )
        .unwrap(),
    );
    assert!(
        cancel_job_from_local_host(&mut reader, COLLISION)
            .unwrap_err()
            .to_string()
            .contains("multiple journal owners")
    );
    for wrong in [
        JobCancelTarget {
            owner_nonce: uuid::Uuid::new_v4(),
            ..original_target.clone()
        },
        JobCancelTarget {
            registration_id: Some(uuid::Uuid::new_v4()),
            ..original_target.clone()
        },
        JobCancelTarget {
            entry_nonce: uuid::Uuid::new_v4(),
            ..original_target.clone()
        },
        JobCancelTarget {
            incarnation_id: uuid::Uuid::new_v4(),
            ..original_target.clone()
        },
    ] {
        refused(exchange(&first, Action::Cancel { target: wrong }).unwrap());
    }
    let untouched = owner.command("snapshot", "snapshot");
    assert_eq!(untouched["first"]["state"], "running");
    assert_eq!(untouched["second"]["state"], "running");
    assert!(
        cancel_remote(first.clone(), id.clone())
            .unwrap()
            .acknowledged
    );
    let settled = owner.command("finish_first", "first_settled");
    assert_eq!(settled["actual"]["success"], false);
    assert!(!root.path().join("first.png").exists());
    let replacement = owner.command("replace_first", "replaced");
    let replacement: JobCancelAddress =
        serde_json::from_value(replacement["first"].clone()).unwrap();
    assert_eq!(first.document_id, replacement.document_id);
    assert_ne!(first.registry_id, replacement.registry_id);
    assert_ne!(first.incarnation_id, replacement.incarnation_id);
    refused(
        exchange(
            &replacement,
            Action::Cancel {
                target: original_target,
            },
        )
        .unwrap(),
    );
    let untouched = owner.command("snapshot", "snapshot");
    assert_eq!(untouched["first"]["state"], "running");
    assert_eq!(untouched["second"]["state"], "running");
    assert!(cancel_remote(replacement, id).unwrap().acknowledged);
    assert_eq!(
        owner.command("finish_first", "first_settled")["actual"]["success"],
        false
    );
    let second = owner.command("finish_second", "second_settled");
    assert_eq!(second["actual"]["success"], true);
    assert!(
        std::fs::read(root.path().join("second.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    assert!(!root.path().join("replacement.png").exists());
}

#[test]
fn actual_process_same_uuid_json_reload_preserves_old_worker_and_rotates_new_job_identity() {
    let root = tempfile::tempdir().unwrap();
    let (_reader, mut owner, ready) = spawn_owner(root.path());
    let original: JobCancelAddress = serde_json::from_value(ready["first"].clone()).unwrap();
    let original_id = JobId::from_raw(COLLISION);
    let old_file = std::fs::read_dir(
        root.path()
            .join("Jobs")
            .join(original.document_id.to_string()),
    )
    .unwrap()
    .filter_map(|entry| {
        let path = entry.ok()?.path();
        let text = std::fs::read_to_string(&path).ok()?;
        let header: JournalHeader = serde_json::from_str(text.lines().next()?).ok()?;
        (header.cancel?.owner_nonce == original.owner_nonce).then_some(path)
    })
    .next()
    .unwrap();
    let old_file = std::fs::File::open(old_file).unwrap();
    let reloaded = owner.command("reload_first", "reloaded");
    let new_address: JobCancelAddress =
        serde_json::from_value(reloaded["address"].clone()).unwrap();
    let new_id: JobId = serde_json::from_value(reloaded["id"].clone()).unwrap();
    assert_eq!(original.document_id, new_address.document_id);
    assert_eq!(
        original.registry_id, new_address.registry_id,
        "actual JSON reload keeps the registry"
    );
    assert_eq!(
        original.endpoint, new_address.endpoint,
        "the registry keeps one listener"
    );
    assert_ne!(original.incarnation_id, new_address.incarnation_id);
    assert_ne!(original.owner_nonce, new_address.owner_nonce);
    let actual_target = target(&new_address, &new_id);
    assert_eq!(actual_target.incarnation_id, new_address.incarnation_id);
    refused(
        exchange(
            &original,
            Action::InspectTarget {
                address: original.clone(),
                job_id: new_id.clone(),
            },
        )
        .unwrap(),
    );
    let mut stale = actual_target;
    stale.incarnation_id = original.incarnation_id;
    stale.owner_nonce = original.owner_nonce;
    refused(exchange(&new_address, Action::Cancel { target: stale }).unwrap());
    let running = owner.command("snapshot", "snapshot");
    assert_eq!(running["first"]["state"], "running");
    assert_eq!(running["reloaded"]["state"], "running");
    // SAFETY: this actual separate-process reader owns fd. The original writer
    // remains locked while its original export callback is physically held.
    assert_ne!(
        unsafe { libc::flock(old_file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
        0
    );
    assert!(cancel_remote(original, original_id).unwrap().acknowledged);
    assert_eq!(
        owner.command("finish_first", "first_settled")["actual"]["success"],
        false
    );
    // SAFETY: the original actual worker is settled. The new worker remains
    // live but must not keep or receive the old journal's writer lock.
    assert_eq!(
        unsafe { libc::flock(old_file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
        0
    );
    assert!(cancel_remote(new_address, new_id).unwrap().acknowledged);
    assert_eq!(
        owner.command("finish_reloaded", "reloaded_settled")["actual"]["success"],
        false
    );
    assert_eq!(
        owner.command("finish_second", "second_settled")["actual"]["success"],
        true
    );
    assert!(!root.path().join("first.png").exists());
    assert!(!root.path().join("reloaded.png").exists());
}

#[test]
fn endpoint_limit_fixture_process() {
    let Some(root) = std::env::var_os("CARTO_683_ENDPOINT_LIMIT_FIXTURE").map(PathBuf::from) else {
        return;
    };
    let mut owners = Vec::new();
    let mut work = Vec::new();
    for index in 0..MAX_ENDPOINTS {
        let mut owner = Session::new(&format!("Endpoint owner {index}"));
        owner.set_job_journal_directory(Some(root.join("Jobs")));
        work.push(handle(&owner));
        owners.push(owner);
    }
    assert_eq!(ENDPOINTS.load(Ordering::Acquire), MAX_ENDPOINTS);
    let source = root.join("square.geojson");
    std::fs::write(
        &source,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
    )
    .unwrap();
    let mut owner = Session::new("Ordinary export after endpoint refusal");
    owner.import_vector(&source, None).unwrap();
    owner.set_job_journal_directory(Some(root.join("Jobs")));
    let output = root.join("ordinary.png");
    owner
        .export_raster(
            &output,
            &RasterExportOptions {
                format: RasterFormat::Png,
                size: ExportSize::Pixels {
                    width: 32,
                    height: 32,
                    dpi: 72.0,
                },
                ..Default::default()
            },
            &mut |_| true,
        )
        .unwrap();
    assert!(std::fs::read(output).unwrap().starts_with(b"\x89PNG"));
    let file = std::fs::read_dir(root.join("Jobs").join(owner.document_id().to_string()))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = std::fs::read_to_string(file).unwrap();
    let header: JournalHeader = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert!(
        header.cancel.is_none(),
        "transport refusal must not advertise a fake endpoint"
    );
    assert_eq!(owner.job_list().last().unwrap().state, JobState::Completed);
    let previous = std::fs::read(root.join("ordinary.png")).unwrap();
    let jobs = owner.jobs();
    let job = owner
        .prepare_raster_export(&RasterExportOptions {
            format: RasterFormat::Png,
            size: ExportSize::Pixels {
                width: 32,
                height: 1024,
                dpi: 72.0,
            },
            ..Default::default()
        })
        .unwrap();
    let cancelled = job.run_registered(
        &jobs,
        JobRequest::default(),
        &root.join("ordinary.png"),
        &mut |progress| {
            if progress.done_rows == 1 {
                let running = jobs
                    .list()
                    .into_iter()
                    .find(|record| record.state == JobState::Running)
                    .unwrap();
                assert!(
                    jobs.cancel(running.id.as_str()).unwrap(),
                    "owned cancellation never needs an endpoint"
                );
            }
            true
        },
    );
    assert!(matches!(cancelled, Err(SessionError::Cancelled)));
    assert_eq!(std::fs::read(root.join("ordinary.png")).unwrap(), previous);
    for handle in work {
        handle.finish(Ok(()), Vec::new(), None).unwrap();
    }
    drop(owners);
}

#[test]
fn endpoint_limit_refuses_transport_without_failing_ordinary_export() {
    let root = tempfile::tempdir().unwrap();
    // An isolated actual child avoids mutating another parallel test's global
    // endpoint budget. It still exercises the real fixed limit and publisher.
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "job_cancel::tests::process::endpoint_limit_fixture_process",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("CARTO_683_ENDPOINT_LIMIT_FIXTURE", root.path())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                assert!(status.success());
                break;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("endpoint-limit fixture did not settle before hang deadline: {result:?}");
            }
        }
    }
}
