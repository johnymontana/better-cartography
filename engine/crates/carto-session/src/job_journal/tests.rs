//! The job journal across sessions (#538). Two sessions in one process
//! stand in for two processes: each journal file has its own descriptor and
//! `flock` lock, so a reader in this process sees the other session exactly
//! as it would see another process. Every wait on a worker is bounded
//! (`recv_timeout`).

use super::*;
use crate::jobs::JobProgress;
use crate::{
    ExportSize, JobRequest, JobSpec, JobTicket, RasterExportOptions, RasterFormat, Session, Started,
};
use std::sync::mpsc;

const WAIT: Duration = Duration::from_secs(5);

const SQUARE: &str = r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
    "properties": {}, "geometry": {"type": "Polygon",
    "coordinates": [[[0, 0], [30, 0], [30, 30], [0, 30], [0, 0]]]}}]}"#;

fn square_session(dir: &Path) -> Session {
    let path = dir.join("square.geojson");
    std::fs::write(&path, SQUARE).unwrap();
    let mut session = Session::new("journal");
    session.import_vector(&path, None).unwrap();
    session
}

/// The fixture's own import (a `data.vector.import` job since #505).
const FIXTURE_IMPORT: Option<&str> = Some("data.vector.import");

/// `session`'s jobs other than the fixture's import.
fn exports(session: &Session) -> Vec<JobRecord> {
    session
        .job_list()
        .into_iter()
        .filter(|r| r.operation_id.as_deref() != FIXTURE_IMPORT)
        .collect()
}

/// Many strips, so a test can hold the export at its first one.
fn tall() -> RasterExportOptions {
    RasterExportOptions {
        format: RasterFormat::Png,
        size: ExportSize::Pixels {
            width: 64,
            height: 2048,
            dpi: 72.0,
        },
        ..RasterExportOptions::default()
    }
}

fn keyed(key: &str) -> JobRequest {
    JobRequest {
        idempotency_key: Some(key.into()),
        label: None,
    }
}

/// A saved package and a second session of the same document, both
/// journaling under `root`: "process" A and "process" B.
fn two_sessions(dir: &Path, root: &Path) -> (Session, Session) {
    let mut a = square_session(dir);
    let package = dir.join("journal.bcarto");
    // Create the saved fixture through the immutable trusted writer. Its
    // preparation is outside the journal/export behavior under test.
    let contents = a
        .complete_package_write(a.snapshot_package_write().unwrap().prepare().unwrap())
        .unwrap();
    contents.write_atomic_new(&package).unwrap();
    assert!(a.record_package_write(&contents, package.clone()));
    a.set_job_journal_directory(Some(root.to_path_buf()));
    let mut b = Session::open_package(&package).unwrap();
    assert_eq!(a.document_id(), b.document_id());
    b.set_job_journal_directory(Some(root.to_path_buf()));
    (a, b)
}

/// An export of a session held at its first strip until `release` is sent.
struct Held {
    id: String,
    release: mpsc::Sender<()>,
    finished: mpsc::Receiver<bool>,
}

/// Keep the new retirement regression's real worker from outliving its
/// fixture when an assertion fails before its explicit release.
struct SettleHeldOnDrop<'a> {
    held: &'a Held,
    settled: bool,
}

impl Drop for SettleHeldOnDrop<'_> {
    fn drop(&mut self) {
        if !self.settled {
            let _ = self.held.release.send(());
            let _ = self.held.finished.recv_timeout(WAIT);
        }
    }
}

fn hold_export(a: &Session, path: PathBuf) -> Held {
    hold_export_with(a, path, JobRequest::default())
}

/// [`hold_export`] of a job registered with `request`.
fn hold_export_with(a: &Session, path: PathBuf, request: JobRequest) -> Held {
    let job = a.prepare_raster_export(&tall()).unwrap();
    let jobs = a.jobs();
    let (reached, at_strip) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let result = job.run_registered(&jobs, request, &path, &mut |p| {
            if p.done_rows == 1 {
                reached.send(()).unwrap();
                released.recv_timeout(WAIT).expect("released");
            }
            true
        });
        let _ = done.send(result.is_ok());
    });
    at_strip.recv_timeout(WAIT).expect("the export runs");
    let id = a
        .job_list()
        .into_iter()
        .find(|r| r.state == JobState::Running)
        .expect("a running job")
        .id
        .to_string();
    Held {
        id,
        release,
        finished,
    }
}

fn record(id: &str, state: JobState, key: Option<&str>) -> JobRecord {
    JobRecord {
        id: JobId::from_raw(id),
        kind: JobKind::Export,
        operation_id: Some("export.raster.run".into()),
        idempotency_key: key.map(str::to_string),
        label: "Export map.png".into(),
        state,
        cancel_requested: false,
        progress: None,
        outputs: Vec::new(),
        result: None,
        diagnostic: None,
        recovery_directory: None,
    }
}

fn event_line(sequence: u64, job: JobRecord) -> String {
    serde_json::to_string(&JobEvent { sequence, job }).unwrap()
}

fn header_line(document_id: DocumentId, pid: u32, started_unix: u64) -> String {
    serde_json::to_string(&JournalHeader {
        journal: JOURNAL_VERSION,
        document_id,
        pid,
        started_unix,
        cancel: None,
    })
    .unwrap()
}

const X: &str = "00000000-0000-4000-8000-000000000001";
const Y: &str = "00000000-0000-4000-8000-000000000002";

#[derive(Default)]
struct Recorder(Mutex<Vec<JobEvent>>);

impl JobObserver for Recorder {
    fn job_event(&self, event: &JobEvent) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[test]
fn journal_writes_a_header_then_one_event_per_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let mut s = square_session(dir.path());
    let journal_dir = root.join(s.document_id().to_string());
    s.set_job_journal_directory(Some(root.clone()));
    assert!(!root.exists(), "nothing is created before the first event");

