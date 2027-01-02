//! The job journal: every process's jobs of one document, readable by every
//! other process (#538, ADR 0012 "Jobs and cancellation").
//!
//! A [`JobRegistry`](crate::JobRegistry) lives in one process. So that
//! `carto job list` sees the app's export, and a retried
//! `carto export --idempotency-key K` from a second process starts nothing,
//! each registry with a journal appends its job events to a file of its own:
//!
//! ```text
//! <root>/<document_id>/<started_unix_ms>-<pid>-<nonce8>.jsonl
//! ```
//!
//! `<root>` is [`default_job_journal_directory`] (`~/Library/Application
//! Support/Better Cartography/Jobs`) unless a caller passes another one. It is
//! outside the `.bcarto` package on purpose: `NSDocument` writes packages
//! atomically (ADR 0003), so a journal inside one would be replaced by the
//! app's next save. Line 1 is a [`JournalHeader`]; every later line is one
//! [`JobEvent`] exactly as `carto --events export` prints it. Events are full
//! snapshots, so a file's records are its last event per job id.
//!
//! One file per (process, session), created on the first event and written
//! only by its owner, which holds `flock(LOCK_EX)` on it until the journal is
//! dropped (the session closes). The file is staged as `<stem>.tmp` (created
//! exclusively, locked, header written) and only then renamed to
//! `<stem>.jsonl` (#563): the lock rides the inode, so no reader ever sees a
//! `.jsonl` whose writer has not locked it yet, and readers never open a
//! `.tmp`. A reader that obtains `LOCK_SH | LOCK_NB`
//! knows the writer is gone (the kernel releases the lock when a process
//! dies, so pid reuse does not matter): its jobs that never reported an end
//! read `unknown_effect`, #497's crash contract. The header's pid and start
//! time only name the process in that diagnostic.
//!
//! Ordinary registry/FFI/model cancellation remains process-local. The explicit
//! CLI host command may use an optional authenticated exact-owner endpoint
//! (#683); journal metadata alone supplies no authority. Remaining limits:
//! two processes racing the same new idempotency key both run (there is no
//! cross-process lock); `flock` on a network home directory may misreport
//! liveness; a job running at a Save As stays under the old document id: it
//! keeps writing to the journal it started in until it ends (#563). Readers
//! cache each file's parsed records and parse only the lines appended since
//! their previous call; liveness is rechecked on every call. Mirrored canvas
//! terrain renders are not journaled:
//! they write nothing, carry no key, are cancelled through the render
//! controller only, and their churn (a job per pan or zoom) would grow the
//! file without bound.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use carto_core::DocumentId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::SessionError;
use crate::job_cancel::{
    Endpoint, JobCancelAddress, JobCancelTarget, JobCancellationReceipt, JobPhysicalCompletion,
};
use crate::jobs::{
    JobEvent, JobId, JobInspection, JobKind, JobObserver, JobRecord, JobState, TERMINAL_RECORDS,
    TerminalClass,
};

/// The journal format version a header carries.
pub const JOURNAL_VERSION: u32 = 1;

/// Overrides [`default_job_journal_directory`]: a path, or empty for no
/// journal.
pub const JOB_JOURNAL_DIR_ENV: &str = "CARTO_JOB_JOURNAL_DIR";

/// How many journal files of gone processes a document keeps (newest by
/// name), and for how long.
const KEEP_FILES: usize = 64;
const KEEP_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Line 1 of a journal file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JournalHeader {
    /// [`JOURNAL_VERSION`].
    pub journal: u32,
    pub document_id: DocumentId,
    /// The writing process, for the `unknown_effect` diagnostic only:
    /// liveness is the file lock, never this pid.
    pub pid: u32,
    /// When the writer started journaling, in seconds since the Unix epoch.
    pub started_unix: u64,
    /// Optional protocol-v1 local owner address (#683). Addressing facts only;
    /// old readers/journals remain valid and no agent authority is conveyed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<JobCancelAddress>,
}

