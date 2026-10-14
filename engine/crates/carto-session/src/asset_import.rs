//! Owned asset state and keyed external file checkpoints (#579).
use crate::{JobRequest, JobSpec, JobTicket, Session, SessionError, Started};
use std::path::Path;

impl Session {
    pub fn import_asset_job(
        &mut self,
        path: &Path,
        request: JobRequest,
    ) -> Result<Started<String>, SessionError> {
        self.run_asset_import(request, || {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| SessionError::Other(format!("{} names no file", path.display())))?;
            let bytes = std::fs::read(path).map_err(|error| {
                SessionError::Other(format!("reading {}: {error}", path.display()))
            })?;
            Ok((name.to_owned(), bytes))
        })
    }
    pub(crate) fn add_asset_job(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
        request: JobRequest,
    ) -> Result<Started<String>, SessionError> {
        self.run_asset_import(request, || Ok((name.to_owned(), bytes)))
    }
    fn run_asset_import(
        &mut self,
        request: JobRequest,
        read: impl FnOnce() -> Result<(String, Vec<u8>), SessionError>,
    ) -> Result<Started<String>, SessionError> {
        let mut handle =
            match self.register_job(JobSpec::import("asset.file.import", request).run_inline())? {
                JobTicket::Existing(record) => return Ok(Started::Existing(record)),
                JobTicket::New(handle) => handle,
            };
        handle.start()?;
        handle.progress("prepare-private-asset", 0, None);
        let prepare = (|| {
            let (file_name, bytes) = read()?;
            let mut assets = self.assets.clone();
            let name = assets
                .add(&file_name, bytes)
                .map_err(|e| SessionError::Other(e.to_string()))?;
            let stage = if let Some(directory) = &self.package_dir {
                let stage = crate::publication::PublicationStage::new(
                    &directory.join(carto_core::package::ASSETS_DIR).join(&name),
                )?;
                let asset = assets.get(&name).expect("prepared asset");
                std::fs::write(stage.candidate(), &asset.bytes).map_err(|error| {
                    SessionError::Write {
                        path: stage.candidate().to_path_buf(),
                        error,
                    }
                })?;
                std::fs::File::open(stage.candidate())
                    .and_then(|f| f.sync_all())
                    .map_err(|error| SessionError::Write {
                        path: stage.candidate().to_path_buf(),
                        error,
                    })?;
                Some(stage)
            } else {
                None
            };
            Ok::<_, SessionError>((name, assets, stage))
        })();
        let (name, assets, stage) = match prepare {
            Ok(prepared) => prepared,
            Err(error) => {
                return handle
                    .finish::<String>(Err(error), Vec::new(), None)
                    .map(Started::New);
            }
        };
        let outputs = if let Some(mut stage) = stage {
            if let Err(error) = self.issue_publication("asset.file.import", &mut stage, &mut handle)
            {
                return handle
                    .finish::<String>(Err(error), Vec::new(), None)
                    .map(Started::New);
            }
            match stage.publish() {
                Ok(()) => {
                    // This reconciliation belongs to the already-issued file.
                    // Stop cannot make its real completion disappear.
                    self.assets = assets;
                    stage.outputs()
                }
                Err(failure) if failure.published => {
                    let message = format!(
                        "Job {} has an unknown issued asset write: {}; inspect outputs/recovery before retrying",
                        handle.id().as_str(),
                        failure.error
                    );
                    handle.finish_unknown(
                        message.clone(),
                        stage.outputs(),
                        failure.recovery_directory,
                    );
                    return Err(SessionError::Other(message));
                }
                Err(failure) => {
                    return handle
                        .finish::<String>(Err(failure.error), stage.outputs(), None)
                        .map(Started::New);
                }
            }
        } else {
            if handle.cancel_requested() {
                return handle
                    .finish::<String>(Err(SessionError::Cancelled), Vec::new(), None)
                    .map(Started::New);
            }
            // Unsaved documents publish their asset set only under admission;
            // no external file exists. Return displaced owner outside the permit.
            match self.publish_agent_state(|session| std::mem::replace(&mut session.assets, assets))
            {
                Ok(displaced) => drop(displaced),
                Err(error) => {
                    return handle
                        .finish::<String>(Err(error), Vec::new(), None)
                        .map(Started::New);
                }
            }
            Vec::new()
        };

        handle
            .finish(
                Ok(name.clone()),
                outputs,
                Some(serde_json::json!({"asset":name,"rollback_scope":"document-only"})),
            )
            .map(Started::New)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key() -> JobRequest {
        JobRequest {
            idempotency_key: Some("asset-once".into()),
            label: None,
        }
    }
    #[test]
    fn keyed_asset_replay_does_not_read_missing_input_or_make_a_duplicate() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("symbol.svg");
        std::fs::write(&source, b"<svg/>").unwrap();
        let mut session = Session::new("Asset once");
        assert!(
            matches!(session.import_asset_job(&source,key()).unwrap(),Started::New(name) if name=="symbol.svg")
        );
        std::fs::remove_file(source.clone()).unwrap();
        assert!(
            matches!(session.import_asset_job(&source,key()).unwrap(),Started::Existing(record) if record.state==crate::JobState::Completed)
        );
        assert_eq!(session.list_assets().len(), 1);
        assert_eq!(
            session.revision(),
            0,
            "assets are external inventory, not a model undo step"
        );
    }
    #[test]
    fn stop_after_asset_preparation_changes_neither_memory_nor_saved_package() {
        for saved in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let package = directory.path().join("map.bcarto");
            let mut session = Session::new("Asset Stop");
            if saved {
                session.save_package(&package).unwrap();
            }
            let control = session
                .begin_agent_run(&session.document_id().to_string())
                .unwrap();
            session.active_agent_control = Some(control.clone());
            assert!(matches!(
                session.run_asset_import(key(), || {
                    control.stop();
                    Ok(("symbol.svg".into(), b"<svg/>".to_vec()))
                }),
                Err(SessionError::Cancelled)
            ));
            assert!(session.list_assets().is_empty());
            assert!(!package.join("assets/symbol.svg").exists());
            assert_eq!(
                session.existing_job(&key()).unwrap().state,
                crate::JobState::Cancelled
            );
        }
    }
    #[test]
    fn stop_during_large_asset_preparation_acknowledges_without_publishing_the_owner() {
        let mut session = Session::new("Large prepared asset");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.active_agent_control = Some(control.clone());
        let (reached, waiting) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = session.run_asset_import(key(), || {
                let bytes = vec![7; 32 << 20];
                reached.send(()).unwrap();
                resume
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap();
                Ok(("large.svg".into(), bytes))
            });
            (session, result)
        });
        waiting
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert!(control.stop());
        assert!(control.is_stopped());
        release.send(()).unwrap();
        let (session, result) = worker.join().unwrap();
        assert!(matches!(result, Err(SessionError::Cancelled)));
        assert!(session.assets.is_empty());
        assert_eq!(
            session.existing_job(&key()).unwrap().state,
            crate::JobState::Cancelled
        );
    }
}