    let recorder = Arc::new(Recorder::default());
    s.set_job_observer(Some(recorder.clone()));
    let out = dir.path().join("map.png");
    s.export_raster(&out, &tall(), &mut |_| true).unwrap();

    let files = journal_files(&journal_dir);
    assert_eq!(files.len(), 1, "{files:?}");
    let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
    let parts: Vec<&str> = name.trim_end_matches(".jsonl").split('-').collect();
    assert_eq!(parts.len(), 3, "{name}");
    assert_eq!(parts[0].len(), 13, "unix milliseconds: {name}");
    assert_eq!(parts[1], std::process::id().to_string());
    assert_eq!(parts[2].len(), 8, "nonce: {name}");

    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.ends_with('\n'));
    let mut lines = text.lines();
    let header: JournalHeader = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(header.journal, JOURNAL_VERSION);
    assert_eq!(header.document_id, s.document_id());
    assert_eq!(header.pid, std::process::id());
    let events: Vec<JobEvent> = lines.map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(
        events,
        recorder.0.lock().unwrap().clone(),
        "one line per event"
    );
    assert_eq!(events.first().unwrap().job.state, JobState::Queued);
    let last = &events.last().unwrap().job;
    assert_eq!(last.state, JobState::Completed);
    assert_eq!(last.outputs[0].path, out);
    // The line is what `carto --events export` prints: `id`, flattened.
    let raw: serde_json::Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert!(raw["id"].is_string() && raw["sequence"].is_u64(), "{raw}");
}

#[test]
fn another_session_lists_a_live_job_of_this_process_as_running_then_completed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (a, b) = two_sessions(dir.path(), &root);
    assert!(b.job_list().is_empty());
    let held = hold_export(&a, dir.path().join("tall.png"));

    let seen = b.job_list();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].id.as_str(), held.id);
    assert_eq!(seen[0].state, JobState::Running);
    assert_eq!(seen[0].progress.as_ref().unwrap().stage, "strips");
    assert_eq!(b.job_record(&held.id).unwrap().state, JobState::Running);

    held.release.send(()).unwrap();
    assert!(held.finished.recv_timeout(WAIT).expect("the export ends"));
    let seen = b.job_list();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].state, JobState::Completed);
    assert!(seen[0].outputs[0].published);
    // A's own list holds its job once, not again from the journal.
    assert_eq!(exports(&a).len(), 1);
}

#[test]
fn a_gone_process_journal_reads_live_records_as_unknown_effect() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let mut s = Session::new("reader");
    let document = s.document_id();
    let journal_dir = root.join(document.to_string());
    std::fs::create_dir_all(&journal_dir).unwrap();
    // A process that crashed mid-export: no lock is held on its file.
    let lines = [
        header_line(document, 4_000_000, 1_700_000_000),
        event_line(1, record(X, JobState::Queued, Some("k"))),
        event_line(2, record(Y, JobState::Queued, None)),
        event_line(3, record(X, JobState::Running, Some("k"))),
        event_line(4, record(Y, JobState::Running, None)),
        event_line(5, record(Y, JobState::Completed, None)),
    ];
    std::fs::write(
        journal_dir.join("1700000000000-4000000-deadbeef.jsonl"),
        lines.join("\n") + "\n",
    )
    .unwrap();
    s.set_job_journal_directory(Some(root.clone()));

    let list = s.job_list();
    assert_eq!(list.len(), 2, "{list:?}");
    let x = list.iter().find(|r| r.id.as_str() == X).unwrap();
    assert_eq!(x.state, JobState::UnknownEffect);
    assert_eq!(
        x.diagnostic.as_deref(),
        Some(
            "the process that ran this job (pid 4000000, started 2023-11-14T22:13:20Z) \
             is gone before it reported an end"
        )
    );
    let y = list.iter().find(|r| r.id.as_str() == Y).unwrap();
    assert_eq!(y.state, JobState::Completed);
    assert_eq!(y.diagnostic, None, "terminal records read as written");
    assert_eq!(JobJournal::read_all(&root, document), list);
    // A gone job is terminal: cancel is `false`, its key returns it.
    assert!(!s.cancel_job(X).unwrap());
    match s
        .jobs()
        .register(JobSpec::export("export.raster.run", keyed("k")))
    {
        Ok(JobTicket::Existing(r)) => assert_eq!(r.state, JobState::UnknownEffect),
        _ => panic!("the gone process's keyed job is returned"),
    }
}

#[test]
fn a_keyed_export_of_another_session_is_existing_and_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (a, b) = two_sessions(dir.path(), &root);
    let first = dir.path().join("first.png");
    let job = a.prepare_raster_export(&tall()).unwrap();
    let started = job
        .run_registered(&a.jobs(), keyed("op:run:1"), &first, &mut |_| true)
        .unwrap();
    assert!(matches!(started, Started::New(_)), "a new key starts a job");
    let id = exports(&a)[0].id.clone();
    assert!(first.exists());

    let second = dir.path().join("second.png");
    let job = b.prepare_raster_export(&tall()).unwrap();
    match job
        .run_registered(&b.jobs(), keyed("op:run:1"), &second, &mut |_| true)
        .unwrap()
    {
        Started::Existing(record) => {
            assert_eq!(record.id, id);
            assert_eq!(record.state, JobState::Completed);
            assert_eq!(record.outputs[0].path, first);
        }
        Started::New(_) => panic!("the key of another session started a second export"),
    }
    assert!(!second.exists(), "nothing was written");
    assert_eq!(b.job_list().len(), 1, "B registered no job of its own");
    // Another key still runs.
    let job = b.prepare_raster_export(&tall()).unwrap();
    assert!(matches!(
        job.run_registered(&b.jobs(), keyed("op:run:2"), &second, &mut |_| true)
            .unwrap(),
        Started::New(_)
    ));
    assert!(second.exists());
}