/// The host-supplied journal directory, if configured. Otherwise `$CARTO_JOB_JOURNAL_DIR` when it is set
/// (an empty value turns journaling off: `None`), else
/// `$HOME/Library/Application Support/Better Cartography/Jobs`; `None`
/// without a home directory. The CLI's default root; the app passes it
/// through `Engine.set_job_journal_directory(nil)`.
pub fn default_job_journal_directory() -> Option<PathBuf> {
    if let Some(root) = &carto_terrain::process_resources().journal_root {
        return Some(PathBuf::from(root));
    }
    match std::env::var_os(JOB_JOURNAL_DIR_ENV) {
        Some(value) if value.is_empty() => None,
        Some(value) => Some(PathBuf::from(value)),
        None => std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("Better Cartography")
                    .join("Jobs")
            }),
    }
}

#[derive(Default)]
struct Writer {
    file: Option<File>,
    /// The file's name once created; a reader skips it.
    name: Option<String>,
    /// A write failed: the journal writes nothing more.
    disabled: bool,
}

/// Armed only after this stage exclusively creates its own path. Declare
/// before the writer so error/unwind drops the descriptor before unlinking.
struct StagedCleanup(Option<PathBuf>);

impl Drop for StagedCleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StagePoint {
    Created,
    Locked,
}

#[cfg(test)]
type StageHook = Box<dyn FnMut(StagePoint, &Path, &mut File) + Send>;

/// One registry's journal for one document: the writer of its own file and
/// the reader of every other process's. See the module documentation.
pub struct JobJournal {
    root: PathBuf,
    document_id: DocumentId,
    directory: PathBuf,
    pid: u32,
    started: SystemTime,
    writer: Mutex<Writer>,
    /// Other files' parsed records, for [`others`](Self::others).
    cache: Mutex<ReadCache>,
    owner_nonce: uuid::Uuid,
    cancel_owner: Mutex<Option<CancelOwner>>,
    cancel_endpoint: Mutex<Option<Arc<Endpoint>>>,
    #[cfg(test)]
    stage_hook: Mutex<Option<StageHook>>,
}

struct CancelOwner {
    registry: std::sync::Weak<crate::jobs::Shared>,
    registry_id: String,
    lifecycle: crate::AgentDocumentControl,
}

impl std::fmt::Debug for JobJournal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobJournal")
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

/// The records of one journal file.
struct FileRecords<T = JobRecord> {
    path: PathBuf,
    header: JournalHeader,
    /// Live jobs in the order they first appear.
    live: Vec<T>,
    /// Terminal jobs in the order they ended.
    terminal: Vec<T>,
}

impl JobJournal {
    /// The journal of `document_id` under `root`. Creates nothing until the
    /// first event; removes the files of gone processes older than seven
    /// days, and those beyond the 64 newest.
    pub fn open(root: &Path, document_id: DocumentId) -> Arc<JobJournal> {
        let directory = root.join(document_id.to_string());
        prune(&directory, SystemTime::now());
        Arc::new(JobJournal {
            root: root.to_path_buf(),
            document_id,
            directory,
            pid: std::process::id(),
            started: SystemTime::now(),
            writer: Mutex::new(Writer::default()),
            cache: Mutex::new(ReadCache::default()),
            owner_nonce: uuid::Uuid::new_v4(),
            cancel_owner: Mutex::new(None),
            cancel_endpoint: Mutex::new(None),
            #[cfg(test)]
            stage_hook: Mutex::new(None),
        })
    }

    pub(crate) fn bind_cancel_owner(
        &self,
        registry: std::sync::Weak<crate::jobs::Shared>,
        registry_id: String,
        lifecycle: crate::AgentDocumentControl,
    ) {
        if lifecycle.document_id() != self.document_id {
            return;
        }
        let mut owner = self
            .cancel_owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // This journal incarnation can never be rebound to a replacement.
        if owner.is_none() {
            *owner = Some(CancelOwner {
                registry,
                registry_id,
                lifecycle,
            });
        }
    }

