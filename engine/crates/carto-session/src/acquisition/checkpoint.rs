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

fn lock(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    file.try_lock()
        .map_err(|_| io::Error::other("a transfer already owns this queue or plan"))?;
    Ok(file)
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
pub(super) fn require_space(path: &Path, bytes: u64) -> io::Result<()> {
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
        if ledger.attempt.state == TransferState::Running
            && let Ok(owner) = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(dir.join("owner"))
            && owner.metadata()?.is_file()
            && owner.try_lock().is_ok()
        {
            ledger = Self::load(&dir)?;
            if ledger.attempt.state == TransferState::Running {
                ledger.attempt.state = TransferState::Paused;
            }
        }
        Ok(Some(ledger))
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
    _owner: File,
    ledger: Ledger,
    resuming: bool,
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
                    if ledger.is_some_and(|l| {
                        matches!(
                            l.attempt.state,
                            TransferState::Publishing | TransferState::Running
                        )
                    }) {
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
        if let Some(ledger) = &mut prior
            && ledger.attempt.state == TransferState::Running
        {
            // We own the writer lock, so the previous worker is gone.
            ledger.attempt.state = TransferState::Paused;
        }
        self.check(prior.as_ref())?;
        let ledger = if let Some(mut ledger) = prior.filter(|_| resuming) {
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
        };
        if resuming {
            let mut checkpoint = checkpoint;
            checkpoint.recount_blocks()?;
            Ok(checkpoint)
        } else {
            checkpoint.save()?;
            Ok(checkpoint)
        }
    }
}

impl Checkpoint {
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

    pub(super) fn begin_request(&mut self, host: &str, bytes: u64) -> io::Result<()> {
        match read(&self.throttle_path(host), 8) {
            Ok(bytes) => {
                let until = u64::from_be_bytes(
                    bytes
                        .try_into()
                        .map_err(|_| io::Error::other("invalid backoff"))?,
                );
                if let Some(delay) = until.checked_sub(now()).filter(|n| *n > 0) {
                    return Err(io::Error::other(format!(
                        "provider throttled, retry after {delay} seconds"
                    )));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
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
        self.save()
    }

    pub(super) fn response(
        &mut self,
        host: &str,
        reserved: u64,
        body: u64,
        metadata: u64,
        retry: Option<u64>,
    ) -> io::Result<()> {
        let usage = &mut self.ledger.attempt.usage;
        if body > reserved || reserved > usage.reserved_body_bytes {
            return Err(io::Error::other("response exceeded its reservation"));
        }
        usage.reserved_body_bytes -= reserved - body;
        usage.observed_body_bytes = usage.observed_body_bytes.saturating_add(body);
        usage.peak_buffer_bytes = usage.peak_buffer_bytes.max(body);
        usage.metadata_bytes = usage.metadata_bytes.saturating_add(metadata);
        self.ledger.attempt.retry_after_unix = retry.map(|delay| now().saturating_add(delay));
        if let Some(until) = self.ledger.attempt.retry_after_unix {
            write(&self.throttle_path(host), &until.to_be_bytes(), None)?;
        }
        self.save()?;
        if self.ledger.attempt.usage.metadata_bytes > self.ledger.budget.metadata_bytes {
            return Err(io::Error::other("metadata budget exhausted"));
        }
        Ok(())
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
        let usage = &mut self.ledger.attempt.usage;
        if bytes
            > self
                .ledger
                .budget
                .body_bytes
                .saturating_sub(usage.staged_bytes)
        {
            return Err(io::Error::other("staging budget exhausted"));
        }
        usage.staged_bytes += bytes;
        self.save()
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
        let mut bytes = 0u64;
        for (n, entry) in fs::read_dir(self.dir.join("blocks"))?.enumerate() {
            if n as u64 >= self.ledger.budget.requests {
                return Err(io::Error::other(
                    "checkpoint block count exceeds request budget",
                ));
            }
            let metadata = entry?.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::other("unsafe checkpoint block"));
            }
            bytes = bytes.saturating_add(metadata.len().saturating_sub(32));
        }
        self.ledger.attempt.usage.checkpoint_bytes = bytes;
        self.save()
    }

    pub(super) fn reuse(
        &mut self,
        asset: &str,
        start: u64,
        len: u64,
    ) -> io::Result<Option<Vec<u8>>> {
        if !self.resuming {
            return Ok(None);
        }
        if len
            > self
                .ledger
                .budget
                .body_bytes
                .saturating_sub(self.ledger.attempt.usage.staged_bytes)
        {
            return Err(io::Error::other("staging budget exhausted"));
        }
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
        self.ledger.attempt.usage.reused_bytes += len;
        self.ledger.attempt.usage.staged_bytes += len;
        self.save()?;
        Ok(Some(bytes))
    }

    pub(super) fn store(&mut self, asset: &str, start: u64, bytes: &[u8]) -> io::Result<()> {
        let len = bytes.len() as u64;
        let usage = &mut self.ledger.attempt.usage;
        if len
            > self
                .ledger
                .budget
                .body_bytes
                .saturating_sub(usage.checkpoint_bytes)
            || len
                > self
                    .ledger
                    .budget
                    .body_bytes
                    .saturating_sub(usage.staged_bytes)
        {
            return Err(io::Error::other("checkpoint or staging budget exhausted"));
        }
        require_space(&self.dir, len + 32)?;
        write(
            &self.block(asset, start, len),
            bytes,
            Some(&self.checksum(asset, start, bytes)),
        )?;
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
    fn only_locked_matching_attempts_reuse_verified_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = id();
        let url = "https://example.test/private?token=secret";
        let mut transfer = request(root, None).start(first.clone()).unwrap();
        let key = transfer.bind(url, "\"v1\"", 16).unwrap();
        transfer.begin_request("example.test", 8).unwrap();
        transfer.response("example.test", 8, 8, 4, None).unwrap();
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
    fn interrupted_reservation_and_per_host_backoff_survive_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut transfer = request(root, None).start(id()).unwrap();
        assert!(require_space(root, u64::MAX).is_err());
        assert!(transfer.begin_request("one", 9).is_err());
        transfer.begin_request("one", 8).unwrap();
        transfer.response("one", 8, 2, 21, Some(3600)).unwrap();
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
