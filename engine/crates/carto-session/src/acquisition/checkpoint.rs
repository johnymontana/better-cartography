//! Durable bytes, never durable authority. A checkpoint can be used only
//! through an explicitly resumed job. The plan, document, descriptor, limits,
//! asset, strong validator and exact range are all part of its identity.
//! No URL, bearer, file path, remote text or reusable grant enters the ledger.
//!
//! We keep a single writer per plan across processes. The small status file
//! and every block are published by rename. A process death releases the
//! lock: a still-running record becomes paused, but a record at the commit
//! boundary is *never* resumable. History lives in the existing job journal.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use carto_catalog::{TransferAttempt, TransferBudget, TransferState, TransferUsage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_PLANS: usize = 8;
const MAX_LEDGER: u64 = 16 * 1024;
const MAX_ASSETS: usize = carto_catalog::MAX_CHECKPOINT_ASSETS;
const DISK_HEADROOM: u64 = 8 * 1024 * 1024;

pub(super) fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn valid_digest(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn directory(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    if !path.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("unsafe checkpoint directory"));
    }
    Ok(())
}

/// Explicitly unlock before closing. A concurrent child process can briefly
/// inherit the same open file description between fork and exec. Relying on
/// its last close alone can make the next job see a phantom owner.
struct HeldLock(File);

impl Drop for HeldLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

fn lock(path: &Path) -> io::Result<HeldLock> {
    let file = open_lock(path)?;
    file.try_lock()
        .map_err(|_| io::Error::other("a transfer already owns this queue or plan"))?;
    Ok(HeldLock(file))
}

fn read(path: &Path, cap: u64) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > cap {
        return Err(io::Error::other("invalid checkpoint size"));
    }
    let mut bytes = Vec::new();
    file.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(io::Error::other("checkpoint changed while being read"));
    }
    Ok(bytes)
}

fn write(path: &Path, bytes: &[u8], checksum: Option<&[u8]>) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing checkpoint directory"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    if let Some(checksum) = checksum {
        file.write_all(checksum)?;
    }
    file.write_all(bytes)?;
    file.as_file().sync_data()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Check the actual volume before staging the next block. An intervening
