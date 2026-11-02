//! One privately owned database for a join transaction/change-set (#579).
//! Commands/snapshots bind to a staged link which redirects to the session's
//! existing shared DataLink only when database+History publication wins.
use crate::{Session, SessionError, data_commands::DataLink};
use carto_core::command::{Command, CommandError};
use carto_data::Database;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(crate) fn preparation_failure(
    error: SessionError,
    directory: &std::path::Path,
) -> SessionError {
    if directory.exists() {
        SessionError::PrivatePreparation {
            message: error.to_string(),
            recovery_directory: directory.to_path_buf(),
        }
    } else {
        error
    }
}

pub(crate) struct PreparedDataPublication {
    pub(crate) database: Database,
    pub(crate) link: DataLink,
    linked: Database,
    published: Arc<AtomicBool>,
    pub(crate) directory_path: std::path::PathBuf,
}
impl PreparedDataPublication {
    pub(crate) fn stage(
        actual: DataLink,
        copy: impl FnOnce(&std::path::Path) -> Result<Database, SessionError>,
    ) -> Result<Self, SessionError> {
        let directory = Arc::new(
            tempfile::Builder::new()
                .prefix("carto-data-stage-")
                .tempdir()
                .map_err(|e| SessionError::Other(format!("Preparing private data: {e}")))?,
        );
        let directory_path = directory.path().to_path_buf();
        let path = directory.path().join("candidate.duckdb");
        let recovery = directory_path.clone();
        let result = (|| {
            let mut database = copy(&path)?;
            database.retain_directory(directory);
            let linked = database.try_clone()?;
            let (link, published) = DataLink::staged(database.try_clone()?, actual);
            Ok(PreparedDataPublication {
                database,
                link,
                linked,
                published,
                directory_path,
            })
        })();
        result.map_err(|error| preparation_failure(error, &recovery))
    }
}

