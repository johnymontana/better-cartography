//! Owned staging and issued filesystem checkpoints (#579).
//! A prepared output is private. Claim only its in-memory `issued` bit under a
//! run permit, then journal and perform I/O outside that permit. Once issued,
//! Stop cannot promise that the external write was undone.
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{JobHandle, JobOutput, JobSpec, JobTicket, Session, SessionError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DestinationBasis {
    length: u64,
    modified: Option<SystemTime>,
    directory: bool,
    digest: [u8; 32],
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}
pub(crate) fn basis(path: &Path) -> Result<Option<DestinationBasis>, SessionError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(path, error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(SessionError::Other(
            "Cannot publish over a symbolic link".into(),
        ));
    }
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Ok(Some(DestinationBasis {
        length: metadata.len(),
        modified: metadata.modified().ok(),
        directory: metadata.is_dir(),
        digest: content_fingerprint(path)?,
        #[cfg(unix)]
        device: metadata.dev(),
        #[cfg(unix)]
        inode: metadata.ino(),
    }))
}
// Match package I/O's depth/count bounds, with explicit aggregate byte/name
// limits. Stream file bytes in a fixed buffer; nested same-length edits change
// the proof even when the package root's inode/mtime do not.
fn content_fingerprint(root: &Path) -> Result<[u8; 32], SessionError> {
    use sha2::{Digest, Sha256};
    struct Scan {
        hash: Sha256,
        entries: usize,
        bytes: u64,
        names: usize,
    }
    fn visit(scan: &mut Scan, path: &Path, depth: usize) -> Result<(), SessionError> {
        if depth > 64 || scan.entries >= 100_000 {
            return Err(SessionError::Other(
                "Publication fingerprint exceeds package depth/entry bounds".into(),
            ));
        }
        scan.entries += 1;
        let before = fs::symlink_metadata(path).map_err(|e| io(path, e))?;
        if before.file_type().is_symlink() {
            return Err(SessionError::Other(
                "Publication fingerprint refuses symbolic links".into(),
            ));
        }
        if before.is_dir() {
            scan.hash.update(b"directory\0");
            let mut names = Vec::new();
            for entry in fs::read_dir(path).map_err(|e| io(path, e))? {
                let name = entry.map_err(|e| io(path, e))?.file_name();
                scan.names = scan
                    .names
                    .checked_add(name.len())
                    .ok_or_else(|| SessionError::Other("Publication name bound overflow".into()))?;
                if names.len() + scan.entries >= 100_000 || scan.names > 32 << 20 {
                    return Err(SessionError::Other(
                        "Publication fingerprint exceeds entry/name bounds".into(),
                    ));
                }
                names.push(name);
            }
            names.sort();
            for name in names {
                let bytes = name.as_encoded_bytes();
                scan.hash.update((bytes.len() as u64).to_le_bytes());
                scan.hash.update(bytes);
                visit(scan, &path.join(name), depth + 1)?;
            }
        } else if before.is_file() {
            scan.hash.update(b"file\0");
            scan.hash.update(before.len().to_le_bytes());
            let mut file = fs::File::open(path).map_err(|e| io(path, e))?;
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let count = file.read(&mut buffer).map_err(|e| io(path, e))?;
                if count == 0 {
                    break;
                }
                scan.bytes = scan
                    .bytes
                    .checked_add(count as u64)
                    .ok_or_else(|| SessionError::Other("Publication byte bound overflow".into()))?;
                if scan.bytes > 256 << 30 {
                    return Err(SessionError::Other(
                        "Publication fingerprint exceeds 256 GiB".into(),
                    ));
                }
                scan.hash.update(&buffer[..count]);
            }
        } else {
            return Err(SessionError::Other(
                "Publication fingerprint requires regular files/directories".into(),
            ));
        }
        let after = fs::symlink_metadata(path).map_err(|e| io(path, e))?;
        if before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
            || before.file_type() != after.file_type()
        {
            return Err(SessionError::Other(
                "Destination changed while fingerprinting".into(),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if before.dev() != after.dev() || before.ino() != after.ino() {
                return Err(SessionError::Other(
                    "Destination identity changed while fingerprinting".into(),
                ));
            }
        }
        Ok(())
    }
    let mut scan = Scan {
        hash: Sha256::new(),
        entries: 0,
        bytes: 0,
        names: 0,
    };
    visit(&mut scan, root, 0)?;
    Ok(scan.hash.finalize().into())
}

/// One process-wide lock for our package/database/asset and export publishers.
/// It is acquired outside the commit permit and never locks the live engine.
pub(crate) fn publication_lock(
    cancelled: &mut impl FnMut() -> bool,
) -> std::io::Result<std::sync::MutexGuard<'static, ()>> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    loop {
        if cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Cancelled before filesystem publication",
            ));
        }
        match LOCK.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(error)) => return Ok(error.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
        }
    }
}