    pub(crate) fn document_id(&self) -> DocumentId {
        self.document_id
    }

    pub(crate) fn cancel_target(
        &self,
        job_id: &JobId,
        registration_id: Option<uuid::Uuid>,
    ) -> Option<JobCancelTarget> {
        let owner = self
            .cancel_owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let owner = owner.as_ref()?;
        Some(JobCancelTarget {
            document_id: self.document_id,
            incarnation_id: owner.lifecycle.incarnation_id(),
            registry_id: owner.registry_id.clone(),
            owner_nonce: self.owner_nonce,
            registration_id,
            entry_nonce: uuid::Uuid::new_v4(),
            job_id: job_id.clone(),
        })
    }

    fn cancel_address(&self) -> Option<JobCancelAddress> {
        // Keep cancel_target for exact in-process receipts. Skip the socket
        // directory, listener and thread entirely on iOS.
        if !crate::job_cancel::CROSS_PROCESS {
            return None;
        }
        let owner = self
            .cancel_owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let owner = owner.as_ref()?;
        let mut endpoint = self
            .cancel_endpoint
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if endpoint.is_none() {
            let registry = owner.registry.upgrade()?;
            match registry.cancel_endpoint() {
                Ok(value) => *endpoint = Some(value),
                Err(error) => {
                    tracing::warn!(%error, "cross-process cancellation unavailable; job journaling remains enabled");
                    return None;
                }
            }
        }
        Some(JobCancelAddress {
            protocol: crate::job_cancel::PROTOCOL,
            endpoint: endpoint.as_ref()?.path().to_path_buf(),
            document_id: self.document_id,
            incarnation_id: owner.lifecycle.incarnation_id(),
            registry_id: owner.registry_id.clone(),
            owner_nonce: self.owner_nonce,
        })
    }

    /// Explicit CLI-host routing. The typed native adapter separately prepares
    /// this same exact target before its final authorization claim. Ordinary
    /// registry/FFI/model cancellation still refuses foreign jobs. A UUID
    /// collision never selects another registry after transport failure.
    pub(crate) fn cancel_from_local_host(
        &self,
        id: &str,
    ) -> Result<JobCancellationReceipt, SessionError> {
        self.prepare_cancel_from_local_host(id)?.cancel()
    }

    /// Resolve once into an authenticated exact target. The host can validate
    /// its original document/Stop admission after this read and before issuance.
    pub(crate) fn prepare_cancel_from_local_host(
        &self,
        id: &str,
    ) -> Result<crate::job_cancel::PreparedOwnerCancellation, SessionError> {
        let id = JobId::from_raw(id);
        let mut matches = self.others().into_iter().flat_map(|file| {
            let header = file.header;
            file.live
                .into_iter()
                .chain(file.terminal)
                .filter(|record| record.id == id)
                .map(move |record| (record, header.clone()))
                .collect::<Vec<_>>()
        });
        let (record, header) = matches
            .next()
            .ok_or_else(|| SessionError::JobNotFound(id.to_string()))?;
        if matches.next().is_some() {
            return Err(SessionError::Other("job id has multiple journal owners; cancellation refused; inspect the exact registry".into()));
        }
        let terminal_fallback = (record.state.is_terminal()
            && record.state != JobState::UnknownEffect)
            .then(|| JobCancellationReceipt {
                job_id: id.clone(),
                target: None,
                acknowledged: false,
                state: record.state,
                physical_completion: JobPhysicalCompletion::Unknown,
            });
        if let Some(address) = header.cancel {
            if address.document_id != self.document_id {
                return Err(SessionError::Other(
                    "journal cancellation address names another document; cancellation refused"
                        .into(),
                ));
            }
            match crate::job_cancel::prepare_remote(address, id.clone()) {
                Ok(remote) => {
                    return Ok(crate::job_cancel::PreparedOwnerCancellation::Remote {
                        remote: Box::new(remote),
                        terminal_fallback,
                    });
                }
                Err(error)
                    if !record.state.is_terminal() || record.state == JobState::UnknownEffect =>
                {
                    return Err(error);
                }
                Err(_) => {} // Known logical terminal record; physical state remains unknown.
            }
        }
        if record.state == JobState::UnknownEffect {
            return Err(SessionError::Other("job outcome and cancellation acknowledgement are unknown; inspect the original job before any retry".into()));
        }
        if !record.state.is_terminal() {
            return Err(SessionError::Other(format!(
                "job {id} owner (pid {}) has no authenticated cancellation endpoint; cancellation was not acknowledged",
                header.pid
            )));
        }
        Ok(crate::job_cancel::PreparedOwnerCancellation::Terminal(
            terminal_fallback.expect("known terminal fallback was checked"),
        ))
    }