#[test]
fn unkeyed_import_churn_keeps_keyed_journal_listings_and_public_retries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (mut a, mut b) = two_sessions(dir.path(), &root);
    let source = dir.path().join("square.geojson");
    let output = dir.path().join("kept.png");
    assert!(matches!(
        a.prepare_raster_export(&tall())
            .unwrap()
            .run_registered(&a.jobs(), keyed("export:kept"), &output, &mut |_| true)
            .unwrap(),
        Started::New(_)
    ));
    a.import_vector_job(&source, None, keyed("import:kept"))
        .unwrap()
        .into_new()
        .unwrap();
    let export = a.existing_job(&keyed("export:kept")).unwrap();
    let import = a.existing_job(&keyed("import:kept")).unwrap();
    // Cache the original file before the append-only import churn.
    assert_eq!(b.job_list(), vec![export.clone(), import.clone()]);
    let journal = b.jobs().journal().unwrap();
    let before_parses = journal.parses();
    for n in 0..(TERMINAL_RECORDS * 2) {
        if n % 2 == 0 {
            a.import_vector(&source, None).unwrap();
        } else {
            a.import_file(&source, None).unwrap();
        }
    }
    let displayed = b.job_list();
    assert_eq!(displayed, a.jobs().list());
    assert_eq!(displayed.len(), TERMINAL_RECORDS + 2);
    assert_eq!(displayed[0], export);
    assert_eq!(displayed[1], import);
    // The bounded capability projection must use the same independent windows
    // as the native list. Traverse stable UUID pages without cloning the full
    // journal payloads or increasing the existing per-page bound.
    let registry = b.jobs();
    let mut cursor = None;
    let mut inspected = std::collections::HashSet::new();
    let mut complete = false;
    for _ in 0..16 {
        let page = registry
            .inspection_page(b.document_id().to_string(), None, cursor.as_deref(), 16)
            .unwrap();
        assert!(page.jobs.len() <= 16);
        for inspection in page.jobs {
            assert!(inspected.insert(inspection.record.id));
        }
        cursor = page.next_after_job_id;
        if cursor.is_none() {
            complete = true;
            break;
        }
    }
    assert!(complete, "the finite unchanged registry pages terminate");
    assert_eq!(
        inspected,
        displayed.iter().map(|record| record.id.clone()).collect(),
        "bounded foreign inspection preserves keyed outcomes through unkeyed churn"
    );
    assert_eq!(
        journal.parses(),
        before_parses + 1,
        "the append is parsed once"
    );
    let recorded = JobJournal::read_all(&root, a.document_id());
    assert_eq!(recorded.len(), TERMINAL_RECORDS * 2 + 2);
    assert!(
        recorded
            .iter()
            .all(|record| record.state == JobState::Completed)
    );
    assert_eq!(recorded[0], export);
    assert_eq!(recorded[1], import);
    assert_eq!(
        displayed[2..],
        recorded[recorded.len() - TERMINAL_RECORDS..]
    );
    let project = b.project_json().unwrap();
    std::fs::remove_file(&source).unwrap();
    std::fs::remove_file(&output).unwrap();
    match b
        .prepare_raster_export(&tall())
        .unwrap()
        .run_registered(&b.jobs(), keyed("export:kept"), &output, &mut |_| true)
        .unwrap()
    {
        Started::Existing(record) => assert_eq!(record, export),
        Started::New(_) => panic!("journal retry published another export"),
    }
    match b
        .import_file_job(&source, None, keyed("import:kept"))
        .unwrap()
    {
        Started::Existing(record) => assert_eq!(record, import),
        Started::New(_) => panic!("journal retry imported another layer"),
    }
    assert!(!output.exists());
    assert_eq!(b.project_json().unwrap(), project);
    assert_eq!(
        journal.parses(),
        before_parses + 1,
        "lookups reused the parse"
    );
    assert_eq!(JobJournal::read_all(&root, a.document_id()), recorded);
    drop(a);
    assert_eq!(
        b.job_list(),
        displayed,
        "completed outcomes survive writer exit"
    );
}