/// Pin an authorized parent by actual directory identity. All final renames use
/// this open directory descriptor, so a concurrent path alias cannot redirect
/// publication into another directory after verification.
pub(crate) struct PinnedDirectory {
    lexical: PathBuf,
    canonical: PathBuf,
    file: fs::File,
}
impl PinnedDirectory {
    pub(crate) fn open(path: &Path) -> Result<Self, SessionError> {
        let lexical = std::path::absolute(path).map_err(|e| io(path, e))?;
        let canonical = fs::canonicalize(&lexical).map_err(|e| io(path, e))?;
        let file = fs::File::open(&canonical).map_err(|e| io(path, e))?;
        if !file.metadata().map_err(|e| io(path, e))?.is_dir() {
            return Err(SessionError::Other(
                "Publication parent is not a directory".into(),
            ));
        }
        let pinned = Self {
            lexical,
            canonical,
            file,
        };
        pinned.verify()?;
        Ok(pinned)
    }
    pub(crate) fn canonical(&self) -> &Path {
        &self.canonical
    }
    pub(crate) fn verify(&self) -> Result<(), SessionError> {
        use std::os::unix::fs::MetadataExt;
        let actual = fs::metadata(&self.lexical).map_err(|e| io(&self.lexical, e))?;
        let pinned = self.file.metadata().map_err(|e| io(&self.lexical, e))?;
        if !actual.is_dir()
            || actual.dev() != pinned.dev()
            || actual.ino() != pinned.ino()
            || fs::canonicalize(&self.lexical).map_err(|e| io(&self.lexical, e))? != self.canonical
        {
            return Err(SessionError::Other(
                "Authorized output parent identity/alias changed; inspect its actual location"
                    .into(),
            ));
        }
        Ok(())
    }
    pub(crate) fn sync(&self) -> Result<(), SessionError> {
        self.file.sync_all().map_err(|e| io(&self.lexical, e))
    }
    fn descendants(&self, parent: &Path, created: &mut Vec<PathBuf>) -> Result<Self, SessionError> {
        use std::os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        };
        self.verify()?;
        let relative = parent
            .strip_prefix(&self.lexical)
            .map_err(|_| SessionError::Other("Output parent escaped its pinned ancestor".into()))?;
        let mut file = self.file.try_clone().map_err(|e| io(parent, e))?;
        let mut lexical = self.lexical.clone();
        let mut canonical = self.canonical.clone();
        for (index, component) in relative.components().enumerate() {
            let std::path::Component::Normal(name) = component else {
                return Err(SessionError::Other(
                    "Output parents cannot contain traversal components".into(),
                ));
            };
            if index >= 128 {
                return Err(SessionError::Other(
                    "Output parent depth exceeds 128".into(),
                ));
            }
            lexical.push(name);
            canonical.push(name);
            let name = std::ffi::CString::new(name.as_bytes())
                .map_err(|_| SessionError::Other("Invalid output parent name".into()))?;
            if unsafe { libc::mkdirat(file.as_raw_fd(), name.as_ptr(), 0o777) } == 0 {
                created.push(lexical.clone());
            } else {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(io(&lexical, error));
                }
            }
            let child = unsafe {
                libc::openat(
                    file.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if child < 0 {
                return Err(io(&lexical, std::io::Error::last_os_error()));
            }
            file = unsafe { fs::File::from_raw_fd(child) };
        }
        let target = Self {
            lexical,
            canonical,
            file,
        };
        target.verify()?;
        Ok(target)
    }
}
pub(crate) fn rename_pinned(
    candidate: &Path,
    source: &PinnedDirectory,
    destination: &Path,
    target: &PinnedDirectory,
    exchange: bool,
) -> Result<(), SessionError> {
    rename_pinned_with(candidate, source, destination, target, exchange, || {})
}
fn rename_pinned_with(
    candidate: &Path,
    source: &PinnedDirectory,
    destination: &Path,
    target: &PinnedDirectory,
    exchange: bool,
    after_verify: impl FnOnce(),
) -> Result<(), SessionError> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    source.verify()?;
    target.verify()?;
    after_verify();
    let name = |path: &Path| {
        std::ffi::CString::new(
            path.file_name()
                .ok_or_else(|| SessionError::Other("Output has no file name".into()))?
                .as_bytes(),
        )
        .map_err(|_| SessionError::Other("Invalid output file name".into()))
    };
    let a = name(candidate)?;
    let b = name(destination)?;
    // `renameatx_np` with RENAME_SWAP/RENAME_EXCL is one Darwin call on every
    // Apple platform (macOS 10.12, iOS 10.0), not only macOS.
    #[cfg(target_vendor = "apple")]
    let result = unsafe {
        libc::renameatx_np(
            source.file.as_raw_fd(),
            a.as_ptr(),
            target.file.as_raw_fd(),
            b.as_ptr(),
            if exchange {
                libc::RENAME_SWAP
            } else {
                libc::RENAME_EXCL
            },
        )
    };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let result = unsafe {
        libc::renameat2(
            source.file.as_raw_fd(),
            a.as_ptr(),
            target.file.as_raw_fd(),
            b.as_ptr(),
            if exchange {
                libc::RENAME_EXCHANGE
            } else {
                libc::RENAME_NOREPLACE
            },
        )
    };
    #[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
    {
        let _ = (a, b, exchange);
        Err(SessionError::Other(
            "This platform has no audited atomic exclusive/exchange publisher".into(),
        ))
    }
    #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
    {
        if result != 0 {
            return Err(io(destination, std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

fn io(path: &Path, error: std::io::Error) -> SessionError {
    SessionError::Write {
        path: path.to_path_buf(),
        error,
    }
}

/// Retains candidate/old destination recovery until the actual publication is
/// known. Destruction after an issued but uncompleted effect keeps recovery;
/// ordinary preparation failure/cancellation deletes the owned private stage.
#[cfg(test)]
type BeforeRename = Box<dyn FnOnce(&Path) + Send>;

pub(crate) struct PublicationStage {
    destination: PathBuf,
    directory: Option<tempfile::TempDir>,
    candidate: PathBuf,
    basis: Option<DestinationBasis>,
    ancestor: PinnedDirectory,
    issued: bool,
    published: bool,
    finished: bool,
    created_parents: Vec<PathBuf>,
    #[cfg(test)]
    before_rename: Option<BeforeRename>,
    #[cfg(test)]
    fail_rename: bool,
    #[cfg(test)]
    fail_sync: bool,
}
#[derive(Debug)]
pub(crate) struct PublicationFailure {
    pub error: SessionError,
    pub published: bool,
    pub recovery_directory: Option<PathBuf>,
}
impl PublicationStage {
    /// Host artifact creation requires absence both now and at the final
    /// directory-FD-relative exclusive rename; a race-created target survives.
    pub(crate) fn new_absent(destination: &Path) -> Result<Self, SessionError> {
        let stage = Self::new(destination)?;
        if stage.basis.is_some() {
            return Err(SessionError::Other(
                "New output destination already exists".into(),
            ));
        }
        Ok(stage)
    }

    pub(crate) fn new(destination: &Path) -> Result<Self, SessionError> {
        let destination = std::path::absolute(destination).map_err(|e| io(destination, e))?;
        let observed = basis(&destination)?;
        // Preparation must not create any public parent directories. Stage on
        // the same volume in the nearest existing ancestor; parent creation is
        // itself part of the explicitly issued external effect.
        let parent = destination
            .parent()
            .ok_or_else(|| SessionError::Other("Output has no parent".into()))?;
        let existing = parent
            .ancestors()
            .find(|path| path.is_dir())
            .ok_or_else(|| {
                SessionError::Other("Output has no existing ancestor directory".into())
            })?;
        let ancestor = PinnedDirectory::open(existing)?;
        let directory = tempfile::Builder::new()
            .prefix(".carto-effect-")
            .tempdir_in(ancestor.canonical())
            .map_err(|e| io(existing, e))?;
        let candidate = directory.path().join(
            destination
                .file_name()
                .ok_or_else(|| SessionError::Other("Output names no file".into()))?,
        );
        Ok(Self {
            destination,
            directory: Some(directory),
            candidate,
            basis: observed,
            ancestor,
            issued: false,
            published: false,
            finished: false,
            created_parents: Vec::new(),
            #[cfg(test)]
            before_rename: None,
            #[cfg(test)]
            fail_rename: false,
            #[cfg(test)]
            fail_sync: false,
        })
    }
    pub(crate) fn candidate(&self) -> &Path {
        &self.candidate
    }
    pub(crate) fn destination(&self) -> &Path {
        &self.destination
    }
    pub(crate) fn recovery_directory(&self) -> PathBuf {
        self.directory
            .as_ref()
            .expect("stage retained")
            .path()
            .to_path_buf()
    }
    /// Bounded memory movement only. Call while holding the final admission.
    pub(crate) fn mark_issued(&mut self) {
        self.issued = true;
    }
    pub(crate) fn outputs(&self) -> Vec<JobOutput> {
        std::iter::once(JobOutput {
            path: self.destination.clone(),
            published: self.published,
        })
        .chain(self.created_parents.iter().cloned().map(|path| JobOutput {
            path,
            published: true,
        }))
        .collect()
    }
    pub(crate) fn verify_basis(&self) -> Result<(), SessionError> {
        self.ancestor.verify()?;
        if basis(&self.destination)? != self.basis {
            return Err(SessionError::Other("Output destination changed during preparation; inspect it before starting a new operation".into()));
        }
        Ok(())
    }
    pub(crate) fn publish(&mut self) -> Result<(), Box<PublicationFailure>> {
        if !self.issued {
            return Err(Box::new(PublicationFailure {
                error: SessionError::Other("External publication was not admitted".into()),
                published: false,
                recovery_directory: None,
            }));
        }
        let _publication = publication_lock(&mut || false).map_err(|error| {
            Box::new(PublicationFailure {
                error: io(&self.destination, error),
                published: false,
                recovery_directory: None,
            })
        })?;
        let result = (|| {
            self.verify_basis()?;
            let target = self.ancestor.descendants(
                self.destination.parent().expect("output parent"),
                &mut self.created_parents,
            )?;
            let source = PinnedDirectory::open(self.candidate.parent().expect("candidate parent"))?;
            #[cfg(test)]
            if let Some(interpose) = self.before_rename.take() {
                interpose(&self.destination);
            }
            #[cfg(test)]
            if self.fail_rename {
                return Err(io(
                    &self.destination,
                    std::io::Error::other("injected rename failure"),
                ));
            }
            rename_pinned(
                &self.candidate,
                &source,
                &self.destination,
                &target,
                self.basis.is_some(),
            )?;
            self.published = true;
            target.verify()?;
            source.verify()?;
            if self.basis.is_some() && basis(&self.candidate)? != self.basis {
                return Err(SessionError::Other("Destination changed between verification and atomic exchange; the displaced contents are retained for recovery".into()));
            }
            #[cfg(test)]
            if self.fail_sync {
                let parent = self.destination.parent().expect("absolute output parent");
                return Err(io(
                    parent,
                    std::io::Error::other("injected parent sync failure"),
                ));
            }
            target.sync()?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.finished = true;
                Ok(())
            }
            Err(error) => {
                if self.published
                    || (!self.created_parents.is_empty() && self.ancestor.verify().is_err())
                {
                    let recovery = self.directory.take().map(tempfile::TempDir::keep);
                    self.finished = true;
                    Err(Box::new(PublicationFailure {
                        error,
                        published: true,
                        recovery_directory: recovery,
                    }))
                } else {
                    // No rename/exchange succeeded. Owned private output is
                    // safe to remove; actual failure is not a clean Stop.
                    self.finished = true;
                    let error = if self.created_parents.is_empty() {
                        error
                    } else {
                        SessionError::Other(format!(
                            "{error}; output was not published, but these created parent directories remain as recorded external effects: {:?}",
                            self.created_parents
                        ))
                    };
                    Err(Box::new(PublicationFailure {
                        error,
                        published: false,
                        recovery_directory: None,
                    }))
                }
            }
        }
    }
}
impl Drop for PublicationStage {
    fn drop(&mut self) {
        if self.issued
            && !self.finished
            && let Some(directory) = self.directory.take()
        {
            let _ = directory.keep();
        }
    }
}

impl Session {
    /// Stop is serialized only with this owned-memory claim. The job registry
    /// record/journal and all filesystem work happen after permit release.
    pub(crate) fn issue_publication(
        &mut self,
        operation: &str,
        stage: &mut PublicationStage,
        handle: &mut JobHandle,
    ) -> Result<(), SessionError> {
        if handle.cancel_requested() {
            return Err(SessionError::Cancelled);
        }
        if let Some(control) = self.active_agent_run() {
            self.check_agent_scope_for_control(&control, operation)
                .map_err(|outcome| SessionError::Other(outcome.to_json()))?;
            self.claim_agent_external_effect(&control, operation, |_| {
                stage.mark_issued();
                handle.mark_external_issued();
            })
            .map_err(|_| SessionError::Cancelled)?;
        } else {
            self.claim_manual_external_effect(|| {
                stage.mark_issued();
                handle.mark_external_issued();
            })?;
        }
        handle.record_external_issued(stage.outputs(), Some(stage.recovery_directory()));
        Ok(())
    }
}

impl Session {
    pub(crate) fn run_inline_staged<T>(
        &mut self,
        spec: crate::JobSpec,
        prepare: impl FnOnce(&mut Self) -> Result<(PublicationStage, T), SessionError>,
        result_value: impl FnOnce(&T) -> serde_json::Value,
        completed: impl FnOnce(&mut Self, &T),
    ) -> Result<crate::Started<T>, SessionError> {
        let operation = spec.operation_id.unwrap_or("external.file.publish");
        let mut handle = match self.register_job(spec.run_inline())? {
            crate::JobTicket::Existing(record) => return Ok(crate::Started::Existing(record)),
            crate::JobTicket::New(handle) => handle,
        };
        handle.start()?;
        handle.progress("prepare-private-output", 0, None);
        let prepared = prepare(self);
        let (mut stage, value) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                return handle
                    .finish::<T>(Err(error), Vec::new(), None)
                    .map(crate::Started::New);
            }
        };
        if let Err(error) = self.issue_publication(operation, &mut stage, &mut handle) {
            return handle
                .finish::<T>(Err(error), Vec::new(), None)
                .map(crate::Started::New);
        }
        match stage.publish() {
            Ok(()) => {
                // Publication already won. Reconcile its actual metadata even
                // when Stop arrived during the issued I/O; future work is denied.
                completed(self, &value);
                let result = result_value(&value);
                handle
                    .finish(Ok(value), stage.outputs(), Some(result))
                    .map(crate::Started::New)
            }
            Err(failure) if failure.published => {
                let message = format!(
                    "Job {} has an unknown external effect after publication: {}; inspect its outputs and retained recovery before retrying with a new key",
                    handle.id().as_str(),
                    failure.error
                );
                handle.finish_unknown(message.clone(), stage.outputs(), failure.recovery_directory);
                Err(SessionError::Other(message))
            }
            Err(failure) => handle
                .finish::<T>(Err(failure.error), stage.outputs(), None)
                .map(crate::Started::New),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{JobRequest, JobSpec, JobState, JobTicket, Started};
    use serde_json::json;
    fn key(key: &str) -> JobRequest {
        JobRequest {
            idempotency_key: Some(key.into()),
            label: None,
        }
    }
    fn stage(path: &Path) -> PublicationStage {
        let stage = PublicationStage::new(path).unwrap();
        fs::write(stage.candidate(), b"new generation").unwrap();
        stage
    }
    #[test]
    fn stop_before_claim_publishes_nothing_and_cleans_private_output() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("new-parent/output.bin");
        let mut session = Session::new("Stopped stage");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let error = session
            .run_inline_staged(
                JobSpec::export("document.package.save", key("before")),
                |_| {
                    let staged = stage(&output);
                    control.stop();
                    Ok((staged, ()))
                },
                |_| json!(null),
                |_, _| {},
            )
            .err()
            .expect("expected failure");
        assert!(matches!(error, SessionError::Cancelled));
        assert!(!output.exists());
        assert!(!output.parent().unwrap().exists());
        assert_eq!(
            fs::read_dir(directory.path()).unwrap().count(),
            0,
            "prepared stage drops before issuing"
        );
        assert_eq!(
            session.existing_job(&key("before")).unwrap().state,
            JobState::Cancelled
        );
    }
    #[test]
    fn stop_after_issue_retains_actual_output_and_denies_later_claims() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output.bin");
        fs::write(&output, b"old generation").unwrap();
        let mut session = Session::new("Issued stage");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let JobTicket::New(mut handle) = session
            .register_job(JobSpec::export("document.package.save", key("after")).run_inline())
            .unwrap()
        else {
            panic!()
        };
        handle.start().unwrap();
        let mut staged = stage(&output);
        session
            .issue_publication("document.package.save", &mut staged, &mut handle)
            .unwrap();
        control.stop();
        staged
            .publish()
            .unwrap_or_else(|failure| panic!("{}", failure.error));
        handle
            .finish(
                Ok(()),
                staged.outputs(),
                Some(json!({"actual":"published"})),
            )
            .unwrap();
        drop(staged);
        assert_eq!(fs::read(&output).unwrap(), b"new generation");
        let record = session.existing_job(&key("after")).unwrap();
        assert_eq!(record.state, JobState::Completed);
        assert!(record.outputs[0].published);
        let later = directory.path().join("later.bin");
        assert!(matches!(
            session.run_inline_staged(
                JobSpec::export("document.package.save", key("later")),
                |_| Ok((stage(&later), ())),
                |_| json!(null),
                |_, _| {}
            ),
            Err(SessionError::Cancelled
                | SessionError::Command(carto_core::command::CommandError::Cancelled))
        ));
        assert!(!later.exists());
    }
    #[test]
    fn issued_unverified_drop_is_unknown_even_after_cancel_and_retry_does_no_io() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output.bin");
        let mut session = Session::new("Unknown stage");
        let request = key("unknown");
        let JobTicket::New(mut handle) = session
            .register_job(JobSpec::export("document.package.save", request.clone()).run_inline())
            .unwrap()
        else {
            panic!()
        };
        handle.start().unwrap();
        let mut staged = stage(&output);
        let recovery = staged.recovery_directory();
        session
            .issue_publication("document.package.save", &mut staged, &mut handle)
            .unwrap();
        session.jobs.cancel(handle.id().as_str()).unwrap();
        drop(staged);
        drop(handle);
        assert!(recovery.exists());
        assert!(!output.exists());
        let record = session.existing_job(&request).unwrap();
        assert_eq!(record.state, JobState::UnknownEffect);
        assert!(record.cancel_requested);
        assert_eq!(
            record.recovery_directory.as_deref(),
            Some(recovery.as_path())
        );
        assert!(
            matches!(session.run_inline_staged(JobSpec::export("document.package.save",request),|_|panic!("retry must inspect existing unknown job before reading/preparing"),|_:&()|json!(null),|_,_|{}).unwrap(),Started::Existing(record) if record.state==JobState::UnknownEffect)
        );
        fs::remove_dir_all(recovery).unwrap();
    }
    #[test]
    fn failure_after_atomic_publish_retains_recovery_and_reports_published_output() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output.bin");
        fs::write(&output, b"old generation").unwrap();
        let mut session = Session::new("Uncertain durability");
        let error = session
            .run_inline_staged(
                JobSpec::export("document.package.save", key("sync")),
                |_| {
                    let mut staged = stage(&output);
                    staged.fail_sync = true;
                    Ok((staged, ()))
                },
                |_| json!(null),
                |_, _| {},
            )
            .err()
            .expect("expected failure");
        assert!(error.to_string().contains("unknown external effect"));
        assert_eq!(fs::read(&output).unwrap(), b"new generation");
        let record = session.existing_job(&key("sync")).unwrap();
        assert_eq!(record.state, JobState::UnknownEffect);
        assert!(record.outputs[0].published);
        let recovery = record.recovery_directory.unwrap();
        assert_eq!(
            fs::read(recovery.join("output.bin")).unwrap(),
            b"old generation"
        );
        fs::remove_dir_all(recovery).unwrap();
    }
    fn package_stage(path: &Path) -> PublicationStage {
        let stage = PublicationStage::new(path).unwrap();
        fs::create_dir(stage.candidate()).unwrap();
        fs::write(stage.candidate().join("project.json"), b"new").unwrap();
        stage
    }
    #[test]
    fn new_only_publication_preserves_a_target_created_after_the_last_absence_check() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("final.bcarto");
        let mut stage = PublicationStage::new_absent(&output).unwrap();
        fs::create_dir(stage.candidate()).unwrap();
        fs::write(stage.candidate().join("project.json"), b"ours").unwrap();
        stage.before_rename = Some(Box::new(|destination| {
            fs::create_dir(destination).unwrap();
            fs::write(destination.join("project.json"), b"new owner").unwrap();
        }));
        stage.mark_issued();
        let failure = stage.publish().unwrap_err();
        assert!(!failure.published);
        assert_eq!(fs::read(output.join("project.json")).unwrap(), b"new owner");
        assert!(PublicationStage::new_absent(&output).is_err());
    }

    #[test]
    fn nested_same_length_package_edit_changes_the_preparation_fingerprint() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("map.bcarto");
        fs::create_dir_all(output.join("assets")).unwrap();
        fs::write(output.join("project.json"), b"old").unwrap();
        fs::write(output.join("assets/symbol.svg"), b"AAA").unwrap();
        let stage = package_stage(&output);
        let root = fs::metadata(&output).unwrap().modified().unwrap();
        fs::write(output.join("assets/symbol.svg"), b"BBB").unwrap();
        assert_eq!(fs::metadata(&output).unwrap().modified().unwrap(), root);
        assert!(stage.verify_basis().is_err());
        assert_eq!(fs::read(output.join("assets/symbol.svg")).unwrap(), b"BBB");
    }
    #[test]
    fn exchange_race_retains_displaced_same_length_nested_user_edit_as_unknown() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("map.bcarto");
        fs::create_dir_all(output.join("assets")).unwrap();
        fs::write(output.join("project.json"), b"old").unwrap();
        fs::write(output.join("assets/symbol.svg"), b"AAA").unwrap();
        let root = fs::metadata(&output).unwrap().modified().unwrap();
        let mut session = Session::new("Exchange race");
        let result = session.run_inline_staged(
            JobSpec::export("document.package.save", key("nested-race")),
            |_| {
                let mut stage = package_stage(&output);
                stage.before_rename = Some(Box::new(move |target| {
                    fs::write(target.join("assets/symbol.svg"), b"BBB").unwrap();
                    assert_eq!(fs::metadata(target).unwrap().modified().unwrap(), root);
                }));
                Ok((stage, ()))
            },
            |_| json!(null),
            |_, _| {},
        );
        assert!(
            result
                .err()
                .unwrap()
                .to_string()
                .contains("unknown external effect")
        );
        let record = session.existing_job(&key("nested-race")).unwrap();
        assert_eq!(record.state, JobState::UnknownEffect);
        assert!(record.outputs[0].published);
        let recovery = record.recovery_directory.unwrap();
        assert_eq!(
            fs::read(recovery.join("map.bcarto/assets/symbol.svg")).unwrap(),
            b"BBB"
        );
        assert_eq!(fs::read(output.join("project.json")).unwrap(), b"new");
        fs::remove_dir_all(recovery).unwrap();
    }
    #[test]
    fn failed_rename_records_created_public_parent_directories_as_partial_effects() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("new/nested/output.bin");
        let mut session = Session::new("Created parents");
        let result = session.run_inline_staged(
            JobSpec::export("document.package.save", key("parents")),
            |_| {
                let mut staged = stage(&output);
                staged.fail_rename = true;
                Ok((staged, ()))
            },
            |_| json!(null),
            |_, _| {},
        );
        assert!(
            result
                .err()
                .unwrap()
                .to_string()
                .contains("created parent directories remain")
        );
        assert!(!output.exists());
        assert!(output.parent().unwrap().is_dir());
        let record = session.existing_job(&key("parents")).unwrap();
        assert_eq!(record.state, JobState::Failed);
        assert!(!record.outputs[0].published);
        assert_eq!(
            record
                .outputs
                .iter()
                .filter(|output| output.published)
                .count(),
            2
        );
        assert!(
            record
                .outputs
                .iter()
                .filter(|output| output.published)
                .all(|output| output.path.is_dir())
        );
        assert!(matches!(
            session
                .run_inline_staged(
                    JobSpec::export("document.package.save", key("parents")),
                    |_| panic!("same-key partial failure must not publish again"),
                    |_: &()| json!(null),
                    |_, _| {}
                )
                .unwrap(),
            Started::Existing(_)
        ));
    }

    #[test]
    fn destination_changed_after_preparation_is_never_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output.bin");
        let mut staged = stage(&output);
        fs::write(&output, b"user output").unwrap();
        staged.mark_issued();
        let failure = staged.publish().err().unwrap();
        assert!(!failure.published);
        assert!(failure.recovery_directory.is_none());
        assert_eq!(fs::read(output).unwrap(), b"user output");
    }
    #[cfg(unix)]
    #[test]
    fn directory_descriptor_rename_never_follows_alias_changed_after_final_check() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let alias = directory.path().join("selected");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        symlink(&first, &alias).unwrap();
        let source = PinnedDirectory::open(directory.path()).unwrap();
        let target = PinnedDirectory::open(&alias).unwrap();
        let candidate = directory.path().join("private.bin");
        fs::write(&candidate, b"prepared bytes").unwrap();
        rename_pinned_with(
            &candidate,
            &source,
            &alias.join("output.bin"),
            &target,
            false,
            || {
                fs::remove_file(&alias).unwrap();
                symlink(&second, &alias).unwrap();
            },
        )
        .unwrap();
        assert!(target.verify().is_err());
        assert_eq!(
            fs::read(first.join("output.bin")).unwrap(),
            b"prepared bytes"
        );
        assert!(!second.join("output.bin").exists());
    }
    #[cfg(unix)]
    #[test]
    fn parent_alias_replacement_never_redirects_absent_output_publication() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let alias = directory.path().join("selected");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        symlink(&first, &alias).unwrap();
        let output = alias.join("output.bin");
        let mut staged = stage(&output);
        fs::remove_file(&alias).unwrap();
        symlink(&second, &alias).unwrap();
        staged.mark_issued();
        let failure = staged.publish().err().unwrap();
        assert!(!failure.published);
        assert!(!first.join("output.bin").exists());
        assert!(!second.join("output.bin").exists());
        // A deterministic alias change immediately before final rename cannot
        // make the final directory-FD publication follow the substituted alias.
        fs::remove_file(&alias).unwrap();
        symlink(&first, &alias).unwrap();
        let mut staged = stage(&output);
        let replacement = second.clone();
        staged.before_rename = Some(Box::new(move |target| {
            let parent = target.parent().unwrap();
            fs::remove_file(parent).unwrap();
            symlink(replacement, parent).unwrap();
        }));
        staged.mark_issued();
        assert!(!staged.publish().err().unwrap().published);
        assert!(!first.join("output.bin").exists());
        assert!(!second.join("output.bin").exists());
    }
}