    /// Whether this journal still belongs to this exact session incarnation.
    /// Same-UUID JSON reload/revert rotates the epoch without replacing the
    /// registry, so root/document equality alone cannot reuse its owner nonce.
    pub(crate) fn is_at(
        &self,
        root: &Path,
        document_id: DocumentId,
        lifecycle: &crate::AgentDocumentControl,
    ) -> bool {
        self.document_id == document_id
            && self.root == root
            && self
                .cancel_owner
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_some_and(|owner| owner.lifecycle.same_document(lifecycle))
    }

    /// The records of every other journal file of this document (other
    /// processes, earlier sessions): per file in name order (oldest first),
    /// its live jobs, then its terminal ones; at most [`TERMINAL_RECORDS`]
    /// terminal records per retention class across all files, oldest of
    /// each class dropped first. In particular, unkeyed imports cannot hide
    /// keyed outcomes. Exact record/key lookups still read retained-file
    /// history, beyond this displayed window. A gone writer's unfinished
    /// jobs read `unknown_effect`.
    pub fn read_others(&self) -> Vec<JobRecord> {
        let files = self.others();
        let mut counts = [0usize; TerminalClass::COUNT];
        for record in files.iter().flat_map(|file| &file.terminal) {
            counts[record.terminal_class() as usize] += 1;
        }
        let mut skip = counts.map(|count| count.saturating_sub(TERMINAL_RECORDS));
        let mut out = Vec::new();
        for file in files {
            out.extend(file.live);
            out.extend(file.terminal.into_iter().filter(|record| {
                let remaining = &mut skip[record.terminal_class() as usize];
                if *remaining == 0 {
                    true
                } else {
                    *remaining -= 1;
                    false
                }
            }));
        }
        out
    }

    /// Capture only a bounded capability page from borrowed parsed records.
    /// Refreshing the existing journal parse cache is unchanged; unlike the
    /// native wire, this path never clones caller-sized result/output payloads
    /// before deciding which records belong in the page.
    pub(crate) fn inspection_page(
        &self,
        own: &std::collections::HashSet<JobId>,
        job_id: Option<&str>,
        after_job_id: Option<&str>,
        limit: usize,
    ) -> std::collections::BTreeMap<JobId, JobInspection> {
        let skip = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .name
            .clone();
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        // Metadata only: the full records remain borrowed from the existing
        // cache. File/native terminal ordering is preserved before UUID paging.
        let files = read_directory_with(
            &self.directory,
            self.document_id,
            skip.as_deref(),
            &mut cache,
            |record, _, _| record.id.clone(),
        );
        let mut counts = [0usize; TerminalClass::COUNT];
        if job_id.is_none() {
            for file in &files {
                let parsed = &cache.files[&file.path];
                for id in &file.terminal {
                    counts[parsed.jobs[id].3.terminal_class() as usize] += 1;
                }
            }
        }
        let mut skip_terminal = counts.map(|count| count.saturating_sub(TERMINAL_RECORDS));
        let mut page = std::collections::BTreeMap::new();
        for file in &files {
            let parsed = &cache.files[&file.path];
            let retained_terminal = file.terminal.iter().filter(|id| {
                let class = parsed.jobs[*id].3.terminal_class() as usize;
                let remaining = &mut skip_terminal[class];
                if *remaining == 0 {
                    true
                } else {
                    *remaining -= 1;
                    false
                }
            });
            for id in file.live.iter().chain(retained_terminal) {
                if own.contains(id)
                    || job_id.is_some_and(|wanted| id.as_str() != wanted)
                    || after_job_id.is_some_and(|after| id.as_str() <= after)
                    || (page.len() >= limit
                        && page.last_key_value().is_some_and(|(last, _)| id > last))
                {
                    continue;
                }
                let record = &parsed.jobs[id].3;
                let mut inspection = JobInspection::capture(record);
                // The metadata projection already classified a disappeared
                // writer as terminal. Keep the native unknown-effect meaning.
                if !record.state.is_terminal() && !file.live.contains(id) {
                    inspection.record.state = JobState::UnknownEffect;
                    inspection.record.diagnostic = Some(gone_diagnostic(&file.header));
                    let omitted = inspection.details_omitted;
                    inspection = JobInspection::capture(&inspection.record);
                    inspection.details_omitted |= omitted;
                }
                page.insert(id.clone(), inspection);
                if page.len() > limit {
                    page.pop_last();
                }
            }
        }
        page
    }