#[test]
fn journal_terminal_windows_are_bounded_across_files_without_truncating_key_history() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (a, b) = two_sessions(dir.path(), &root);
    let mut c = Session::new("Second writer");
    c.load_project_json(&a.project_json().unwrap()).unwrap();
    c.set_job_journal_directory(Some(root.clone()));
    let queued = match a
        .register_job(JobSpec::import("data.vector.import", keyed("still:queued")))
        .unwrap()
    {
        JobTicket::New(handle) => handle,
        JobTicket::Existing(_) => panic!("a fresh live key"),
    };
    let running = match c
        .register_job(JobSpec::export("export.raster.run", JobRequest::default()))
        .unwrap()
    {
        JobTicket::New(handle) => handle,
        JobTicket::Existing(_) => panic!("a fresh live job"),
    };
    running.start().unwrap();
    let mut earliest = None;
    for (writer_number, writer) in [&a, &c].into_iter().enumerate() {
        for n in 0..(TERMINAL_RECORDS + 3) {
            for request in [
                keyed(&format!("writer:{writer_number}:{n}")),
                JobRequest::default(),
            ] {
                let mut spec = JobSpec::import("terrain.pipeline.run", request);
                spec.kind = JobKind::Terrain;
                let handle = match writer.register_job(spec).unwrap() {
                    JobTicket::New(handle) => handle,
                    JobTicket::Existing(_) => panic!("a distinct job"),
                };
                let id = handle.id().to_string();
                handle.finish(Ok(()), Vec::new(), None).unwrap();
                if earliest.is_none() {
                    earliest = writer.job_record(&id);
                }
            }
        }
    }
    let displayed = b.job_list();
    assert_eq!(displayed.len(), 2 + TERMINAL_RECORDS * 2);
    assert_eq!(
        displayed
            .iter()
            .find(|record| record.id == *queued.id())
            .unwrap()
            .state,
        JobState::Queued
    );
    assert_eq!(
        displayed
            .iter()
            .find(|record| record.id == *running.id())
            .unwrap()
            .state,
        JobState::Running
    );
    for keyed in [false, true] {
        assert_eq!(
            displayed
                .iter()
                .filter(|record| record.state.is_terminal()
                    && record.idempotency_key.is_some() == keyed)
                .count(),
            TERMINAL_RECORDS,
            "one shared displayed window per class, not one per file"
        );
    }
    let journal = b.jobs().journal().unwrap();
    let all = journal.read_others();
    assert_eq!(all, displayed);
    let recorded = JobJournal::read_all(&root, a.document_id());
    assert_eq!(recorded.len(), 2 + (TERMINAL_RECORDS + 3) * 4);
    let earliest = earliest.unwrap();
    assert!(!displayed.iter().any(|record| record.id == earliest.id));
    assert_eq!(journal.record(earliest.id.as_str()), Some(earliest.clone()));
    assert_eq!(
        journal.find_key(earliest.idempotency_key.as_deref().unwrap()),
        Some(earliest.clone())
    );
    match b
        .register_job(JobSpec::export(
            "export.raster.run",
            keyed(earliest.idempotency_key.as_deref().unwrap()),
        ))
        .unwrap()
    {
        JobTicket::Existing(record) => assert_eq!(record, earliest),
        JobTicket::New(_) => panic!("displayed-window expiry truncated journal retry history"),
    }
    queued.finish(Ok(()), Vec::new(), None).unwrap();
    running.finish(Ok(()), Vec::new(), None).unwrap();
}

#[test]
fn cancel_of_another_processs_job_is_refused_live_and_already_finished_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (a, mut b) = two_sessions(dir.path(), &root);
    let held = hold_export(&a, dir.path().join("tall.png"));

    let refused = b.cancel_job(&held.id).unwrap_err().to_string();
    assert!(
        refused.contains(&format!(
            "job {} was started by another process (pid {})",
            held.id,
            std::process::id()
        )) && refused.contains("cancel it where it runs"),
        "{refused}"
    );
    assert!(
        !a.job_record(&held.id).unwrap().cancel_requested,
        "B's refusal did not touch A's job"
    );
    assert!(
        b.jobs().cancel(&held.id).is_err(),
        "the registry refuses too"
    );

    held.release.send(()).unwrap();
    assert!(held.finished.recv_timeout(WAIT).expect("the export ends"));
    assert!(!b.cancel_job(&held.id).unwrap(), "already finished");
    assert!(matches!(
        b.cancel_job(X),
        Err(SessionError::JobNotFound(id)) if id == X
    ));
}

#[test]
fn a_truncated_last_line_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let mut s = Session::new("reader");
    let document = s.document_id();
    let journal_dir = root.join(document.to_string());
    std::fs::create_dir_all(&journal_dir).unwrap();
    let completed = event_line(3, record(X, JobState::Completed, None));
    let text = [
        header_line(document, 4_000_001, 1_700_000_000),
        event_line(1, record(X, JobState::Queued, None)),
        "not json".to_string(),
        event_line(2, record(X, JobState::Running, None)),
    ]
    .join("\n")
        + "\n"
        + &completed[..completed.len() / 2];
    std::fs::write(
        journal_dir.join("1700000000000-4000001-0badf00d.jsonl"),
        text,
    )
    .unwrap();
    // A file of another document, and one whose header was cut off, add
    // nothing.
    let foreign = header_line(DocumentId::new(), 4_000_002, 1)
        + "\n"
        + &event_line(1, record(Y, JobState::Queued, None))
        + "\n";
    std::fs::write(
        journal_dir.join("1700000000001-4000002-00000000.jsonl"),
        foreign,
    )
    .unwrap();
    std::fs::write(
        journal_dir.join("1700000000002-4000003-00000000.jsonl"),
        "{\"journal\":1,",
    )
    .unwrap();
    s.set_job_journal_directory(Some(root));

    let list = s.job_list();
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].id.as_str(), X);
    assert_eq!(
        list[0].state,
        JobState::UnknownEffect,
        "the half-written completed event is not read"
    );
}

#[test]
fn save_as_rekeys_the_journal_to_the_new_document_id() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let mut s = square_session(dir.path());
    s.set_job_journal_directory(Some(root.clone()));
    let original = s.document_id();
    let copy = s.fork_document_identity();
    assert_ne!(original, copy);
    s.export_raster(&dir.path().join("copy.png"), &tall(), &mut |_| true)
        .unwrap();
    assert!(journal_files(&root.join(original.to_string())).is_empty());
    assert_eq!(journal_files(&root.join(copy.to_string())).len(), 1);
    let recorded = JobJournal::read_all(&root, copy);
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].state, JobState::Completed);
    assert!(JobJournal::read_all(&root, original).is_empty());

    // Loading another project re-keys it again; setting the same root for
    // the same id keeps the journal (no second file).
    let json = carto_core::Project::new("other").to_json().unwrap();
    s.load_project_json(&json).unwrap();
    let other = s.document_id();
    assert_ne!(other, copy);
    s.export_raster(&dir.path().join("other.png"), &tall(), &mut |_| true)
        .unwrap();
    assert_eq!(journal_files(&root.join(other.to_string())).len(), 1);
    s.set_job_journal_directory(Some(root.clone()));
    s.export_raster(&dir.path().join("again.png"), &tall(), &mut |_| true)
        .unwrap();
    assert_eq!(journal_files(&root.join(other.to_string())).len(), 1);
    assert_eq!(JobJournal::read_all(&root, other).len(), 2);
}