impl Session {
    pub(crate) fn prepare_data_publication(&self) -> Result<PreparedDataPublication, SessionError> {
        let live = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        PreparedDataPublication::stage(self.data.clone(), |path| {
            live.copy_to_file(path)?;
            Ok(Database::open(path)?)
        })
    }
    /// Private preparers capture this link; the externally visible live DB and
    /// DataLink do not change. No History transaction spans this preparation.
    pub(crate) fn with_preparing_data<T>(
        &mut self,
        link: DataLink,
        prepare: impl FnOnce(&mut Self) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        struct Restore<'a> {
            session: &'a mut Session,
            previous: Option<DataLink>,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.session.preparing_data_link = self.previous.take();
            }
        }
        let previous = self.preparing_data_link.replace(link);
        let guard = Restore {
            session: self,
            previous,
        };
        prepare(&mut *guard.session)
    }
    pub(crate) fn commit_prepared_data(
        &mut self,
        prepared: PreparedDataPublication,
        label: String,
        operation_id: Option<String>,
        commands: Vec<Box<dyn Command>>,
    ) -> Result<(), SessionError> {
        self.commit_prepared_data_with_gate(prepared, label, operation_id, commands, None)
    }
    pub(crate) fn commit_prepared_data_with_gate(
        &mut self,
        prepared: PreparedDataPublication,
        label: String,
        operation_id: Option<String>,
        commands: Vec<Box<dyn Command>>,
        job: Option<&carto_core::command::CommitControl>,
    ) -> Result<(), SessionError> {
        let PreparedDataPublication {
            database,
            link,
            linked,
            published,
            directory_path,
        } = prepared;
        // Commands perform SQL through the sealed candidate link, so holding
        // the main slot here cannot block their apply/revert. No slot acquisition
        // or connection creation happens under final cancellation admission.
        let mut main = self.data.publication_slot();
        let slot = &mut self.db;
        let revision = &mut self.data_revision;
        let result = self.history.transaction_for_with_job_publication(
            &mut self.project,
            label,
            operation_id,
            job,
            |history, project| {
                for command in commands {
                    history.execute(project, command)?;
                }
                Ok::<_, CommandError>(())
            },
            || {
                let old_database = slot.replace(database);
                let old_link = main.replace(linked);
                *revision = revision.wrapping_add(1);
                published.store(true, Ordering::Release);
                drop(main);
                (old_database, old_link)
            },
        );
        match result {
            Ok(((), displaced)) => {
                drop(displaced);
                // All commands now select the actual shared link. Drop the
                // private unused clone only after admission/redo cleanup ended.
                drop(link.release_staging_connection());
                self.terrain_model_changed();
                self.scene.invalidate();
                Ok(())
            }
            Err(error) => {
                // Project compensation/integrity evidence is History's actual
                // result; its candidate connection is still owned by any retained
                // snapshots. Never publish uncommitted candidate tables.
                self.terrain_model_changed();
                self.scene.invalidate();
                if link.uniquely_owned_staging() {
                    drop(link.release_staging_connection());
                    if directory_path.exists() {
                        return Err(SessionError::PrivatePreparation {
                            message: error.to_string(),
                            recovery_directory: directory_path,
                        });
                    }
                }
                Err(error.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changeset::{ChangeSetOutcome, ChangeSetSpec, ChangeStep};
    use serde_json::json;
    fn fixture() -> (Session, tempfile::TempDir, String, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let point = directory.path().join("points.geojson");
        let join = directory.path().join("names.csv");
        std::fs::write(&point,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"key":1,"name":"first"},"geometry":{"type":"Point","coordinates":[0,0]}},{"type":"Feature","properties":{"key":2,"name":null},"geometry":{"type":"Point","coordinates":[1,0]}},{"type":"Feature","properties":{"key":3,"name":"third"},"geometry":{"type":"Point","coordinates":[2,0]}}]}"#).unwrap();
        std::fs::write(&join, "key,value\n1,a\n2,b\n3,c\n").unwrap();
        let mut session = Session::new("Join candidate");
        let layer = session.import_vector(&point, None).unwrap().id;
        (session, directory, layer, join)
    }
    fn values(session: &Session) -> Vec<String> {
        session
            .database()
            .unwrap()
            .query_json("SELECT rowid AS fid,name FROM points ORDER BY rowid")
            .unwrap()
    }
    fn join_count(session: &Session) -> usize {
        session
            .database()
            .unwrap()
            .list_tables()
            .unwrap()
            .iter()
            .filter(|t| t.name.starts_with(carto_data::join::JOIN_SNAPSHOT_PREFIX))
            .count()
    }
    #[derive(Debug)]
    struct Stop(crate::AgentRunControl);
    impl Command for Stop {
        fn label(&self) -> String {
            "Stop interposer".into()
        }
        fn apply(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
            self.0.stop();
            Ok(())
        }
        fn revert(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
            Ok(())
        }
    }
    #[test]
    fn stopped_join_candidate_leaves_no_live_snapshot_or_columns() {
        let (mut session, _directory, layer, path) = fixture();
        let before = session.project_json().unwrap();
        let columns = session.describe_layer(&layer).unwrap().columns;
        let database = session.database().unwrap().id();
        session.take_change_events();
        let prepared = session.prepare_data_publication().unwrap();
        let command = session
            .with_preparing_data(prepared.link.clone(), |s| {
                s.prepare_join_table(&layer, &path, "key", "key", None, None)
            })
            .unwrap()
            .unwrap();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.history.set_commit_control(Some(control.commit()));
        assert!(
            session
                .commit_prepared_data(
                    prepared,
                    "Join with Stop".into(),
                    None,
                    vec![command, Box::new(Stop(control))]
                )
                .is_err()
        );
        session.history.set_commit_control(None);
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.database().unwrap().id(), database);
        assert_eq!(session.describe_layer(&layer).unwrap().columns, columns);
        assert_eq!(join_count(&session), 0);
        assert!(session.take_change_events().is_empty());
    }
    #[test]
    fn mixed_join_and_column_change_set_preserves_snapshots_across_later_swaps() {
        let (mut session, directory, layer, path) = fixture();
        let before = values(&session);
        let old = session.database().unwrap().id();
        let spec = ChangeSetSpec {
            operation_id: "joined-column".into(),
            label: "Join and edit column".into(),
            expected_revision: Some(session.revision()),
            reads: Vec::new(),
            steps: vec![
                ChangeStep {
                    operation: "data.join.apply".into(),
                    arguments: json!({"layer_id":layer,"path":path,"key":"key","other_key":"key"}),
                },
                ChangeStep {
                    operation: "data.column.set".into(),
                    arguments: json!({"layer_id":layer,"name":"name","expression":"'changed'"}),
                },
            ],
        };
        session.begin_change_set(spec).unwrap();
        assert!(matches!(
            session.commit_change_set("joined-column").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_ne!(session.database().unwrap().id(), old);
        let changed = values(&session);
        assert_ne!(changed, before);
        assert_eq!(join_count(&session), 1);
        let extra = directory.path().join("extra.geojson");
        std::fs::copy(directory.path().join("points.geojson"), &extra).unwrap();
        session.import_vector(&extra, None).unwrap();
        session.undo().unwrap();
        session.undo().unwrap();
        assert_eq!(values(&session), before);
        std::fs::remove_file(path).unwrap();
        session.redo().unwrap();
        assert_eq!(
            values(&session),
            changed,
            "Redo uses the original retained source, not a moved file"
        );
        session.redo().unwrap();
        assert!(matches!(
            session.revert_change_set("joined-column").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(values(&session), before);
        session.undo().unwrap();
        assert_eq!(values(&session), changed);
        session.redo().unwrap();
        assert_eq!(values(&session), before);
    }
    #[test]
    fn keyed_join_replay_never_reads_the_source_again() {
        let (mut session, _directory, layer, path) = fixture();
        let request = crate::JobRequest {
            idempotency_key: Some("join-once".into()),
            label: None,
        };
        session
            .join_table_job(&layer, &path, "key", "key", None, None, request.clone())
            .unwrap()
            .into_new()
            .unwrap();
        let revision = session.revision();
        std::fs::remove_file(&path).unwrap();
        assert!(
            matches!(session.join_table_job(&layer,&path,"key","key",None,None,request).unwrap(),crate::Started::Existing(record) if record.state==crate::JobState::Completed)
        );
        assert_eq!(session.revision(), revision);
        assert_eq!(join_count(&session), 1);
    }
    /// Deterministically cancel after the real join SQL executed on the private candidate.
    /// History must compensate it instead of adopting the database or creating an Undo entry.
    #[test]
    fn reviewed_join_honors_worker_stop_at_final_history_publication() {
        #[derive(Debug)]
        struct Stop(carto_terrain::TerrainReadControl);
        impl Command for Stop {
            fn label(&self) -> String {
                "Stop after applying the private join".into()
            }
            fn apply(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
                self.0.cancel();
                Ok(())
            }
            fn revert(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
                Ok(())
            }
        }
        let (mut session, _dir, layer, path) = fixture();
        let before = session.project_json().unwrap();
        let revision = session.revision();
        let db = session.database().unwrap().id();
        let columns = session.describe_layer(&layer).unwrap().columns;
        let control = carto_terrain::TerrainReadControl::new(64 << 20).unwrap();
        let lease = session
            .capture_result_lease(vec![layer.parse().unwrap()], control.clone())
            .unwrap();
        let stage = session.prepare_data_publication().unwrap();
        let join = session
            .with_preparing_data(stage.link.clone(), |s| {
                s.prepare_join_table(&layer, &path, "key", "key", None, None)
            })
            .unwrap()
            .unwrap();
        assert!(
            session
                .commit_prepared_data_with_gate(
                    stage,
                    "Join and stop".into(),
                    None,
                    vec![join, Box::new(Stop(control))],
                    Some(lease.publication_gate())
                )
                .is_err()
        );
        assert_eq!(session.revision(), revision);
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.database().unwrap().id(), db);
        assert_eq!(session.describe_layer(&layer).unwrap().columns, columns);
    }
    #[derive(Debug)]
    struct BrokenRevert;
    impl Command for BrokenRevert {
        fn label(&self) -> String {
            "Broken revert".into()
        }
        fn apply(&mut self, project: &mut carto_core::Project) -> Result<(), CommandError> {
            project.name = "Actual integrity change".into();
            Ok(())
        }
        fn revert(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
            Err(CommandError::Other("injected failed compensation".into()))
        }
    }
    #[derive(Debug)]
    struct FailedApply;
    impl Command for FailedApply {
        fn label(&self) -> String {
            "Failed apply".into()
        }
        fn apply(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
            Err(CommandError::Other("injected failure".into()))
        }
        fn revert(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
            Ok(())
        }
    }
    #[test]
    fn failed_compensation_releases_publication_slot_before_old_data_redo_drop() {
        let (mut session, _directory, layer, _path) = fixture();
        session.set_column(&layer, "name", "'redo'").unwrap();
        session.undo().unwrap();
        assert!(session.can_redo());
        let old = session.database().unwrap().id();
        let revision = session.revision();
        let prepared = session.prepare_data_publication().unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = session.commit_prepared_data(
                prepared,
                "Failed staged transaction".into(),
                None,
                vec![Box::new(BrokenRevert), Box::new(FailedApply)],
            );
            sent.send((session, result)).unwrap();
        });
        let (session, result) = received
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("redo destructor must not deadlock on unused publisher's DataLink slot");
        worker.join().unwrap();
        assert!(result.is_err());
        assert_eq!(session.database().unwrap().id(), old);
        assert_eq!(session.revision(), revision + 1);
        assert_eq!(session.project.name, "Actual integrity change");
        assert!(!session.can_redo());
    }
    #[cfg(unix)]
    #[test]
    fn private_candidate_cleanup_failure_retains_owned_recovery_and_actual_job_diagnostic() {
        use std::os::unix::fs::PermissionsExt;
        let (mut session, _directory, _, _) = fixture();
        let before = session.project_json().unwrap();
        let before_data = values(&session);
        let prepared = session.prepare_data_publication().unwrap();
        let recovery = prepared.directory_path.clone();
        std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o500)).unwrap();
        let error = session
            .commit_prepared_data(prepared, "No commands".into(), None, Vec::new())
            .unwrap_err();
        assert!(
            matches!(&error,SessionError::PrivatePreparation{recovery_directory,..} if recovery_directory==&recovery)
        );
        assert!(recovery.join("candidate.duckdb").exists());
        let request = crate::JobRequest {
            idempotency_key: Some("private-cleanup-failure".into()),
            label: None,
        };
        let crate::JobTicket::New(job) = session
            .register_job(crate::JobSpec::import("data.join.apply", request.clone()))
            .unwrap()
        else {
            panic!()
        };
        job.start().unwrap();
        let _: Result<(), _> = job.finish(Err(error), Vec::new(), None);
        let record = session.existing_job(&request).unwrap();
        assert_eq!(record.state, crate::JobState::Failed);
        assert_eq!(
            record.recovery_directory.as_deref(),
            Some(recovery.as_path())
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(values(&session), before_data);
        std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(recovery).unwrap();
    }
}