    /// Another process's record of `id`.
    pub fn record(&self, id: &str) -> Option<JobRecord> {
        self.owner_of(id).map(|(record, _)| record)
    }

    /// Another process's job with idempotency key `key` (the newest, should
    /// two processes have raced it).
    pub fn find_key(&self, key: &str) -> Option<JobRecord> {
        self.find(|r| r.idempotency_key.as_deref() == Some(key))
            .map(|(record, _)| record)
    }

    /// Every journaled record of `document_id` under `root`, this process's
    /// files included: per file in name order, live jobs then terminal ones,
    /// nothing dropped. What a later reader of recorded job outcomes (#540)
    /// reads.
    pub fn read_all(root: &Path, document_id: DocumentId) -> Vec<JobRecord> {
        let mut cache = ReadCache::default();
        read_directory(
            &root.join(document_id.to_string()),
            document_id,
            None,
            &mut cache,
        )
        .into_iter()
        .flat_map(|f| f.live.into_iter().chain(f.terminal))
        .collect()
    }

    /// Cancel of a job this registry does not hold: a terminal journaled job
    /// is `Ok(false)`; a live one is refused, naming the process that runs
    /// it; anything else is `JobNotFound`.
    pub(crate) fn cancel(&self, id: &str) -> Result<bool, SessionError> {
        match self.owner_of(id) {
            Some((record, _)) if record.state.is_terminal() => Ok(false),
            Some((_, header)) => Err(SessionError::Other(format!(
                "job {id} was started by another process (pid {}); cancelling it from here \
                 is not supported (#538): cancel it where it runs",
                header.pid
            ))),
            None => Err(SessionError::JobNotFound(id.to_string())),
        }
    }

    fn owner_of(&self, id: &str) -> Option<(JobRecord, JournalHeader)> {
        let id = JobId::from_raw(id);
        self.find(|r| r.id == id)
    }

    /// The newest record matching `matches`, with its file's header.
    fn find(&self, matches: impl Fn(&JobRecord) -> bool) -> Option<(JobRecord, JournalHeader)> {
        self.others().into_iter().rev().find_map(|file| {
            let header = file.header;
            file.live
                .into_iter()
                .chain(file.terminal)
                .rev()
                .find(|r| matches(r))
                .map(|r| (r, header))
        })
    }

    fn others(&self) -> Vec<FileRecords> {
        let own = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .name
            .clone();
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        read_directory(
            &self.directory,
            self.document_id,
            own.as_deref(),
            &mut cache,
        )
    }

    /// How many times this journal's reads parsed bytes of a file (a whole
    /// file, or the lines appended since the previous read).
    #[cfg(test)]
    pub(crate) fn parses(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .parses
    }

