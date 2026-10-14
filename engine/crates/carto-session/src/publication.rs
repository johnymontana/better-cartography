//! Owned staging and issued filesystem checkpoints (#579).
//! A prepared output is private. Claim only its in-memory `issued` bit under a
//! run permit, then journal and perform I/O outside that permit. Once issued,
//! Stop cannot promise that the external write was undone.
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{JobHandle, JobOutput, Session, SessionError};

#[derive(Debug, PartialEq, Eq)]
struct DestinationBasis {
    length: u64,
    modified: Option<SystemTime>,
    directory: bool,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}
fn basis(path: &Path) -> Result<Option<DestinationBasis>, SessionError> {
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
        #[cfg(unix)]
        device: metadata.dev(),
        #[cfg(unix)]
        inode: metadata.ino(),
    }))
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
pub(crate) struct PublicationStage {
    destination: PathBuf,
    directory: Option<tempfile::TempDir>,
    candidate: PathBuf,
    basis: Option<DestinationBasis>,
    issued: bool,
    published: bool,
    finished: bool,
    #[cfg(test)]
    fail_sync: bool,
}
pub(crate) struct PublicationFailure {
    pub error: SessionError,
    pub published: bool,
    pub recovery_directory: Option<PathBuf>,
}
impl PublicationStage {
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
        let directory = tempfile::Builder::new()
            .prefix(".carto-effect-")
            .tempdir_in(existing)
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
            issued: false,
            published: false,
            finished: false,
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
        vec![JobOutput {
            path: self.destination.clone(),
            published: self.published,
        }]
    }
    pub(crate) fn verify_basis(&self) -> Result<(), SessionError> {
        if basis(&self.destination)? != self.basis {
            return Err(SessionError::Other("Output destination changed during preparation; inspect it before starting a new operation".into()));
        }
        Ok(())
    }
    pub(crate) fn publish(&mut self) -> Result<(), PublicationFailure> {
        if !self.issued {
            return Err(PublicationFailure {
                error: SessionError::Other("External publication was not admitted".into()),
                published: false,
                recovery_directory: None,
            });
        }
        let result = (|| {
            self.verify_basis()?;
            let parent = self.destination.parent().expect("absolute output parent");
            fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
            if self.basis.is_some() {
                crate::package_io::exchange(&self.candidate, &self.destination)?;
            } else {
                publish_new(&self.candidate, &self.destination)?;
            }
            self.published = true;
            #[cfg(test)]
            if self.fail_sync {
                return Err(io(
                    parent,
                    std::io::Error::other("injected parent sync failure"),
                ));
            }
            fs::File::open(parent)
                .and_then(|f| f.sync_all())
                .map_err(|e| io(parent, e))?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.finished = true;
                Ok(())
            }
            Err(error) => {
                if self.published {
                    let recovery = self.directory.take().map(tempfile::TempDir::keep);
                    self.finished = true;
                    Err(PublicationFailure {
                        error,
                        published: true,
                        recovery_directory: recovery,
                    })
                } else {
                    // No rename/exchange succeeded. Owned private output is
                    // safe to remove; actual failure is not a clean Stop.
                    self.finished = true;
                    Err(PublicationFailure {
                        error,
                        published: false,
                        recovery_directory: None,
                    })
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
fn publish_new(candidate: &Path, destination: &Path) -> Result<(), SessionError> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let a = std::ffi::CString::new(candidate.as_os_str().as_bytes())
            .map_err(|_| SessionError::Other("Invalid candidate path".into()))?;
        let b = std::ffi::CString::new(destination.as_os_str().as_bytes())
            .map_err(|_| SessionError::Other("Invalid destination path".into()))?;
        // Never overwrite a destination that appeared after preparation.
        if unsafe {
            libc::renameatx_np(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_EXCL,
            )
        } != 0
        {
            return Err(io(destination, std::io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        if destination.exists() {
            return Err(SessionError::Other(
                "Output destination appeared during preparation".into(),
            ));
        }
        fs::rename(candidate, destination).map_err(|e| io(destination, e))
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
            self.claim_agent_external_effect(&control, operation, |_| {
                stage.mark_issued();
                handle.mark_external_issued();
            })
            .map_err(|_| SessionError::Cancelled)?;
        } else {
            stage.mark_issued();
            handle.mark_external_issued();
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
                .finish::<T>(Err(failure.error), Vec::new(), None)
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
            Err(SessionError::Cancelled)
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
    pub(crate) fn attach(&self, handle: &JobHandle) -> Result<(), SessionError> {
        if !handle.belongs_to(&self.registry) {
            return Err(SessionError::Other(
                "Export job belongs to another session registry".into(),
            ));
        }
        self.control.attach_new_job(&self.registry, handle)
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