#[test]
fn old_journals_of_gone_processes_are_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let document = DocumentId::new();
    let journal_dir = root.join(document.to_string());
    std::fs::create_dir_all(&journal_dir).unwrap();
    let write = |name: String| {
        let path = journal_dir.join(name);
        let text = header_line(document, 1, 1)
            + "\n"
            + &event_line(1, record(X, JobState::Completed, None))
            + "\n";
        std::fs::write(&path, text).unwrap();
        path
    };
    // The oldest name, but its writer is alive: it is never removed.
    let live = write(format!("{:013}-1-aaaaaaaa.jsonl", 0));
    let held = File::open(&live).unwrap();
    lock(&held, libc::LOCK_EX).unwrap();
    // 70 gone writers, oldest first; one of the newest 64 is 8 days old.
    let gone: Vec<PathBuf> = (10..80)
        .map(|n| write(format!("{n:013}-1-bbbbbbbb.jsonl")))
        .collect();
    let stale = &gone[65];
    File::options()
        .write(true)
        .open(stale)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(8 * 24 * 60 * 60))
        .unwrap();

    let _journal = JobJournal::open(&root, document);
    let left = journal_files(&journal_dir);
    assert!(left.contains(&live), "a live writer's file stays");
    assert!(!left.contains(stale), "an 8-day-old file is removed");
    for removed in &gone[..6] {
        assert!(!left.contains(removed), "beyond the 64 newest: {removed:?}");
    }
    assert_eq!(left.len(), 71 - 6 - 1, "{left:?}");
    drop(held);
}

/// Act at the actual create_new-to-flock window, independently of the
/// create() retry loop. A one-attempt create() still executes this hook.
fn prune_first_stages(journal: &JobJournal, count: usize) -> Arc<Mutex<Vec<PathBuf>>> {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let captured = paths.clone();
    *journal.stage_hook.lock().unwrap() = Some(Box::new(move |point, path, _file| {
        if point != StagePoint::Created {
            return;
        }
        let mut paths = captured.lock().unwrap();
        assert!(
            paths.len() < 4,
            "create exceeded its initial + three retries"
        );
        assert!(!paths.iter().any(|previous| previous == path));
        paths.push(path.to_path_buf());
        assert!(writer_gone(&File::open(path).unwrap()));
        if paths.len() <= count {
            prune(path.parent().unwrap(), SystemTime::now());
            assert!(!path.exists(), "the real prune unlinked the unlocked tmp");
        }
    }));
    paths
}

#[test]
fn create_restages_when_prune_unlinks_its_tmp() {
    for pruned in [1, 3] {
        let dir = tempfile::tempdir().unwrap();
        let document = DocumentId::new();
        let journal = JobJournal::open(dir.path(), document);
        let paths = prune_first_stages(&journal, pruned);

        let (mut writer, name) = journal.create().expect("a fresh stage publishes");
        let paths = paths.lock().unwrap().clone();
        assert_eq!(paths.len(), pruned + 1);
        assert!(paths.iter().all(|path| !path.exists()));
        assert!(files_with_extension(&journal.directory, "tmp").is_empty());
        let published = journal.directory.join(name);
        assert_eq!(journal_files(&journal.directory), vec![published.clone()]);
        assert!(!writer_gone(&File::open(&published).unwrap()));

        let mut cache = ReadCache::default();
        let files = read_directory(&journal.directory, document, None, &mut cache);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].header.document_id, document);
        assert_eq!(files[0].header.journal, JOURNAL_VERSION);
        assert_eq!(files[0].header.pid, std::process::id());
        assert!(files[0].live.is_empty() && files[0].terminal.is_empty());

        let reader = JobJournal::open(dir.path(), document);
        write_line(
            &mut writer,
            &JobEvent {
                sequence: 1,
                job: record(X, JobState::Running, None),
            },
        )
        .unwrap();
        assert_eq!(reader.read_others()[0].state, JobState::Running);
        drop(writer);
        assert_eq!(reader.read_others()[0].state, JobState::UnknownEffect);
    }
}

#[test]
fn create_stops_after_three_retries_of_unlinked_tmp_files() {
    let dir = tempfile::tempdir().unwrap();
    let journal = JobJournal::open(dir.path(), DocumentId::new());
    let paths = prune_first_stages(&journal, usize::MAX);

    let error = journal.create().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    let paths = paths.lock().unwrap();
    assert_eq!(paths.len(), 4, "initial attempt plus three fresh stages");
    assert!(paths.iter().all(|path| !path.exists()));
    assert!(files_with_extension(&journal.directory, "tmp").is_empty());
    assert!(journal_files(&journal.directory).is_empty());
}

fn assert_stage_error_cleans_tmp(
    fault: StagePoint,
    replacement: impl FnOnce(&Path) -> File + Send + 'static,
    expected_errno: i32,
) {
    let dir = tempfile::tempdir().unwrap();
    let journal = JobJournal::open(dir.path(), DocumentId::new());
    std::fs::create_dir_all(&journal.directory).unwrap();
    let sentinel = journal.directory.join("untouched.probe");
    std::fs::write(&sentinel, b"keep").unwrap();
    let staged = Arc::new(Mutex::new(None));
    let captured = staged.clone();
    let mut replacement = Some(replacement);
    *journal.stage_hook.lock().unwrap() = Some(Box::new(move |point, path, file| {
        if point != fault {
            return;
        }
        assert!(path.is_file(), "stage really created its own temp");
        if point == StagePoint::Locked {
            assert!(!writer_gone(&File::open(path).unwrap()));
        }
        assert!(
            captured
                .lock()
                .unwrap()
                .replace(path.to_path_buf())
                .is_none()
        );
        let replace = replacement.take().expect("one staging attempt");
        // File's assignment closes the old descriptor safely. The actual
        // lock()/write_line() that follows must report the kernel error.
        *file = replace(path);
    }));

    let error = journal.stage().unwrap_err();
    assert_eq!(error.raw_os_error(), Some(expected_errno));
    let path = staged.lock().unwrap().clone().expect("reached the fault");
    assert!(!path.exists(), "the failed stage leaked {path:?}");
    assert!(files_with_extension(&journal.directory, "tmp").is_empty());
    assert!(journal_files(&journal.directory).is_empty());
    assert_eq!(std::fs::read(sentinel).unwrap(), b"keep");
}