    /// Actual bytes supplied to the parser, including any incomplete tail.
    #[cfg(test)]
    fn parsed_bytes(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .parsed_bytes
    }

    #[cfg(test)]
    fn run_stage_hook(&self, point: StagePoint, path: &Path, file: &mut File) {
        if let Some(hook) = self
            .stage_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            hook(point, path, file);
        }
    }

    fn append(&self, writer: &mut Writer, event: &JobEvent) -> std::io::Result<()> {
        if writer.file.is_none() {
            let (file, name) = self.create()?;
            writer.file = Some(file);
            writer.name = Some(name);
        }
        let Some(file) = writer.file.as_mut() else {
            return Ok(());
        };
        write_line(file, event)
    }

    /// Create this journal's file, lock it for the writer's lifetime and
    /// write its header: [`stage`](Self::stage), then
    /// [`publish`](Self::publish). A staged file that another process's
    /// [`prune`] removed in the instant between its creation and its lock
    /// fails to publish (`NotFound`); that is retried under a new name.
    fn create(&self) -> std::io::Result<(File, String)> {
        let mut attempts = 0;
        loop {
            let (file, tmp) = self.stage()?;
            match Self::publish(&tmp) {
                Ok(name) => return Ok((file, name)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && attempts < 3 => {
                    attempts += 1;
                }
                Err(error) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(error);
                }
            }
        }
    }

    /// Create `<stem>.tmp` exclusively, take `flock(LOCK_EX)` on it and
    /// write the header. No reader opens a `.tmp`, so the file stays
    /// invisible until [`publish`](Self::publish) renames it.
    fn stage(&self) -> std::io::Result<(File, PathBuf)> {
        std::fs::create_dir_all(&self.directory)?;
        let since = self.started.duration_since(UNIX_EPOCH).unwrap_or_default();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let stem = format!("{:013}-{}-{}", since.as_millis(), self.pid, &nonce[..8]);
        let tmp = self.directory.join(format!("{stem}.tmp"));
        let mut cleanup = StagedCleanup(None);
        let mut file = OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(&tmp)?;
        cleanup.0 = Some(tmp.clone());
        #[cfg(test)]
        self.run_stage_hook(StagePoint::Created, &tmp, &mut file);
        // Blocking: a reader holds its shared lock only for the instant it
        // checks liveness.
        lock(&file, libc::LOCK_EX)?;
        #[cfg(test)]
        self.run_stage_hook(StagePoint::Locked, &tmp, &mut file);
        write_line(
            &mut file,
            &JournalHeader {
                journal: JOURNAL_VERSION,
                document_id: self.document_id,
                pid: self.pid,
                started_unix: since.as_secs(),
                cancel: self.cancel_address(),
            },
        )?;
        cleanup.0 = None;
        Ok((file, tmp))
    }

    /// Rename a staged file to `<stem>.jsonl` and return that name. The lock
    /// and the header ride the inode: the file becomes visible already
    /// locked and with its header.
    fn publish(tmp: &Path) -> std::io::Result<String> {
        let published = tmp.with_extension("jsonl");
        std::fs::rename(tmp, &published)?;
        published
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| std::io::Error::other("a journal file has no name"))
    }
}

impl JobObserver for JobJournal {
    /// Append the event, best effort: a failed write disables the journal
    /// (once, with a warning) and closes its file, so readers then see the
    /// writer gone rather than a job that never ends. Never touches the
    /// engine.
    fn job_event(&self, event: &JobEvent) {
        if event.job.kind == JobKind::TerrainRender {
            return;
        }
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        if writer.disabled {
            return;
        }
        if let Err(error) = self.append(&mut writer, event) {
            writer.disabled = true;
            writer.file = None;
            tracing::warn!(
                directory = %self.directory.display(),
                %error,
                "job journal write failed; this session's jobs are no longer journaled"
            );
        }
    }
}

fn write_line(file: &mut File, value: &impl Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    file.write_all(&line)?;
    file.flush()
}

