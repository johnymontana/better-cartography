//! The job journal across sessions (#538). Two sessions in one process
//! stand in for two processes: each journal file has its own descriptor and
//! `flock` lock, so a reader in this process sees the other session exactly
//! as it would see another process. Every wait on a worker is bounded
//! (`recv_timeout`).

use super::*;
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
    a.save_package(&package).unwrap();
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

fn hold_export(a: &Session, path: PathBuf) -> Held {
    let job = a.prepare_raster_export(&tall()).unwrap();
    let jobs = a.jobs();
    let (reached, at_strip) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let result = job.run_registered(&jobs, JobRequest::default(), &path, &mut |p| {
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
    assert_eq!(a.job_list().len(), 1);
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
    let id = a.job_list()[0].id.clone();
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

#[test]
fn utc_formats_unix_seconds() {
    assert_eq!(utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc(1_700_000_000), "2023-11-14T22:13:20Z");
    assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
}