#[test]
fn stage_removes_its_tmp_on_real_flock_error() {
    // Linux permits flock on Unix sockets. An O_PATH descriptor refers
    // to the real staged file but cannot be used to acquire a lock.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        assert_stage_error_cleans_tmp(
            StagePoint::Created,
            |path| {
                OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_PATH)
                    .open(path)
                    .unwrap()
            },
            libc::EBADF,
        );
    }

    #[cfg(not(target_os = "linux"))]
    {
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;

        let (socket, _peer) = UnixStream::pair().unwrap();
        let descriptor: OwnedFd = socket.into();
        let socket = File::from(descriptor);
        let expected = lock(&socket, libc::LOCK_EX)
            .expect_err("a socket cannot hold this filesystem lock")
            .raw_os_error()
            .expect("a real kernel error");
        assert_stage_error_cleans_tmp(StagePoint::Created, move |_| socket, expected);
    }
}

#[test]
fn stage_removes_its_tmp_on_real_header_write_error() {
    assert_stage_error_cleans_tmp(
        StagePoint::Locked,
        |path| File::open(path).unwrap(),
        libc::EBADF,
    );
}

#[test]
fn a_reader_never_sees_a_journal_before_its_writer_holds_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let document = DocumentId::new();
    let journal_dir = root.join(document.to_string());
    let writer_journal = JobJournal::open(&root, document);

    // The window #563 closes: a file that exists before its writer locks it
    // reads as the file of a gone writer.
    std::fs::create_dir_all(&journal_dir).unwrap();
    let unlocked = journal_dir.join("window.probe");
    let created = OpenOptions::new()
        .append(true)
        .create_new(true)
        .open(&unlocked)
        .unwrap();
    assert!(writer_gone(&File::open(&unlocked).unwrap()));
    drop(created);
    std::fs::remove_file(&unlocked).unwrap();

    // Staged by hand: created, locked and headed, but not yet a journal.
    let (mut writer, tmp) = writer_journal.stage().unwrap();
    assert_eq!(tmp.extension().unwrap(), "tmp");
    let second = File::open(&tmp).unwrap();
    assert!(
        !writer_gone(&second),
        "the staged file is locked before anyone can list it"
    );
    assert!(
        journal_files(&journal_dir).is_empty(),
        "a .tmp is never listed"
    );
    let mut cache = ReadCache::default();
    assert!(read_directory(&journal_dir, document, None, &mut cache).is_empty());
    // Another "process" opening the journal (which prunes) neither reads
    // nor removes it.
    let reader = JobJournal::open(&root, document);
    assert!(reader.read_others().is_empty());
    assert!(tmp.exists(), "a live writer's staged file is not pruned");

    let name = JobJournal::publish(&tmp).unwrap();
    assert!(!tmp.exists());
    let path = journal_dir.join(&name);
    assert_eq!(journal_files(&journal_dir), vec![path.clone()]);
    assert!(
        !writer_gone(&File::open(&path).unwrap()),
        "visible already locked"
    );
    let files = read_directory(&journal_dir, document, None, &mut cache);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].header.pid, std::process::id());
    assert!(files[0].live.is_empty() && files[0].terminal.is_empty());

    write_line(
        &mut writer,
        &JobEvent {
            sequence: 1,
            job: record(X, JobState::Running, None),
        },
    )
    .unwrap();
    let files = read_directory(&journal_dir, document, None, &mut cache);
    assert_eq!(files[0].live.len(), 1);
    assert_eq!(files[0].live[0].state, JobState::Running);
    assert_eq!(reader.read_others()[0].state, JobState::Running);

    drop(writer);
    let others = reader.read_others();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0].state, JobState::UnknownEffect);
    drop(second);
}

#[test]
fn prune_removes_staged_files_of_gone_writers_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let document = DocumentId::new();
    let journal_dir = root.join(document.to_string());
    std::fs::create_dir_all(&journal_dir).unwrap();
    let header = header_line(document, 1, 1) + "\n";
    let staged = journal_dir.join("0000000000001-1-aaaaaaaa.tmp");
    std::fs::write(&staged, &header).unwrap();
    let held = File::open(&staged).unwrap();
    lock(&held, libc::LOCK_EX).unwrap();
    let orphan = journal_dir.join("0000000000002-1-bbbbbbbb.tmp");
    std::fs::write(&orphan, &header).unwrap();
    // A recent journal of a gone writer, within the 64 newest, stays.
    let recent = journal_dir.join(format!("{:013}-1-cccccccc.jsonl", 3));
    std::fs::write(&recent, &header).unwrap();

    let _journal = JobJournal::open(&root, document);
    assert!(staged.exists(), "a staged file whose writer holds it stays");
    assert!(
        !orphan.exists(),
        "a staged file of a gone writer is removed"
    );
    assert!(recent.exists());
    drop(held);
}