fn lock(file: &File, operation: libc::c_int) -> std::io::Result<()> {
    loop {
        // SAFETY: `flock` on a descriptor `file` owns for the call.
        if unsafe { libc::flock(file.as_raw_fd(), operation) } == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Whether the file's writer is gone: nobody holds its exclusive lock. Any
/// error other than "would block" (a file system without `flock`) counts as
/// alive, so a job is never declared lost on a guess.
fn writer_gone(file: &File) -> bool {
    match lock(file, libc::LOCK_SH | libc::LOCK_NB) {
        Ok(()) => {
            let _ = lock(file, libc::LOCK_UN);
            true
        }
        Err(_) => false,
    }
}

/// The journal files of a document directory, in name order (oldest first).
/// A staged `.tmp` is never one.
fn journal_files(directory: &Path) -> Vec<PathBuf> {
    files_with_extension(directory, "jsonl")
}

fn files_with_extension(directory: &Path, extension: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == extension))
        .collect();
    files.sort();
    files
}

fn read_directory(
    directory: &Path,
    document_id: DocumentId,
    skip: Option<&str>,
    cache: &mut ReadCache,
) -> Vec<FileRecords> {
    read_directory_with(
        directory,
        document_id,
        skip,
        cache,
        |record, header, gone| {
            let mut record = record.clone();
            if gone {
                record.state = JobState::UnknownEffect;
                record.diagnostic = Some(gone_diagnostic(header));
            }
            record
        },
    )
}

fn read_directory_with<T>(
    directory: &Path,
    document_id: DocumentId,
    skip: Option<&str>,
    cache: &mut ReadCache,
    mut project: impl FnMut(&JobRecord, &JournalHeader, bool) -> T,
) -> Vec<FileRecords<T>> {
    let paths: Vec<PathBuf> = journal_files(directory)
        .into_iter()
        .filter(|p| skip.is_none_or(|own| p.file_name().is_none_or(|n| n != own)))
        .collect();
    // A file no longer listed (pruned, or this journal's own) leaves the
    // cache.
    cache.files.retain(|path, _| paths.contains(path));
    paths
        .iter()
        .filter_map(|p| read_file_with(p, document_id, cache, &mut project))
        .collect()
}

/// What a reader parsed of one journal file. Journal files are append-only,
/// so the file's length validates the entry: a longer file is parsed from
/// `parsed_len` on, a shorter one (replaced) from scratch. Memory is the
/// last record per job id, not per line.
#[derive(Default)]
struct Parsed {
    /// `None` until a complete header of the document was read. A file whose
    /// header is foreign, of another version or incomplete stays `None` and
    /// is ignored until its length changes, then read again from the start.
    header: Option<JournalHeader>,
    /// The byte after the last complete line parsed.
    parsed_len: u64,
    /// The bytes read so far (`parsed_len` plus an incomplete last line);
    /// `None` before the first read.
    seen_len: Option<u64>,
    /// Event lines parsed: the ordering key of the next one.
    lines: usize,
    /// id → (first line, last line, sequence, record)
    jobs: HashMap<JobId, (usize, usize, u64, JobRecord)>,
}

impl Parsed {
    /// Parse `bytes`, the file's content from `parsed_len` on: complete
    /// lines only, since the writer may be in the middle of the last one.
    fn parse(&mut self, bytes: &[u8], document_id: DocumentId) {
        let Some(end) = bytes.iter().rposition(|b| *b == b'\n') else {
            return;
        };
        let mut lines = bytes[..end].split(|b| *b == b'\n');
        if self.header.is_none() {
            let header = lines
                .next()
                .and_then(|line| serde_json::from_slice::<JournalHeader>(line).ok())
                .filter(|h| h.journal == JOURNAL_VERSION && h.document_id == document_id);
            let Some(header) = header else {
                return;
            };
            self.header = Some(header);
        }
        for line in lines {
            let index = self.lines;
            self.lines += 1;
            let Ok(event) = serde_json::from_slice::<JobEvent>(line) else {
                continue;
            };
            match self.jobs.get_mut(&event.job.id) {
                Some(entry) if event.sequence < entry.2 => {}
                Some(entry) => {
                    entry.1 = index;
                    entry.2 = event.sequence;
                    entry.3 = event.job;
                }
                None => {
                    self.jobs.insert(
                        event.job.id.clone(),
                        (index, index, event.sequence, event.job),
                    );
                }
            }
        }
        self.parsed_len += end as u64 + 1;
    }
}