/// Private immutable ownership carried by off-lock export workers. Replacement
/// invalidates the run control; final issue never needs the Engine lock. Neither
/// the control nor its registry can be supplied by model JSON.
#[derive(Debug, Clone)]
pub(crate) struct AgentExportBinding {
    control: crate::AgentRunControl,
    registry: std::sync::Arc<crate::JobRegistry>,
}
impl Session {
    pub(crate) fn agent_export_binding(&self) -> Option<AgentExportBinding> {
        self.active_agent_run().map(|control| AgentExportBinding {
            control,
            registry: self.jobs.clone(),
        })
    }
}
impl AgentExportBinding {
    pub(crate) fn stopped(&self) -> bool {
        self.control.is_stopped()
    }
    pub(crate) fn validate_registry(
        &self,
        registry: &crate::JobRegistry,
    ) -> Result<(), SessionError> {
        if self.stopped() {
            return Err(SessionError::Cancelled);
        }
        if !self.registry.same_registry(registry) {
            return Err(SessionError::Other(
                "Export target session was replaced".into(),
            ));
        }
        Ok(())
    }
    pub(crate) fn validate_handle(&self, handle: &JobHandle) -> Result<(), SessionError> {
        if !handle.belongs_to(&self.registry) || !handle.owned_by_agent(&self.control) {
            return Err(SessionError::Other(
                "Export job belongs to another session registry".into(),
            ));
        }
        Ok(())
    }
    pub(crate) fn register(
        &self,
        jobs: &crate::JobRegistry,
        spec: JobSpec,
    ) -> Result<JobTicket, SessionError> {
        self.validate_registry(jobs)?;
        self.registry.register_for_agent(spec, &self.control)
    }
}
pub(crate) fn issue_export(
    binding: Option<&AgentExportBinding>,
    handle: Option<&JobHandle>,
    outputs: Vec<JobOutput>,
    recovery: PathBuf,
    issued: &mut bool,
) -> std::io::Result<()> {
    // Prepare all evidence allocation before taking the tiny publication gate.
    let control = binding.map(|binding| binding.control.commit());
    let mut permit = control
        .as_ref()
        .map(carto_core::command::CommitControl::admit)
        .transpose()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::Interrupted, error.to_string()))?;
    *issued = true;
    if let Some(handle) = handle {
        handle.mark_external_issued();
        if let Some(permit) = &mut permit {
            permit.published();
        }
        drop(permit);
        handle.record_external_issued(outputs, Some(recovery));
    } else {
        if let Some(permit) = &mut permit {
            permit.published();
        }
    }
    Ok(())
}