#[test]
fn a_journal_file_is_parsed_once_and_then_only_its_new_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let mut s = Session::new("reader");
    let document = s.document_id();
    let journal_dir = root.join(document.to_string());
    std::fs::create_dir_all(&journal_dir).unwrap();
    const LINES: u64 = 10_000;
    let progress = |done: u64| {
        let mut r = record(X, JobState::Running, Some("k"));
        r.progress = Some(JobProgress {
            stage: "strips".into(),
            done,
            total: Some(LINES + 1),
        });
        r
    };
    let mut text = header_line(document, 4_000_004, 1_700_000_000) + "\n";
    text += &(event_line(1, record(X, JobState::Queued, Some("k"))) + "\n");
    for done in 0..LINES {
        text += &(event_line(done + 2, progress(done)) + "\n");
    }
    let path = journal_dir.join("1700000000000-4000004-cafecafe.jsonl");
    std::fs::write(&path, &text).unwrap();
    // The writer, alive: it holds the lock.
    let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
    lock(&writer, libc::LOCK_EX).unwrap();
    s.set_job_journal_directory(Some(root.clone()));
    let journal = s.jobs().journal().unwrap();

    let started = std::time::Instant::now();
    let first = s.job_list();
    let cold = started.elapsed();
    let started = std::time::Instant::now();
    let second = s.job_list();
    let warm = started.elapsed();
    println!(
        "job list cost on a journal of {} lines ({} bytes): first {cold:?}, cached {warm:?}",
        LINES + 2,
        text.len()
    );
    assert_eq!(journal.parses(), 1, "the second list parsed nothing");
    assert_eq!(journal.parsed_bytes(), text.len(), "the initial input only");
    assert_eq!(first, second);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].state, JobState::Running);
    assert_eq!(first[0].progress.as_ref().unwrap().done, LINES - 1);
    // Record and key lookups reuse the same parse.
    assert_eq!(s.job_record(X).unwrap().state, JobState::Running);
    assert!(matches!(
        s.jobs().register(JobSpec::export("export.raster.run", keyed("k"))),
        Ok(JobTicket::Existing(r)) if r.state == JobState::Running
    ));
    assert_eq!(journal.parses(), 1);
    assert_eq!(
        journal.parsed_bytes(),
        text.len(),
        "lookups reused the parse"
    );

    let appended = JobEvent {
        sequence: LINES + 2,
        job: progress(LINES),
    };
    let appended_bytes = serde_json::to_vec(&appended).unwrap().len() + 1;
    write_line(&mut writer, &appended).unwrap();
    let third = s.job_list();
    assert_eq!(third[0].progress.as_ref().unwrap().done, LINES);
    assert_eq!(journal.parses(), 2, "only the appended line was parsed");
    assert_eq!(
        journal.parsed_bytes(),
        text.len() + appended_bytes,
        "a full reparse on growth must fail this byte-cost assertion"
    );

    drop(writer);
    let fourth = s.job_list();
    assert_eq!(fourth.len(), 1);
    assert_eq!(
        fourth[0].state,
        JobState::UnknownEffect,
        "liveness is rechecked on every call"
    );
    assert_eq!(fourth[0].progress.as_ref().unwrap().done, LINES);
    assert_eq!(journal.parses(), 2, "an unchanged file is not parsed again");
    assert_eq!(
        journal.parsed_bytes(),
        text.len() + appended_bytes,
        "checking writer liveness parses no more bytes"
    );
}

#[test]
fn host_context_cards_list_other_processes_live_jobs_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (a, b) = two_sessions(dir.path(), &root);
    let document = b.document_id();
    // A gone process's history: a finished job and one it never ended.
    std::fs::create_dir_all(root.join(document.to_string())).unwrap();
    let lines = [
        header_line(document, 4_000_005, 1_700_000_000),
        event_line(1, record(X, JobState::Running, None)),
        event_line(2, record(Y, JobState::Completed, None)),
    ];
    std::fs::write(
        root.join(document.to_string())
            .join("1700000000000-4000005-feedface.jsonl"),
        lines.join("\n") + "\n",
    )
    .unwrap();
    let held = hold_export(&a, dir.path().join("tall.png"));

    let list = b.job_list();
    let state = |id: &str| list.iter().find(|r| r.id.as_str() == id).map(|r| r.state);
    assert_eq!(state(X), Some(JobState::UnknownEffect));
    assert_eq!(state(Y), Some(JobState::Completed));
    assert_eq!(state(&held.id), Some(JobState::Running));
    let cards = b.context_snapshot().jobs;
    let ids: Vec<&str> = cards.iter().map(|c| c.job_id.as_str()).collect();
    assert_eq!(ids, vec![held.id.as_str()], "{cards:?}");
    assert_eq!(cards[0].state, "running");

    held.release.send(()).unwrap();
    assert!(held.finished.recv_timeout(WAIT).expect("the export ends"));
    assert!(
        b.context_snapshot().jobs.is_empty(),
        "another process's finished job leaves the cards"
    );
    let own = a.context_snapshot().jobs;
    let own: Vec<_> = own
        .iter()
        .filter(|c| c.operation_id.as_deref() != FIXTURE_IMPORT)
        .collect();
    assert_eq!(own.len(), 1, "a session's own stays");
}