/// ENOSPC still fails the atomic write, leaving all earlier blocks intact.
pub(crate) fn require_space(path: &Path, bytes: u64) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stats = std::mem::MaybeUninit::uninit();
    // SAFETY: path is NUL terminated, stats is initialized only on success.
    let stats = unsafe {
        if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        stats.assume_init()
    };
    let free = u128::from(stats.f_bavail) * u128::from(stats.f_frsize);
    if free < u128::from(bytes) + u128::from(DISK_HEADROOM) {
        return Err(io::Error::other(
            "insufficient free space to stage the next block",
        ));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ledger {
    scope: String,
    pub(super) revision: u64,
    pub(super) budget: TransferBudget,
    pub(super) attempt: TransferAttempt,
    // Hashes of the asset identity and its (validator, size). No raw addresses.
    assets: std::collections::BTreeMap<String, String>,
}

impl Ledger {
    fn load(dir: &Path) -> io::Result<Self> {
        let ledger: Self = serde_json::from_slice(&read(&dir.join("status.json"), MAX_LEDGER)?)?;
        if uuid::Uuid::parse_str(&ledger.attempt.job_id).is_err()
            || !valid_digest(&ledger.scope)
            || ledger.assets.len() > MAX_ASSETS
            || !ledger
                .assets
                .iter()
                .all(|(a, v)| valid_digest(a) && valid_digest(v))
        {
            return Err(io::Error::other("invalid transfer identity"));
        }
        Ok(ledger)
    }

    fn load_optional(dir: &Path) -> io::Result<Option<Self>> {
        match Self::load(dir) {
            Ok(ledger) => Ok(Some(ledger)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // A process may have died before saving its first ledger.
                // Don't discard ranges whose ownership cannot be established.
                let blocks = dir.join("blocks");
                if blocks.try_exists()?
                    && (!blocks.symlink_metadata()?.is_dir()
                        || fs::read_dir(blocks)?.next().is_some())
                {
                    return Err(io::Error::other("saved ranges have no transfer record"));
                }
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub(super) fn inspect(root: &Path, plan_id: &str) -> io::Result<Option<Self>> {
        let dir = root.join(plan_id);
        for path in [root, &dir] {
            match path.symlink_metadata() {
                Ok(metadata) if metadata.is_dir() => (),
                Ok(_) => return Err(io::Error::other("unsafe checkpoint directory")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        let Some(mut ledger) = Self::load_optional(&dir)? else {
            return Ok(None);
        };
        // Inspection never creates a lock file or changes the queue.
        if ledger.needs_recount()
            && let Ok(owner) = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(dir.join("owner"))
            && owner.metadata()?.is_file()
            && owner.try_lock().is_ok()
        {
            let _owner = HeldLock(owner);
            ledger = Self::load(&dir)?;
            ledger.recover_abandoned(&dir, &mut Vec::new())?;
        }
        Ok(Some(ledger))
    }

    fn needs_recount(&self) -> bool {
        // A running worker can die just after publishing its first block.
        // Start Over can die after deleting a paused attempt's blocks but
        // before replacing its ledger. An empty paused record needs no scan.
        self.attempt.state == TransferState::Running
            || (self.attempt.state == TransferState::Paused
                && self.attempt.usage.checkpoint_bytes > 0)
    }

    /// Only under the owner lock. Inspection and admission must agree
    /// without changing anything on disk before a retry is authorized.
    fn recover_abandoned(&mut self, dir: &Path, temporary: &mut Vec<PathBuf>) -> io::Result<()> {
        if self.needs_recount() {
            self.attempt.state = TransferState::Paused;
            self.attempt.usage.checkpoint_bytes = self.block_bytes(dir, temporary)?;
        }
        Ok(())
    }

    /// Count published intervals only. Resume still verifies each checksum
    /// and validator before use. A killed writer may also leave a private
    /// NamedTempFile, which only the admitted writer may remove.
    fn block_bytes(&self, dir: &Path, temporary: &mut Vec<PathBuf>) -> io::Result<u64> {
        let blocks = dir.join("blocks");
        match blocks.symlink_metadata() {
            Ok(info) if info.is_dir() => (),
            Ok(_) => return Err(io::Error::other("unsafe checkpoint directory")),
            // A second crash can interrupt Start Over after the removal.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        }
        let mut bytes = 0u64;
        let mut published = 0u64;
        for (n, entry) in fs::read_dir(blocks)?.enumerate() {
            // One writer publishes one block at a time.
            if n as u64 > self.budget.requests {
                return Err(io::Error::other("too many checkpoint files"));
            }
            let entry = entry?;
            let metadata = entry.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::other("unsafe checkpoint block"));
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".tmp") {
                temporary.push(entry.path());
                continue;
            }
            let mut parts = name.split('-');
            let asset = parts.next().unwrap_or_default();
            let start = parts.next().and_then(|v| v.parse::<u64>().ok());
            let len = parts.next().and_then(|v| v.parse::<u64>().ok());
            if !self.assets.contains_key(asset)
                || start.zip(len).is_none_or(|(start, len)| {
                    len == 0 || len > self.budget.buffer_bytes || start.checked_add(len).is_none()
                })
                || parts.next().is_some()
            {
                return Err(io::Error::other("invalid checkpoint block name"));
            }
            published += 1;
            if published > self.budget.requests {
                return Err(io::Error::other(
                    "checkpoint block count exceeds request budget",
                ));
            }
            bytes = bytes.saturating_add(metadata.len().saturating_sub(32));
        }
        Ok(bytes)
    }

    fn restartable(&self, revision: u64) -> bool {
        self.revision == revision
            && self.attempt.state == TransferState::Paused
            && self
                .attempt
                .retry_after_unix
                .is_none_or(|when| when <= now())
    }

    pub(super) fn resumable(&self, revision: u64) -> bool {
        self.restartable(revision)
            && self.attempt.usage.checkpoint_bytes > 0
            && self.attempt.usage.requests < self.budget.requests
            && self.attempt.usage.metadata_bytes < self.budget.metadata_bytes
    }
}

/// Only explicit review of the matching attempt can reuse its ranges or
/// discard them after a crash. Recheck under the owner lock before either.
pub(super) enum Review {
    Resume(String),
    Restart(String),
    // Ordinary Add against a previous completion (e.g. an unsaved document
    // reopened from disk). A concurrent completion must never be replayed.
    AfterCommit(String),
}

pub(super) struct Request {
    pub(super) root: PathBuf,
    pub(super) plan_id: String,
    pub(super) revision: u64,
    pub(super) scope: String,
    pub(super) budget: TransferBudget,
    pub(super) review: Option<Review>,
}

pub(super) struct Checkpoint {
    dir: PathBuf,
    _owner: HeldLock,
    ledger: Ledger,
    resuming: bool,
    // GDAL may evict and request the same block again within a job.
    // Count each interval once in the working set and in resume savings.
    staged: std::collections::BTreeSet<(String, u64, u64)>,
}

impl Request {
    /// Give the caller a remedy before registering a job. This read cannot
    /// authorize the worker: start repeats the checks under the writer lock.
    pub(super) fn preflight(mut self) -> io::Result<Self> {
        let ledger = Ledger::inspect(&self.root, &self.plan_id)?;
        if self.review.is_none()
            && let Some(prior) = &ledger
            && prior.attempt.state == TransferState::Committed
        {
            self.review = Some(Review::AfterCommit(prior.attempt.job_id.clone()));
        }
        self.check(ledger.as_ref())?;
        Ok(self)
    }

    fn check(&self, ledger: Option<&Ledger>) -> io::Result<()> {
        let stale = || {
            io::Error::other(
                "the reviewed transfer changed or is unavailable, check transfer status again",
            )
        };
        let Some(ledger) = ledger else {
            return if self.review.is_some() {
                Err(stale())
            } else {
                Ok(())
            };
        };
        let attempt = &ledger.attempt;
        match attempt.state {
            TransferState::Publishing => {
                return Err(io::Error::other(
                    "the last transfer may have added a layer, check the map and review a different plan",
                ));
            }
            TransferState::Running => {
                return Err(io::Error::other(
                    "a transfer is already running for this plan",
                ));
            }
            _ => (),
        }
        let authorized = match &self.review {
            Some(Review::Resume(id)) => {
                id == &attempt.job_id
                    && ledger.resumable(self.revision)
                    && ledger.scope == self.scope
                    && ledger.budget == self.budget
            }
            Some(Review::Restart(id)) => id == &attempt.job_id && ledger.restartable(self.revision),
            Some(Review::AfterCommit(id)) => {
                id == &attempt.job_id && attempt.state == TransferState::Committed
            }
            None if attempt.state == TransferState::Paused => {
                return Err(io::Error::other(
                    "this plan has a paused transfer, check transfer status and choose Resume or Start Over",
                ));
            }
            None => false,
        };
        if authorized { Ok(()) } else { Err(stale()) }
    }

    pub(super) fn start(self, job_id: String) -> io::Result<Checkpoint> {
        directory(&self.root)?;
        let _queue = lock(&self.root.join("queue.lock"))?;
        let dir = self.root.join(&self.plan_id);
        if !dir.try_exists()? {
            if self.review.is_some() {
                return Err(io::Error::other("checkpoint was evicted"));
            }
            // Bounded cache per document. The job journal retains terminal
            // history, but losing a Publishing record could permit a replay
            // after a crash. An unreadable record is also ambiguous.
            let mut entries = fs::read_dir(&self.root)?
                .filter_map(Result::ok)
                .filter(|e| {
                    valid_digest(&e.file_name().to_string_lossy())
                        && e.file_type().is_ok_and(|t| t.is_dir())
                })
                .map(|e| e.path())
                .collect::<Vec<_>>();
            if entries.len() >= MAX_PLANS {
                entries.sort_by_key(|d| {
                    d.join("status.json")
                        .metadata()
                        .and_then(|m| m.modified())
                        .ok()
                });
                let Some((old, _owner)) = entries.iter().find_map(|entry| {
                    let owner = lock(&entry.join("owner")).ok()?;
                    let ledger = Ledger::load_optional(entry).ok()?;
                    // A live worker holds owner and was skipped above. An
                    // abandoned Running attempt is paused, just as in inspect.
                    // Publishing is ambiguous even without a live worker.
                    if ledger.is_some_and(|l| l.attempt.state == TransferState::Publishing) {
                        return None;
                    }
                    Some((entry, owner))
                }) else {
                    return Err(io::Error::other("the document transfer queue is full"));
                };
                fs::remove_dir_all(old)?;
            }
        }
        directory(&dir)?;
        let owner = lock(&dir.join("owner"))?;
        let resuming = matches!(&self.review, Some(Review::Resume(_)));
        let mut prior = Ledger::load_optional(&dir)?;
        let mut temporary = Vec::new();
        if let Some(ledger) = &mut prior {
            ledger.recover_abandoned(&dir, &mut temporary)?;
        }
        self.check(prior.as_ref())?;
        // Only an admitted owner may reclaim the previous worker's private
        // scratch. Never scan the system temp directory or follow a link.
        let staging = dir.join("staging");
        match staging.symlink_metadata() {
            Ok(info) if info.is_dir() => fs::remove_dir_all(&staging)?,
            Ok(_) => return Err(io::Error::other("unsafe staging directory")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let ledger = if let Some(mut ledger) = prior.filter(|_| resuming) {
            // The owner lock still protects the inventory checked above.
            for path in temporary {
                fs::remove_file(path)?;
            }
            ledger.attempt.job_id = job_id;
            ledger.attempt.state = TransferState::Running;
            ledger.attempt.usage.staged_bytes = 0;
            ledger.attempt.usage.reused_bytes = 0;
            ledger
        } else {
            let blocks = dir.join("blocks");
            if blocks.try_exists()? {
                fs::remove_dir_all(blocks)?;
            }
            Ledger {
                scope: self.scope,
                revision: self.revision,
                budget: self.budget,
                attempt: TransferAttempt {
                    job_id,
                    state: TransferState::Running,
                    usage: TransferUsage::default(),
                    retry_after_unix: None,
                },
                assets: Default::default(),
            }
        };
        directory(&dir.join("blocks"))?;
        let checkpoint = Checkpoint {
            dir,
            _owner: owner,
            ledger,
            resuming,
            staged: Default::default(),
        };
        checkpoint.save()?;
        Ok(checkpoint)
    }
}

fn process_peak_bytes() -> Option<u64> {
    let mut stats = std::mem::MaybeUninit::uninit();
    // SAFETY: getrusage initializes stats on success. Darwin reports bytes,
    // Linux reports KiB. A missing observation is never represented as zero.
    let peak = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, stats.as_mut_ptr()) != 0 {
            return None;
        }
        u64::try_from(stats.assume_init().ru_maxrss).ok()?
    };
    peak.checked_mul(if cfg!(target_vendor = "apple") {
        1
    } else {
        1024
    })
}

impl Checkpoint {
    pub(super) fn staging(&self) -> io::Result<tempfile::TempDir> {
        let root = self.dir.join("staging");
        directory(&root)?;
        tempfile::Builder::new()
            .prefix("carto-acquisition-")
            .tempdir_in(root)
    }

    pub(super) fn request_limit(&self, requested: usize) -> usize {
        let budget = &self.ledger.budget;
        let left = budget
            .body_bytes
            .saturating_sub(self.ledger.attempt.usage.reserved_body_bytes);
        (requested as u64).min(left).min(budget.buffer_bytes) as usize
    }

    /// Search results and Parquet footers occupy part of the response
    /// allowance too. Their body bytes were already charged at dispatch.
    pub(super) fn metadata_payload(&mut self, bytes: u64) -> io::Result<()> {
        let usage = &mut self.ledger.attempt.usage;
        usage.metadata_bytes = usage.metadata_bytes.saturating_add(bytes);
        self.save()?;
        if self.ledger.attempt.usage.metadata_bytes > self.ledger.budget.metadata_bytes {
            return Err(io::Error::other("metadata budget exhausted"));
        }
        Ok(())
    }

    fn sample_memory(&mut self) {
        let usage = &mut self.ledger.attempt.usage;
        usage.process_peak_bytes = usage.process_peak_bytes.max(process_peak_bytes());
    }

    fn save(&self) -> io::Result<()> {
        let bytes = serde_json::to_vec(&self.ledger)?;
        if bytes.len() as u64 > MAX_LEDGER {
            return Err(io::Error::other("transfer ledger is full"));
        }
        write(&self.dir.join("status.json"), &bytes, None)
    }

    fn throttle_path(&self, host: &str) -> PathBuf {
        self.dir
            .parent()
            .expect("transfer root")
            .join(format!("retry-{}", digest(host)))
    }

    fn throttle_until(path: &Path) -> io::Result<u64> {
        match read(path, 8) {
            Ok(bytes) => bytes
                .try_into()
                .map(u64::from_be_bytes)
                .map_err(|_| io::Error::other("invalid backoff")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    fn extend_throttle(&self, host: &str, until: u64) -> io::Result<u64> {
        let path = self.throttle_path(host);
        // In-flight requests from different plans can receive 429s in any
        // order. Serialize only the update, using a stable lock inode since
        // each deadline is atomically replaced for lock-free readers.
        let file = open_lock(&path.with_extension("lock"))?;
        file.lock()?;
        let _guard = HeldLock(file);
        let prior = Self::throttle_until(&path)?;
        if until > prior {
            write(&path, &until.to_be_bytes(), None)?;
        }
        Ok(prior.max(until))
    }

    pub(super) fn begin_request(&mut self, host: &str, bytes: u64) -> io::Result<()> {
        let until = Self::throttle_until(&self.throttle_path(host))?;
        if let Some(delay) = until.checked_sub(now()).filter(|n| *n > 0) {
            return Err(io::Error::other(format!(
                "provider throttled, retry after {delay} seconds"
            )));
        }
        let budget = &self.ledger.budget;
        let usage = &mut self.ledger.attempt.usage;
        if usage.requests >= budget.requests
            || usage.metadata_bytes >= budget.metadata_bytes
            || bytes > budget.buffer_bytes
            || bytes > budget.body_bytes.saturating_sub(usage.reserved_body_bytes)
        {
            return Err(io::Error::other("request, body or buffer budget exhausted"));
        }
        usage.requests += 1;
        usage.reserved_body_bytes += bytes;
        // Charge the maximum before sending, even if the process exits.
        self.save().inspect_err(|_| {
            // Dispatch requires a successful save. Drop may have room to
            // persist the pause after staging is removed.
            let usage = &mut self.ledger.attempt.usage;
            usage.requests -= 1;
            usage.reserved_body_bytes -= bytes;
        })
    }

    pub(super) fn response(
        &mut self,
        host: &str,
        reserved: u64,
        body: u64,
        metadata: u64,
        sent: u64,
        retry_after_unix: Option<u64>,
    ) -> io::Result<()> {
        let usage = &mut self.ledger.attempt.usage;
        if body > reserved || reserved > usage.reserved_body_bytes {
            return Err(io::Error::other("response exceeded its reservation"));
        }
        usage.reserved_body_bytes -= reserved - body;
        usage.observed_body_bytes = usage.observed_body_bytes.saturating_add(body);
        usage.observed_wire_bytes = usage
            .observed_wire_bytes
            .saturating_add(body)
            .saturating_add(metadata)
            .saturating_add(sent);
        usage.peak_buffer_bytes = usage.peak_buffer_bytes.max(body);
        self.sample_memory();
        self.ledger.attempt.retry_after_unix = retry_after_unix;
        if let Some(until) = self.ledger.attempt.retry_after_unix {
            self.ledger.attempt.retry_after_unix = Some(self.extend_throttle(host, until)?);
        }
        self.metadata_payload(metadata)
    }

    pub(super) fn resuming(&self) -> bool {
        self.resuming
    }

    pub(super) fn recorded(&self, url: &str) -> bool {
        self.resuming && self.ledger.assets.contains_key(&digest(url))
    }

    /// A server without a strong validator can still supply fresh bytes.
    /// They consume staging space but are never available for reuse.
    pub(super) fn staged(&mut self, bytes: u64) -> io::Result<()> {
        self.check_scratch(bytes, 0)?;
        self.ledger.attempt.usage.staged_bytes += bytes;
        self.save()
    }

    fn check_scratch(&self, staged: u64, checkpoint: u64) -> io::Result<()> {
        let usage = &self.ledger.attempt.usage;
        let budget = &self.ledger.budget;
        let total = usage
            .checkpoint_bytes
            .checked_add(checkpoint)
            .filter(|size| *size <= budget.body_bytes)
            .and_then(|size| size.checked_add(usage.staged_bytes))
            .and_then(|size| size.checked_add(staged));
        if total.is_none_or(|size| size > budget.scratch_bytes) {
            return Err(io::Error::other("checkpoint or staging budget exhausted"));
        }
        Ok(())
    }

    fn interval(&self, asset: &str, start: u64, len: u64) -> io::Result<(String, u64, u64)> {
        if len == 0
            || len > self.ledger.budget.buffer_bytes
            || len > self.ledger.budget.body_bytes
            || len.checked_add(33).is_none()
            || start.checked_add(len).is_none()
            || !self.ledger.assets.contains_key(asset)
        {
            return Err(io::Error::other("invalid checkpoint interval"));
        }
        Ok((asset.to_owned(), start, len))
    }

    pub(super) fn bind(&mut self, url: &str, etag: &str, length: u64) -> io::Result<String> {
        let asset = digest(url);
        let revision = digest(format!("{etag}/{length}"));
        if let Some(prior) = self.ledger.assets.get(&asset) {
            if prior != &revision {
                return Err(io::Error::other(
                    "source validator changed, review a fresh Add",
                ));
            }
        } else {
            if self.ledger.assets.len() >= MAX_ASSETS {
                return Err(io::Error::other("too many transfer assets"));
            }
            self.ledger.assets.insert(asset.clone(), revision);
            self.save()?;
        }
        Ok(asset)
    }

    // Include the range and validator so swapping two intact block files
    // can never splice data from a different offset or source revision.
    fn checksum(&self, asset: &str, start: u64, bytes: &[u8]) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(&self.ledger.scope);
        hash.update(asset);
        hash.update(&self.ledger.assets[asset]);
        hash.update(start.to_le_bytes());
        hash.update(bytes);
        hash.finalize().into()
    }

    fn block(&self, asset: &str, start: u64, len: u64) -> PathBuf {
        self.dir
            .join("blocks")
            .join(format!("{asset}-{start}-{len}"))
    }

    /// A damaged or externally removed interval may not have been counted
    /// in the ledger at all. Recover the actual storage total, never deduct
    /// it blindly from other verified ranges. Contents still need checksums.
    fn recount_blocks(&mut self) -> io::Result<()> {
        self.ledger.attempt.usage.checkpoint_bytes =
            self.ledger.block_bytes(&self.dir, &mut Vec::new())?;
        self.save()
    }

    pub(super) fn reuse(
        &mut self,
        asset: &str,
        start: u64,
        len: u64,
    ) -> io::Result<Option<Vec<u8>>> {
        let interval = self.interval(asset, start, len)?;
        let path = self.block(asset, start, len);
        let mut bytes = match read(&path, len + 32) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if bytes.len() as u64 != len + 32
            || self.checksum(asset, start, &bytes[32..]) != bytes[..32]
        {
            // Never feed corrupt cached bytes to the working copy. Only
            // refetch this interval, still under the original budget.
            fs::remove_file(path)?;
            self.recount_blocks()?;
            return Ok(None);
        }
        bytes.drain(..32);
        if !self.staged.contains(&interval) {
            self.check_scratch(len, 0)?;
            self.staged.insert(interval);
            let usage = &mut self.ledger.attempt.usage;
            usage.reused_bytes = usage.reused_bytes.saturating_add(len);
            usage.staged_bytes += len;
            self.save()?;
        }
        Ok(Some(bytes))
    }

    pub(super) fn store(&mut self, asset: &str, start: u64, bytes: &[u8]) -> io::Result<()> {
        let len = bytes.len() as u64;
        let interval = self.interval(asset, start, len)?;
        if self.staged.contains(&interval) || self.block(asset, start, len).try_exists()? {
            return Err(io::Error::other("duplicate checkpoint interval"));
        }
        self.check_scratch(len, len)?;
        require_space(&self.dir, len + 32)?;
        write(
            &self.block(asset, start, len),
            bytes,
            Some(&self.checksum(asset, start, bytes)),
        )?;
        self.staged.insert(interval);
        self.ledger.attempt.usage.checkpoint_bytes += len;
        self.ledger.attempt.usage.staged_bytes += len;
        self.save()
    }

    pub(super) fn publishing(&mut self, scope: &str) -> io::Result<()> {
        if self.ledger.scope != scope {
            return Err(io::Error::other(
                "source changed during transfer, review and plan again",
            ));
        }
        self.ledger.attempt.state = TransferState::Publishing;
        self.save()
    }

    /// A Stop before publication or a fully compensated failure is safe to
    /// resume. History advances the revision on failed compensation, so the
    /// map might contain a layer. Preserve Publishing as for a process crash.
    pub(super) fn publication_failed(&mut self, revision: u64) {
        if self.ledger.revision == revision {
            self.ledger.attempt.state = TransferState::Paused;
            let _ = self.save();
        }
    }

    pub(super) fn committed(&mut self, final_disk_bytes: Option<u64>) {
        self.sample_memory();
        self.ledger.attempt.usage.final_disk_bytes = final_disk_bytes;
        self.ledger.attempt.state = TransferState::Committed;
        if fs::remove_dir_all(self.dir.join("blocks")).is_ok() {
            self.ledger.attempt.usage.checkpoint_bytes = 0;
        }
        // The map has already committed. A ledger failure here must never
        // turn a committed edit into an apparent failure inviting a replay.
        let _ = self.save();
    }
}

impl Drop for Checkpoint {
    fn drop(&mut self) {
        if self.ledger.attempt.state == TransferState::Running {
            self.sample_memory();
            self.ledger.attempt.state = TransferState::Paused;
            let _ = self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(root: &Path, prior: Option<&str>) -> Request {
        Request {
            root: root.to_owned(),
            plan_id: digest("plan"),
            scope: digest("document and descriptor"),
            revision: 4,
            budget: TransferBudget::for_limits(32, 8),
            review: prior.map(|id| Review::Resume(id.to_owned())),
        }
    }

    fn id() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    #[test]
    fn catalog_replay_refuses_overflow_and_a_checkpoint_evicted_after_review() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        let mut transfer = request(root, None).start(first.clone()).unwrap();
        let key = transfer
            .bind("https://example.test/a", "\"v1\"", 16)
            .unwrap();
        transfer.store(&key, 0, b"abcdefgh").unwrap();
        // The first block already occupies both staging and checkpoint space.
        // Neither rejected overflow may charge or erase those bytes.
        let before = transfer.ledger.attempt.usage.clone();
        assert_eq!(before.staged_bytes, 8);
        assert_eq!(before.checkpoint_bytes, 8);
        assert!(transfer.staged(u64::MAX).is_err());
        assert_eq!(transfer.ledger.attempt.usage, before);
        assert!(transfer.store(&key, u64::MAX, b"abcdefgh").is_err());
        assert_eq!(transfer.ledger.attempt.usage, before);
        let saved = Ledger::inspect(root, &digest("plan")).unwrap().unwrap();
        assert_eq!(saved.attempt.usage, before);
        drop(transfer);

        let reviewed = request(root, Some(&first)).preflight().unwrap();
        let directory = root.join(digest("plan"));
        fs::rename(&directory, root.join("evicted")).unwrap();
        assert!(reviewed.start(id()).is_err());
        assert!(!directory.exists(), "no silent fallback to a fresh Add");
    }

    #[test]
    fn only_locked_matching_attempts_reuse_verified_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        let url = "https://example.test/private?token=secret";
        let mut transfer = request(root, None).start(first.clone()).unwrap();
        let key = transfer.bind(url, "\"v1\"", 16).unwrap();
        transfer.begin_request("example.test", 8).unwrap();
        transfer
            .response("example.test", 8, 8, 4, 12, None)
            .unwrap();
        transfer.store(&key, 0, b"abcdefgh").unwrap();
        assert!(request(root, Some(&first)).start(id()).is_err());
        let read_status = || Ledger::inspect(root, &digest("plan")).unwrap().unwrap();
        assert!(!read_status().resumable(4));
        let file = transfer.block(&key, 0, 8);
        let status = fs::read_to_string(transfer.dir.join("status.json")).unwrap();
        assert!(!status.contains("secret") && !status.contains("example.test"));
        drop(transfer);
        assert!(read_status().resumable(4));
        assert!(!read_status().resumable(5));
        assert!(request(root, Some(&id())).start(id()).is_err());
        let mut changed = request(root, Some(&first));
        changed.scope = digest("a different destination");
        assert!(changed.start(id()).is_err());
        let second = id();
        let mut resumed = request(root, Some(&first)).start(second.clone()).unwrap();
        assert!(resumed.resuming());
        assert!(resumed.bind(url, "\"v2\"", 16).is_err());
        assert!(resumed.bind(url, "\"v1\"", 17).is_err());
        assert_eq!(resumed.bind(url, "\"v1\"", 16).unwrap(), key);
        assert_eq!(resumed.reuse(&key, 0, 8).unwrap().unwrap(), b"abcdefgh");
        fs::copy(&file, resumed.block(&key, 8, 8)).unwrap();
        assert!(resumed.reuse(&key, 8, 8).unwrap().is_none());
        assert_eq!(read_status().attempt.usage.reused_bytes, 8);
        assert_eq!(read_status().attempt.usage.checkpoint_bytes, 8);
        drop(resumed);
        fs::write(file, [0; 40]).unwrap();
        let mut repaired = request(root, Some(&second)).start(id()).unwrap();
        assert!(repaired.reuse(&key, 0, 8).unwrap().is_none());
        repaired.store(&key, 0, b"abcdefgh").unwrap();
        assert!(repaired.publishing("wrong").is_err());
        repaired
            .publishing(&digest("document and descriptor"))
            .unwrap();
        assert!(!read_status().resumable(4));
        repaired.committed(Some(42));
        assert_eq!(read_status().attempt.state, TransferState::Committed);
        assert_eq!(read_status().attempt.usage.checkpoint_bytes, 0);
    }

    #[test]
    fn an_ordinary_add_never_overwrites_a_competing_attempt() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let stale = request(root, None).preflight().unwrap();
        let first = id();
        let mut transfer = request(root, None).start(first.clone()).unwrap();
        let key = transfer.bind("https://example.test", "\"v1\"", 8).unwrap();
        transfer.store(&key, 0, b"abcdefgh").unwrap();
        let file = transfer.block(&key, 0, 8);
        let record = transfer.dir.join("status.json");
        let running = fs::read(&record).unwrap();
        assert!(request(root, None).preflight().is_err());
        drop(transfer);
        assert!(request(root, None).preflight().is_err());
        assert!(stale.start(id()).is_err());
        assert!(file.exists());

        // A process death leaves the same ledger marked Running, with no lock.
        fs::write(&record, &running).unwrap();
        assert!(request(root, None).start(id()).is_err());
        assert_eq!(fs::read(&record).unwrap(), running);
        let mut resumed = request(root, Some(&first))
            .preflight()
            .unwrap()
            .start(id())
            .unwrap();
        assert_eq!(resumed.reuse(&key, 0, 8).unwrap().unwrap(), b"abcdefgh");
        resumed
            .publishing(&digest("document and descriptor"))
            .unwrap();
        resumed.committed(Some(8));
        drop(resumed);

        // A completion that predated preflight is distinguishable from one
        // that raced a previous Add or another caller's reviewed retry.
        let stale = request(root, None).preflight().unwrap();
        let mut next = request(root, None)
            .preflight()
            .unwrap()
            .start(id())
            .unwrap();
        next.publishing(&digest("document and descriptor")).unwrap();
        next.committed(Some(8));
        drop(next);
        assert!(stale.start(id()).is_err());
        assert!(request(root, None).start(id()).is_err());
    }

    #[test]
    fn uncertain_publication_survives_retry_and_queue_pressure() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let stale = request(root, None).preflight().unwrap();
        let first = id();
        let mut transfer = request(root, None).start(first.clone()).unwrap();
        transfer
            .publishing(&digest("document and descriptor"))
            .unwrap();
        transfer.publication_failed(5); // History advanced despite the error.
        drop(transfer);
        assert!(request(root, None).preflight().is_err());
        assert!(stale.start(id()).is_err());
        let mut restart = request(root, None);
        restart.review = Some(Review::Restart(first.clone()));
        assert!(restart.start(id()).is_err());
        assert!(request(root, Some(&first)).start(id()).is_err());

        let mut active = Vec::new();
        for n in 1..MAX_PLANS {
            let mut next = request(root, None);
            next.plan_id = digest(n.to_string());
            active.push(next.start(id()).unwrap());
        }
        let mut other = request(root, None);
        other.plan_id = digest("other");
        assert!(other.start(id()).is_err());
        active.pop();
        let mut other = request(root, None);
        other.plan_id = digest("other");
        let _admitted = other.start(id()).unwrap();
        let prior = Ledger::inspect(root, &digest("plan")).unwrap().unwrap();
        assert_eq!(prior.attempt.job_id, first);
        assert_eq!(prior.attempt.state, TransferState::Publishing);
    }

    #[test]
    fn even_an_empty_paused_attempt_requires_an_explicit_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        drop(request(root, None).start(first.clone()).unwrap());
        assert!(request(root, None).preflight().is_err());
        assert!(request(root, Some(&first)).preflight().is_err());
        let mut restart = request(root, None);
        restart.review = Some(Review::Restart(first));
        let fresh = restart.preflight().unwrap().start(id()).unwrap();
        assert_eq!(fresh.ledger.attempt.usage, TransferUsage::default());
    }

    #[test]
    fn rollback_and_start_over_are_bound_to_the_reviewed_attempt() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        let restart = |job: &str| {
            let mut next = request(root, None);
            next.review = Some(Review::Restart(job.to_string()));
            next
        };
        let mut initial = request(root, None).start(first.clone()).unwrap();
        let key = initial.bind("https://example.test", "\"v1\"", 8).unwrap();
        initial.store(&key, 0, b"abcdefgh").unwrap();
        initial
            .publishing(&digest("document and descriptor"))
            .unwrap();
        assert!(restart(&first).start(id()).is_err());
        initial.publication_failed(4);
        drop(initial);

        // Simulate a competing Resume while the confirmation is open.
        let prior = restart(&first);
        let second = id();
        let resumed = request(root, Some(&first)).start(second.clone()).unwrap();
        let file = resumed.block(&key, 0, 8);
        drop(resumed);
        assert!(prior.start(id()).is_err());
        assert!(file.exists());
        let fresh = restart(&second).start(id()).unwrap();
        assert!(!fresh.resuming() && !file.exists());
        assert_eq!(fresh.ledger.attempt.usage, TransferUsage::default());
    }

    #[test]
    fn catalog_replay_failed_reservation_save_does_not_charge_an_unsent_request() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        let mut transfer = request(root, None).start(first.clone()).unwrap();
        let key = transfer.bind("a", "v1", 24).unwrap();
        transfer.begin_request("a", 8).unwrap();
        transfer.response("a", 8, 8, 4, 12, None).unwrap();
        transfer.store(&key, 0, b"abcdefgh").unwrap();
        transfer.begin_request("a", 8).unwrap(); // Dispatched, no response.

        // Fail just the next atomic replacement, then let Drop save the pause.
        let status = transfer.dir.join("status.json");
        let saved = transfer.dir.join("saved.json");
        fs::rename(&status, &saved).unwrap();
        fs::create_dir(&status).unwrap();
        assert!(transfer.begin_request("a", 8).is_err());
        fs::remove_dir(&status).unwrap();
        fs::rename(saved, status).unwrap();
        drop(transfer);

        let mut resumed = request(root, Some(&first)).start(id()).unwrap();
        let usage = &resumed.ledger.attempt.usage;
        assert_eq!(usage.requests, 2);
        assert_eq!(usage.reserved_body_bytes, 16);
        assert_eq!(usage.observed_body_bytes, 8);
        assert_eq!(resumed.reuse(&key, 0, 8).unwrap().unwrap(), b"abcdefgh");
        resumed.begin_request("a", 8).unwrap();
        resumed.begin_request("a", 8).unwrap();
        assert!(resumed.begin_request("a", 1).is_err());
    }

    #[test]
    fn interrupted_reservation_and_per_host_backoff_survive_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut transfer = request(root, None).start(id()).unwrap();
        assert!(require_space(root, u64::MAX).is_err());
        assert!(transfer.begin_request("one", 9).is_err());
        transfer.begin_request("one", 8).unwrap();
        transfer
            .response("one", 8, 2, 21, 14, Some(now() + 3600))
            .unwrap();
        assert_eq!(transfer.ledger.attempt.usage.observed_body_bytes, 2);
        let mut restart = request(root, None);
        restart.review = Some(Review::Restart(transfer.ledger.attempt.job_id.clone()));
        drop(transfer);
        assert!(restart.start(id()).is_err(), "respect provider backoff");
        let mut other = request(root, None);
        other.plan_id = digest("different plan");
        let mut transfer = other.start(id()).unwrap();
        assert!(transfer.begin_request("one", 8).is_err());
        for _ in 0..4 {
            transfer.begin_request("two", 8).unwrap();
        }
        assert!(transfer.begin_request("two", 1).is_err());
        let usage = &transfer.ledger.attempt.usage;
        assert_eq!(usage.reserved_body_bytes, 32);
        assert_eq!(usage.observed_body_bytes, 0);
    }

    #[test]
    fn overlapping_transfers_preserve_the_longest_provider_backoff() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let start = |plan: &str| {
            let mut next = request(root, None);
            next.plan_id = digest(plan);
            next.start(id()).unwrap()
        };
        let mut first = start("first");
        let mut second = start("second");
        // Both requests were in flight before either 429 arrived.
        first.begin_request("one", 8).unwrap();
        second.begin_request("one", 8).unwrap();
        first
            .response("one", 8, 0, 0, 0, Some(now() + 3600))
            .unwrap();
        second.response("one", 8, 0, 0, 0, Some(now())).unwrap();
        let mut third = start("third");
        assert!(third.begin_request("one", 8).is_err());
        assert_eq!(third.ledger.attempt.usage.requests, 0);
        assert_eq!(
            first.ledger.attempt.retry_after_unix,
            second.ledger.attempt.retry_after_unix
        );
        third.begin_request("two", 8).unwrap();
    }

    #[test]
    fn observed_totals_revisits_and_shared_scratch_have_separate_limits() {
        let temp = tempfile::tempdir().unwrap();
        let mut r = request(temp.path(), None);
        r.budget.scratch_bytes = 24;
        r.budget.metadata_bytes = 8;
        let mut c = r.start(id()).unwrap();
        assert_eq!(c.request_limit(128), 8);
        c.begin_request("a", 8).unwrap();
        c.response("a", 8, 8, 4, 20, None).unwrap();
        c.metadata_payload(3).unwrap();
        let key = c.bind("a", "version", 16).unwrap();
        c.store(&key, 0, b"abcdefgh").unwrap();
        for _ in 0..2 {
            assert_eq!(c.reuse(&key, 0, 8).unwrap().unwrap(), b"abcdefgh");
        }
        assert!(c.store(&key, 0, b"abcdefgh").is_err());
        assert!(c.reuse("../bad", 0, 8).is_err());
        assert!(c.reuse(&key, u64::MAX, 8).is_err());
        assert!(c.store(&key, 8, b"abcdefgh").is_err());
        let u = &c.ledger.attempt.usage;
        assert_eq!(
            (
                u.observed_body_bytes,
                u.observed_wire_bytes,
                u.metadata_bytes
            ),
            (8, 32, 7)
        );
        assert!(u.process_peak_bytes.is_some_and(|n| n > 0));
        assert_eq!(
            (u.reused_bytes, u.staged_bytes, u.checkpoint_bytes),
            (0, 8, 8)
        );
        c.staged(8).unwrap();
        assert!(c.staged(1).is_err());
        assert!(c.metadata_payload(2).is_err());
        assert!(c.begin_request("a", 1).is_err());
    }

    #[test]
    fn page_and_merged_copy_may_share_all_remaining_scratch() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = request(temp.path(), None).start(id()).unwrap();
        c.staged(30).unwrap();
        c.staged(34).unwrap();
        assert!(c.staged(1).is_err());
        for _ in 0..4 {
            c.begin_request("a", 7).unwrap();
        }
        assert_eq!(c.request_limit(100), 4);
    }

    #[test]
    fn releasing_a_lock_does_not_wait_for_inherited_file_handles() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("owner");
        let owner = lock(&path).unwrap();
        let inherited = owner.0.try_clone().unwrap();
        assert!(lock(&path).is_err());
        drop(owner);
        let next = lock(&path).unwrap();
        drop(inherited);
        assert!(lock(&path).is_err());
        drop(next);
        assert!(lock(&path).is_ok());
    }

    #[test]
    fn abandoned_workers_cannot_permanently_fill_the_queue() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for n in 0..MAX_PLANS {
            let mut entry = request(root, None);
            entry.plan_id = digest(n.to_string());
            let worker = entry.start(id()).unwrap();
            let status = worker.dir.join("status.json");
            let running = fs::read(&status).unwrap();
            drop(worker);
            // Simulate a killed process. The lock is gone but the last durable
            // state is Running, and a later revision cannot restart this plan.
            fs::write(&status, running).unwrap();
        }
        let mut fresh = request(root, None);
        fresh.revision += 1;
        let _admitted = fresh.start(id()).unwrap();
        let remaining = (0..MAX_PLANS)
            .filter(|n| root.join(digest(n.to_string())).is_dir())
            .count();
        assert_eq!(remaining, MAX_PLANS - 1);
    }

    #[test]
    fn interrupted_first_block_is_recounted_before_review_and_verified_on_resume() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        let mut worker = request(root, None).start(first.clone()).unwrap();
        let key = worker.bind("https://example.test", "\"v1\"", 16).unwrap();
        let status = worker.dir.join("status.json");
        let running = fs::read(&status).unwrap();
        let partial = worker.dir.join("blocks/.tmp123456");
        fs::write(&partial, [0u8; 40]).unwrap();
        worker.store(&key, 0, b"abcdefgh").unwrap();
        drop(worker);
        // The first block was renamed, but the usage update was not.
        fs::write(&status, &running).unwrap();
        let observed = Ledger::inspect(root, &digest("plan")).unwrap().unwrap();
        assert!(observed.resumable(4));
        assert_eq!(observed.attempt.usage.checkpoint_bytes, 8);
        assert_eq!(fs::read(&status).unwrap(), running);
        assert!(partial.exists(), "inspection is read-only");
        let mut resumed = request(root, Some(&first))
            .preflight()
            .unwrap()
            .start(id())
            .unwrap();
        assert!(!partial.exists());
        assert_eq!(resumed.reuse(&key, 0, 8).unwrap().unwrap(), b"abcdefgh");
        assert!(resumed.reuse(&key, 8, 8).unwrap().is_none());
    }

    #[test]
    fn interrupted_start_over_cannot_resume_a_paused_attempt_without_blocks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        let mut worker = request(root, None).start(first.clone()).unwrap();
        let key = worker.bind("https://example.test", "\"v1\"", 8).unwrap();
        worker.store(&key, 0, b"abcdefgh").unwrap();
        let dir = worker.dir.clone();
        drop(worker);
        let reviewed = request(root, Some(&first)).preflight().unwrap();
        let status = dir.join("status.json");
        let paused = fs::read(&status).unwrap();
        // Start Over died after deleting the blocks but before recording its job.
        fs::remove_dir_all(dir.join("blocks")).unwrap();
        let observed = Ledger::inspect(root, &digest("plan")).unwrap().unwrap();
        assert_eq!(observed.attempt.usage.checkpoint_bytes, 0);
        assert!(!observed.resumable(4));
        assert!(reviewed.start(id()).is_err());
        assert_eq!(fs::read(&status).unwrap(), paused);
        let mut restart = request(root, None);
        restart.review = Some(Review::Restart(first));
        let fresh = restart.preflight().unwrap().start(id()).unwrap();
        assert_eq!(fresh.ledger.attempt.usage, TransferUsage::default());
    }

    #[test]
    fn interrupted_restart_requires_review_and_refuses_linked_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        let worker = request(root, None).start(first.clone()).unwrap();
        let dir = worker.dir.clone();
        let status = dir.join("status.json");
        let running = fs::read(&status).unwrap();
        drop(worker);
        fs::write(&status, &running).unwrap();
        let blocks = dir.join("blocks");
        fs::remove_dir(&blocks).unwrap();
        let inspected = || Ledger::inspect(root, &digest("plan"));
        let observed = inspected().unwrap().unwrap();
        assert_eq!(observed.attempt.state, TransferState::Paused);
        assert!(!observed.resumable(4));
        assert!(request(root, None).preflight().is_err());
        let restart = || {
            let mut request = request(root, None);
            request.review = Some(Review::Restart(first.clone()));
            request.preflight().unwrap().start(id())
        };
        let external = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(external.path(), &blocks).unwrap();
        assert!(inspected().is_err());
        fs::remove_file(&blocks).unwrap();
        let scratch = dir.join("staging");
        std::os::unix::fs::symlink(external.path(), &scratch).unwrap();
        assert!(restart().is_err());
        assert!(external.path().is_dir());
        fs::remove_file(scratch).unwrap();
        let fresh = restart().unwrap();
        assert_eq!(fresh.ledger.attempt.usage, TransferUsage::default());
    }

    #[test]
    fn a_full_queue_preserves_active_transfers() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut active = Vec::new();
        for n in 0..MAX_PLANS {
            let mut entry = request(root, None);
            entry.plan_id = digest(n.to_string());
            active.push(entry.start(id()).unwrap());
        }
        assert!(request(root, None).start(id()).is_err());
        active.pop();
        let _admitted = request(root, None).start(id()).unwrap();
        for entry in &active {
            assert!(entry.dir.is_dir());
        }
    }
}