pub(crate) fn export_publication_result(
    publication: &crate::map_export::ExportPublication,
    binding: Option<&AgentExportBinding>,
    handle: Option<&JobHandle>,
) -> Result<(), SessionError> {
    use crate::map_export::ExportCommitState;
    match publication.state {
        ExportCommitState::Committed => Ok(()),
        ExportCommitState::Uncommitted
            if binding.is_some_and(AgentExportBinding::stopped)
                || handle.is_some_and(JobHandle::cancel_requested) =>
        {
            Err(SessionError::Cancelled)
        }
        ExportCommitState::Uncommitted => Err(SessionError::Other(
            publication
                .diagnostic
                .clone()
                .unwrap_or_else(|| "Export was not published".into()),
        )),
        ExportCommitState::RecoveryRequired => Err(SessionError::Other(format!(
            "Unknown external export effect: {}; retained recovery at {:?}. Inspect outputs before using a new key",
            publication
                .diagnostic
                .as_deref()
                .unwrap_or("rollback failed"),
            publication.recovery_directory
        ))),
    }
}
pub(crate) fn finish_legacy_export<T>(
    handle: JobHandle,
    result: Result<T, SessionError>,
    publication: Option<crate::map_export::ExportPublication>,
) -> Result<T, SessionError> {
    if let Some(publication) = publication {
        let outputs = crate::jobs::published(&publication.files);
        if publication.state == crate::map_export::ExportCommitState::RecoveryRequired {
            handle.finish_unknown(
                publication
                    .diagnostic
                    .unwrap_or_else(|| "Export recovery required".into()),
                outputs,
                publication.recovery_directory,
            );
            result
        } else {
            handle.finish(result, outputs, None)
        }
    } else {
        handle.finish(result, Vec::new(), None)
    }
}