/// A journal's parsed files, by path.
#[derive(Default)]
struct ReadCache {
    files: HashMap<PathBuf, Parsed>,
    /// Reads that parsed bytes of a file.
    #[cfg(test)]
    parses: usize,
    /// Cumulative parser input, not a computed change in the cached offset.
    #[cfg(test)]
    parsed_bytes: usize,
}

/// A file's records, `None` when it has no complete header of
/// `document_id`. Liveness is checked before reading: a writer seen alive
/// may still append, which only makes the read older, never wrong; reading
/// first could see a job running, then its writer finish it and exit, and
/// call it lost. Liveness is checked on every call; only the parse is
/// cached (see [`Parsed`]), so a call reads just the bytes appended since
/// the previous one.
fn read_file_with<T>(
    path: &Path,
    document_id: DocumentId,
    cache: &mut ReadCache,
    project: &mut impl FnMut(&JobRecord, &JournalHeader, bool) -> T,
) -> Option<FileRecords<T>> {
    let mut file = File::open(path).ok()?;
    let gone = writer_gone(&file);
    let len = file.metadata().ok()?.len();
    let parsed = cache.files.entry(path.to_path_buf()).or_default();
    if parsed.seen_len != Some(len) {
        if parsed.header.is_none() || parsed.parsed_len > len {
            *parsed = Parsed::default();
        }
        file.seek(SeekFrom::Start(parsed.parsed_len)).ok()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        parsed.seen_len = Some(parsed.parsed_len + bytes.len() as u64);
        parsed.parse(&bytes, document_id);
        #[cfg(test)]
        {
            cache.parses += 1;
            cache.parsed_bytes += bytes.len();
        }
    }
    let parsed = cache.files.get(path)?;
    let header = parsed.header.clone()?;
    let mut live = Vec::new();
    let mut terminal = Vec::new();
    for (first, last, _, record) in parsed.jobs.values() {
        if record.state.is_terminal() {
            terminal.push((*last, project(record, &header, false)));
        } else if gone {
            terminal.push((*last, project(record, &header, true)));
        } else {
            live.push((*first, project(record, &header, false)));
        }
    }
    live.sort_by_key(|(order, _)| *order);
    terminal.sort_by_key(|(order, _)| *order);
    Some(FileRecords {
        path: path.to_path_buf(),
        header,
        live: live.into_iter().map(|(_, r)| r).collect(),
        terminal: terminal.into_iter().map(|(_, r)| r).collect(),
    })
}

fn gone_diagnostic(header: &JournalHeader) -> String {
    format!(
        "the process that ran this job (pid {}, started {}) is gone before it reported an end",
        header.pid,
        utc(header.started_unix)
    )
}

/// Remove the files of gone writers that are older than [`KEEP_FOR`] or
/// beyond the [`KEEP_FILES`] newest, and every staged `.tmp` whose writer is
/// gone (a crash between staging and publishing), whatever its age. Best
/// effort.
fn prune(directory: &Path, now: SystemTime) {
    for path in files_with_extension(directory, "tmp") {
        if File::open(&path).is_ok_and(|file| writer_gone(&file)) {
            let _ = std::fs::remove_file(&path);
        }
    }
    let files = journal_files(directory);
    let beyond = files.len().saturating_sub(KEEP_FILES);
    for (index, path) in files.iter().enumerate() {
        let Ok(file) = File::open(path) else {
            continue;
        };
        let old = file
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > KEEP_FOR);
        if (index < beyond || old) && writer_gone(&file) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `secs` since the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ`.
fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests;