#[test]
fn save_as_during_a_running_job_keeps_it_live_under_the_original_id() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (mut a, b) = two_sessions(dir.path(), &root);
    let original = a.document_id();
    let out = dir.path().join("tall.png");
    let held = hold_export_with(&a, out.clone(), keyed("op:saveas:1"));
    let old_files = journal_files(&root.join(original.to_string()));
    assert_eq!(old_files.len(), 1, "{old_files:?}");
    assert_eq!(b.job_record(&held.id).unwrap().state, JobState::Running);

    let copy = a.fork_document_identity();
    assert_ne!(copy, original);
    let seen = b.job_list();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].state, JobState::Running, "still live, not lost");
    match b
        .jobs()
        .register(JobSpec::export("export.raster.run", keyed("op:saveas:1")))
    {
        Ok(JobTicket::Existing(r)) => {
            assert_eq!(r.id.as_str(), held.id);
            assert_eq!(r.state, JobState::Running);
        }
        _ => panic!("a keyed retry against the original returns the running job"),
    }
    assert_eq!(exports(&a).len(), 1, "the app's own list has it");

    held.release.send(()).unwrap();
    assert!(held.finished.recv_timeout(WAIT).expect("the export ends"));
    let seen = b.job_list();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].state, JobState::Completed);
    assert_eq!(seen[0].outputs[0].path, out);
    let recorded = JobJournal::read_all(&root, original);
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(recorded[0].id.as_str(), held.id);
    assert_eq!(recorded[0].state, JobState::Completed);
    assert!(
        JobJournal::read_all(&root, copy).is_empty(),
        "a job's events go to one journal only"
    );
    assert!(
        writer_gone(&File::open(&old_files[0]).unwrap()),
        "the old journal is released once its last job ended"
    );

    // A job started after the re-key is the copy's.
    a.export_raster(&dir.path().join("after.png"), &tall(), &mut |_| true)
        .unwrap();
    assert_eq!(JobJournal::read_all(&root, copy).len(), 1);
    assert_eq!(JobJournal::read_all(&root, original).len(), 1);
    assert_eq!(journal_files(&root.join(original.to_string())), old_files);
}

#[test]
fn disabling_journaling_retires_only_the_already_running_job() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (mut a, b) = two_sessions(dir.path(), &root);
    let document = a.document_id();
    let revision = a.revision();
    let project = a.project_json().unwrap();
    let out = dir.path().join("held.png");
    let held = hold_export_with(&a, out.clone(), keyed("op:disable:running"));
    let mut settlement = SettleHeldOnDrop {
        held: &held,
        settled: false,
    };
    let old_files = journal_files(&root.join(document.to_string()));
    assert_eq!(old_files.len(), 1);
    assert!(!writer_gone(&File::open(&old_files[0]).unwrap()));

    a.set_job_journal_directory(None);
    assert!(a.jobs().journal().is_none());
    assert_eq!(a.document_id(), document);
    assert_eq!(a.revision(), revision);
    assert_eq!(a.project_json().unwrap(), project);
    let running = b.job_record(&held.id).unwrap();
    assert_eq!(running.state, JobState::Running);
    assert_eq!(
        running.idempotency_key.as_deref(),
        Some("op:disable:running")
    );
    assert!(!writer_gone(&File::open(&old_files[0]).unwrap()));
    assert!(matches!(
        b.jobs().register(JobSpec::export(
            "export.raster.run",
            keyed("op:disable:running")
        )),
        Ok(JobTicket::Existing(record)) if record.id.as_str() == held.id
    ));

    let JobTicket::New(later) = a
        .jobs()
        .register(JobSpec::export(
            "export.raster.run",
            keyed("op:disable:later"),
        ))
        .unwrap()
    else {
        panic!("the later job must be new");
    };
    let later_id = later.id().to_string();
    later.start().unwrap();
    later.finish(Ok(()), Vec::new(), None).unwrap();
    assert!(
        JobJournal::read_all(&root, document)
            .iter()
            .all(|record| record.id.as_str() != later_id)
    );
    assert_eq!(journal_files(&root.join(document.to_string())), old_files);
    assert_eq!(b.job_record(&held.id).unwrap().state, JobState::Running);

    held.release.send(()).unwrap();
    let completed = held.finished.recv_timeout(WAIT).expect("the export ends");
    settlement.settled = true;
    assert!(completed);
    let recorded = JobJournal::read_all(&root, document);
    assert_eq!(recorded.len(), 1, "only the original job was journaled");
    assert_eq!(recorded[0].id.as_str(), held.id);
    assert_eq!(recorded[0].state, JobState::Completed);
    assert_eq!(recorded[0].outputs[0].path, out);
    assert!(out.is_file());
    assert_eq!(b.job_record(&held.id).unwrap().state, JobState::Completed);
    assert!(writer_gone(&File::open(&old_files[0]).unwrap()));
    assert_eq!(journal_files(&root.join(document.to_string())), old_files);
    assert!(files_with_extension(&root.join(document.to_string()), "tmp").is_empty());
    assert_eq!(a.document_id(), document);
    assert_eq!(a.revision(), revision);
    assert_eq!(a.project_json().unwrap(), project);
}

#[test]
fn closing_a_session_ends_retired_journal_jobs_too() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Jobs");
    let (mut a, b) = two_sessions(dir.path(), &root);
    let original = a.document_id();
    let held = hold_export(&a, dir.path().join("tall.png"));
    let old_files = journal_files(&root.join(original.to_string()));
    assert_eq!(old_files.len(), 1, "{old_files:?}");
    a.fork_document_identity();
    drop(a);

    let seen = b.job_list();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].id.as_str(), held.id);
    assert_eq!(seen[0].state, JobState::UnknownEffect);
    assert_eq!(
        seen[0].diagnostic.as_deref(),
        Some("the session closed before the job finished")
    );
    assert!(
        !writer_gone(&File::open(&old_files[0]).unwrap()),
        "actual worker ownership retains its original journal after logical close"
    );
    held.release.send(()).unwrap();
    let _ = held.finished.recv_timeout(WAIT).expect("the export ends");
    assert!(
        writer_gone(&File::open(&old_files[0]).unwrap()),
        "the actual handle has now released its original journal"
    );
}

#[test]
fn utc_formats_unix_seconds() {
    assert_eq!(utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc(1_700_000_000), "2023-11-14T22:13:20Z");
    assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
}
