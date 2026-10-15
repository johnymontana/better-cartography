//! Same-filesystem staging, with the main file as the explicit commit point.
//! Companion renames are rolled back on ordinary failure. Multiple names are
//! not crash-atomic; a failed rollback retains recovery files and says so.
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportCommitState {
    Uncommitted,
    Committed,
    RecoveryRequired,
}

#[derive(Debug)]
pub struct ExportPublication {
    pub state: ExportCommitState,
    pub files: Vec<PathBuf>,
    pub diagnostic: Option<String>,
    pub recovery_directory: Option<PathBuf>,
    // Retain artifact/path bookkeeping through native result conversion.
    pub(crate) _leases: Vec<TerrainMemoryReservation>,
}

// Unverified issued publication must not delete its recorded recovery files.
// The flag is set only by the bounded final claim; completion/known rollback
// clears the ownership obligation outside that permit.
struct StageDirectory {
    directory: Option<tempfile::TempDir>,
    issued: bool,
    finished: bool,
}
impl StageDirectory {
    fn path(&self) -> &Path {
        self.directory.as_ref().expect("owned export stage").path()
    }
    fn keep(mut self) -> PathBuf {
        self.finished = true;
        self.directory.take().expect("owned export stage").keep()
    }
}
impl Drop for StageDirectory {
    fn drop(&mut self) {
        if self.issued
            && !self.finished
            && let Some(directory) = self.directory.take()
        {
            let _ = directory.keep();
        }
    }
}

struct Artifact {
    staged: PathBuf,
    target: PathBuf,
    backup: Option<PathBuf>,
    installed: bool,
    observed: Option<crate::publication::DestinationBasis>,
    installed_basis: Option<crate::publication::DestinationBasis>,
}

pub(crate) struct StagedExport {
    directory: StageDirectory,
    parent: crate::publication::PinnedDirectory,
    artifacts: Vec<Artifact>,
    control: TerrainReadControl,
    leases: Vec<TerrainMemoryReservation>,
}

impl StagedExport {
    pub fn new(main: &Path, control: &TerrainReadControl) -> io::Result<Self> {
        if main.as_os_str().len() > 4096 {
            return Err(io::Error::other("export path exceeds 4096 bytes"));
        }
        let root_lease = control.reserve_bytes(32 * 1024).map_err(io::Error::other)?;
        let parent = main
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if main.file_name().is_none() {
            return Err(io::Error::other("export destination has no file name"));
        }
        let parent = crate::publication::PinnedDirectory::open(parent).map_err(io::Error::other)?;
        let directory = tempfile::Builder::new()
            .prefix(".carto-export-")
            .tempdir_in(parent.canonical())?;
        std::fs::create_dir(directory.path().join("payload"))?;
        std::fs::create_dir(directory.path().join("backup"))?;
        let staged = directory
            .path()
            .join("payload")
            .join(main.file_name().unwrap());
        Ok(Self {
            directory: StageDirectory {
                directory: Some(directory),
                issued: false,
                finished: false,
            },
            parent,
            artifacts: vec![Artifact {
                staged,
                target: main.to_owned(),
                backup: None,
                installed: false,
                observed: crate::publication::basis(main).map_err(io::Error::other)?,
                installed_basis: None,
            }],
            control: control.clone(),
            leases: vec![root_lease],
        })
    }

    pub fn main(&self) -> &Path {
        &self.artifacts[0].staged
    }

    /// New linked assets use a unique generation name. The previous SVG's
    /// assets are untouched while replacement is prepared or rolled back.
    pub fn generation(&self) -> String {
        self.directory
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .trim_start_matches('.')
            .to_owned()
    }

    pub fn companion(&mut self, target: PathBuf) -> io::Result<PathBuf> {
        self.parent.verify().map_err(io::Error::other)?;
        if self.artifacts.len() >= 65_536 {
            return Err(io::Error::other("export artifact count exceeds 65,536"));
        }
        if target.parent() != self.artifacts[0].target.parent()
            || target.file_name().is_none()
            // Generated companions preserve the exact stem and change ASCII
            // suffixes. Reject their case aliases even on case-sensitive hosts:
            // map.PRJ plus map.prj cannot be two artifacts on default macOS.
            || self.artifacts.iter().any(|a| {
                a.target.file_name().is_some_and(|name| {
                    target.file_name().is_some_and(|other| {
                        name.as_encoded_bytes().eq_ignore_ascii_case(other.as_encoded_bytes())
                    })
                })
            })
        {
            return Err(io::Error::other(
                "export companion must have a unique name beside the main file",
            ));
        }
        if target.as_os_str().len() > 4096 {
            return Err(io::Error::other("export companion path exceeds 4096 bytes"));
        }
        // Stage, target, backup and returned names plus allocator/path/Vec slack.
        // Admitted before any new path copy or artifact-vector growth.
        let lease = self
            .control
            .reserve_bytes(8 * 4096 + 1024)
            .map_err(io::Error::other)?;
        self.artifacts
            .try_reserve_exact(1)
            .map_err(io::Error::other)?;
        self.leases.try_reserve_exact(1).map_err(io::Error::other)?;
        if self.artifacts.capacity() > 2 * (self.artifacts.len() + 1) + 8
            || self.leases.capacity() > 2 * (self.leases.len() + 1) + 8
        {
            return Err(io::Error::other(
                "export artifact allocator exceeds admitted capacity",
            ));
        }
        let staged = self
            .directory
            .path()
            .join("payload")
            .join(target.file_name().unwrap());
        self.leases.push(lease);
        let observed = crate::publication::basis(&target).map_err(io::Error::other)?;
        self.artifacts.push(Artifact {
            staged: staged.clone(),
            target,
            backup: None,
            installed: false,
            observed,
            installed_basis: None,
        });
        Ok(staged)
    }

    #[cfg(test)]
    pub fn publish(self, cancelled: impl FnMut() -> bool) -> ExportPublication {
        self.publish_with(cancelled, |_, _, _| Ok(()))
    }

    #[cfg(test)]
    fn publish_with(
        self,
        cancelled: impl FnMut() -> bool,
        before_rename: impl FnMut(bool, usize, &Path) -> io::Result<()>,
    ) -> ExportPublication {
        self.publish_with_issue(cancelled, before_rename, false, |_, _, _| Ok(()))
    }
    pub(crate) fn publish_issued(
        self,
        cancelled: impl FnMut() -> bool,
        issue: impl FnOnce(Vec<crate::JobOutput>, PathBuf, &mut bool) -> io::Result<()>,
    ) -> ExportPublication {
        self.publish_with_issue(cancelled, |_, _, _| Ok(()), true, issue)
    }
    fn publish_with_issue(
        mut self,
        mut cancelled: impl FnMut() -> bool,
        mut before_rename: impl FnMut(bool, usize, &Path) -> io::Result<()>,
        issued_checkpoint: bool,
        issue: impl FnOnce(Vec<crate::JobOutput>, PathBuf, &mut bool) -> io::Result<()>,
    ) -> ExportPublication {
        // Only file publication is serialized. Preparation/rendering are fully
        // outside this guard. It covers backup/install/rollback as one process
        // transaction so another document cannot interleave overlapping names.
        let _guard = match crate::publication::publication_lock(&mut cancelled) {
            Ok(guard) => guard,
            Err(error) => {
                return ExportPublication {
                    state: ExportCommitState::Uncommitted,
                    files: Vec::new(),
                    diagnostic: Some(error.to_string()),
                    recovery_directory: None,
                    _leases: std::mem::take(&mut self.leases),
                };
            }
        };
        let source =
            match crate::publication::PinnedDirectory::open(&self.directory.path().join("payload"))
            {
                Ok(value) => value,
                Err(error) => {
                    return ExportPublication {
                        state: ExportCommitState::Uncommitted,
                        files: Vec::new(),
                        diagnostic: Some(error.to_string()),
                        recovery_directory: None,
                        _leases: std::mem::take(&mut self.leases),
                    };
                }
            };
        let mut uncertain = false;
        let result = (|| -> io::Result<()> {
            self.parent.verify().map_err(io::Error::other)?;
            // Validate and close/sync every staged artifact before changing any
            // destination. A symlink or directory is never a valid encoder output.
            for artifact in &self.artifacts {
                if cancelled() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "export cancelled before commit",
                    ));
                }
                if !artifact.staged.symlink_metadata()?.file_type().is_file() {
                    return Err(io::Error::other(
                        "staged export artifact is not a regular file",
                    ));
                }
                std::fs::File::open(&artifact.staged)?.sync_all()?;
            }
            for artifact in &mut self.artifacts {
                self.parent.verify().map_err(io::Error::other)?;
                if crate::publication::basis(&artifact.target).map_err(io::Error::other)?
                    != artifact.observed
                {
                    return Err(io::Error::other(
                        "Export destination changed while preparing; inspect it before a new operation",
                    ));
                }
                if artifact.target.is_dir() {
                    return Err(io::Error::other(
                        "Export destination must be a regular file",
                    ));
                }
                artifact.installed_basis =
                    crate::publication::basis(&artifact.staged).map_err(io::Error::other)?;
            }
            if self.artifacts[0].target.is_dir() {
                return Err(io::Error::other("export destination is a directory"));
            }
            if cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "export cancelled before issue",
                ));
            }
            let outputs = self
                .artifacts
                .iter()
                .map(|a| crate::JobOutput {
                    path: a.target.clone(),
                    published: false,
                })
                .collect();
            let recovery = self.directory.path().to_path_buf();
            issue(outputs, recovery, &mut self.directory.issued)?;
            // The whole companion/main checkpoint is now issued. Stop must
            // not turn its later authoritative completion into a clean cancel.
            for index in (1..self.artifacts.len()).chain(std::iter::once(0)) {
                if !issued_checkpoint && cancelled() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "export cancelled before commit",
                    ));
                }
                let artifact = &mut self.artifacts[index];
                before_rename(false, index, &artifact.target)?;
                if artifact.observed.is_some() {
                    crate::publication::rename_pinned(
                        &artifact.staged,
                        &source,
                        &artifact.target,
                        &self.parent,
                        true,
                    )
                    .map_err(io::Error::other)?;
                    artifact.backup = Some(artifact.staged.clone());
                } else {
                    crate::publication::rename_pinned(
                        &artifact.staged,
                        &source,
                        &artifact.target,
                        &self.parent,
                        false,
                    )
                    .map_err(io::Error::other)?;
                }
                artifact.installed = true;
                uncertain = true;
                self.parent.verify().map_err(io::Error::other)?;
                source.verify().map_err(io::Error::other)?;
                if artifact.observed.is_some()
                    && crate::publication::basis(&artifact.staged).map_err(io::Error::other)?
                        != artifact.observed
                {
                    uncertain = true;
                    return Err(io::Error::other(
                        "Export destination changed between proof and exchange; displaced owner retained",
                    ));
                }
                uncertain = false;
                if artifact.backup.is_some() {
                    let backup = self.directory.path().join("backup").join(index.to_string());
                    std::fs::rename(&artifact.staged, &backup)?;
                    artifact.backup = Some(backup);
                }
            }
            // Sync failure after publication is uncertainty, not clean rollback.
            uncertain = true;
            self.parent.sync().map_err(io::Error::other)?;
            self.parent.verify().map_err(io::Error::other)?;
            uncertain = false;
            Ok(())
        })();
        if result.is_ok() {
            self.directory.finished = true;
            return ExportPublication {
                state: ExportCommitState::Committed,
                files: self.artifacts.iter().map(|a| a.target.clone()).collect(),
                diagnostic: None,
                recovery_directory: None,
                _leases: std::mem::take(&mut self.leases),
            };
        }
        let failure = result.unwrap_err();
        if uncertain {
            return ExportPublication {
                state: ExportCommitState::RecoveryRequired,
                files: self
                    .artifacts
                    .iter()
                    .filter(|a| a.installed)
                    .map(|a| a.target.clone())
                    .collect(),
                diagnostic: Some(failure.to_string()),
                recovery_directory: Some(self.directory.keep()),
                _leases: self.leases,
            };
        }
        let mut rollback_errors = Vec::new();
        for (index, artifact) in self.artifacts.iter_mut().enumerate().rev() {
            if !artifact.installed {
                continue;
            }
            let rollback = before_rename(true, index, &artifact.target).and_then(|()| {
                self.parent.verify().map_err(io::Error::other)?;
                if crate::publication::basis(&artifact.target).map_err(io::Error::other)?!=artifact.installed_basis {
                    return Err(io::Error::other("Published export changed before rollback; retain recovery instead of overwriting it"));
                }
                let displaced=match &artifact.backup {
                    Some(backup)=> {let backup_parent=crate::publication::PinnedDirectory::open(backup.parent().expect("private backup parent")).map_err(io::Error::other)?;crate::publication::rename_pinned(backup,&backup_parent,&artifact.target,&self.parent,true).map_err(io::Error::other)?;backup},
                    None=> {crate::publication::rename_pinned(&artifact.target,&self.parent,&artifact.staged,&source,false).map_err(io::Error::other)?;&artifact.staged},
                };
                if crate::publication::basis(displaced).map_err(io::Error::other)?!=artifact.installed_basis {
                    return Err(io::Error::other("Export changed during rollback exchange; displaced owner retained"));
                }
                Ok(())
            });
            if let Err(e) = rollback {
                rollback_errors.push(format!("{}: {e}", artifact.target.display()));
            } else {
                artifact.installed = false;
            }
        }
        if rollback_errors.is_empty() {
            self.directory.finished = true;
            ExportPublication {
                state: ExportCommitState::Uncommitted,
                files: Vec::new(),
                diagnostic: Some(failure.to_string()),
                recovery_directory: None,
                _leases: std::mem::take(&mut self.leases),
            }
        } else {
            ExportPublication {
                state: ExportCommitState::RecoveryRequired,
                files: self
                    .artifacts
                    .iter()
                    .filter(|a| a.installed)
                    .map(|a| a.target.clone())
                    .collect(),
                diagnostic: Some(format!(
                    "{failure}; companion rollback failed: {}",
                    rollback_errors.join("; ")
                )),
                recovery_directory: Some(self.directory.keep()),
                _leases: self.leases,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staged(dir: &Path) -> StagedExport {
        let mut stage = StagedExport::new(
            &dir.join("map.png"),
            &TerrainReadControl::new(32 << 20).unwrap(),
        )
        .unwrap();
        std::fs::write(stage.main(), b"new image").unwrap();
        for extension in ["pgw", "prj"] {
            let file = stage
                .companion(dir.join(format!("map.{extension}")))
                .unwrap();
            std::fs::write(file, b"new companion").unwrap();
        }
        stage
    }

    #[test]
    fn case_variant_main_and_companion_names_refuse_before_replacing_any_bytes() {
        for (main_name, companion_name) in [("map.PRJ", "map.prj"), ("map.TFW", "map.tfw")] {
            let dir = tempfile::tempdir().unwrap();
            let main = dir.path().join(main_name);
            std::fs::write(&main, b"existing output").unwrap();
            let control = TerrainReadControl::new(1 << 20).unwrap();
            let mut stage = StagedExport::new(&main, &control).unwrap();
            std::fs::write(stage.main(), b"new image").unwrap();
            assert!(stage.companion(dir.path().join(companion_name)).is_err());
            assert_eq!(std::fs::read(&main).unwrap(), b"existing output");
            drop(stage);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
            assert_eq!(control.used_bytes(), 0);
        }
        let dir = tempfile::tempdir().unwrap();
        let control = TerrainReadControl::new(1 << 20).unwrap();
        let mut stage = StagedExport::new(&dir.path().join("map.png"), &control).unwrap();
        stage.companion(dir.path().join("map.prj")).unwrap();
        assert!(stage.companion(dir.path().join("map.PRJ")).is_err());
    }

    #[test]
    fn user_filename_cannot_collide_with_internal_backup() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join(".backup-1");
        let companion = dir.path().join("map.prj");
        std::fs::write(&companion, b"old projection").unwrap();
        let mut stage =
            StagedExport::new(&main, &TerrainReadControl::new(32 << 20).unwrap()).unwrap();
        std::fs::write(stage.main(), b"new main").unwrap();
        std::fs::write(
            stage.companion(companion.clone()).unwrap(),
            b"new projection",
        )
        .unwrap();
        assert_eq!(stage.publish(|| false).state, ExportCommitState::Committed);
        assert_eq!(std::fs::read(main).unwrap(), b"new main");
        assert_eq!(std::fs::read(companion).unwrap(), b"new projection");
    }

    #[test]
    fn concurrent_publications_cannot_rollback_another_committed_generation() {
        let dir = tempfile::tempdir().unwrap();
        let a = staged(dir.path());
        let mut b = staged(dir.path());
        for artifact in &mut b.artifacts {
            std::fs::write(&artifact.staged, b"generation b").unwrap();
        }
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let first = std::thread::spawn(move || {
            a.publish_with(
                || false,
                |rollback, index, _| {
                    if !rollback && index == 0 {
                        entered_tx.send(()).unwrap();
                        release_rx
                            .recv_timeout(std::time::Duration::from_secs(5))
                            .unwrap();
                        return Err(io::Error::other("failed a"));
                    }
                    Ok(())
                },
            )
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let second = std::thread::spawn(move || b.publish(|| false));
        release_tx.send(()).unwrap();
        assert_eq!(first.join().unwrap().state, ExportCommitState::Uncommitted);
        assert_eq!(second.join().unwrap().state, ExportCommitState::Committed);
        for name in ["map.png", "map.pgw", "map.prj"] {
            assert_eq!(
                std::fs::read(dir.path().join(name)).unwrap(),
                b"generation b"
            );
        }
    }

    #[test]
    fn cancel_and_publication_failure_preserve_existing_image_and_companions() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["map.png", "map.pgw", "map.prj"] {
            std::fs::write(dir.path().join(name), name).unwrap();
        }
        assert_eq!(
            staged(dir.path()).publish(|| true).state,
            ExportCommitState::Uncommitted
        );
        let failed = staged(dir.path()).publish_with(
            || false,
            |rollback, index, _| {
                if !rollback && index == 0 {
                    Err(io::Error::other("injected full disk at final rename"))
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(failed.state, ExportCommitState::Uncommitted);
        for name in ["map.png", "map.pgw", "map.prj"] {
            assert_eq!(
                std::fs::read(dir.path().join(name)).unwrap(),
                name.as_bytes()
            );
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn failed_rollback_retains_recovery_and_never_reports_clean_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("map.png"), b"old image").unwrap();
        std::fs::write(dir.path().join("map.pgw"), b"old world").unwrap();
        let result = staged(dir.path()).publish_with(
            || false,
            |rollback, index, _| {
                if rollback || index == 0 {
                    Err(io::Error::other("injected permission loss"))
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result.state, ExportCommitState::RecoveryRequired);
        let recovery = result.recovery_directory.unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("map.png")).unwrap(),
            b"old image"
        );
        assert_eq!(
            std::fs::read(recovery.join("backup/1")).unwrap(),
            b"old world"
        );
    }

    #[test]
    fn recovery_targets_exclude_companions_already_restored() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["map.png", "map.pgw", "map.prj"] {
            std::fs::write(dir.path().join(name), b"old").unwrap();
        }
        let result = staged(dir.path()).publish_with(
            || false,
            |rollback, index, _| {
                if (!rollback && index == 0) || (rollback && index == 1) {
                    Err(io::Error::other("injected failure"))
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result.state, ExportCommitState::RecoveryRequired);
        assert_eq!(result.files, vec![dir.path().join("map.pgw")]);
        assert_eq!(std::fs::read(dir.path().join("map.prj")).unwrap(), b"old");
        assert_eq!(std::fs::read(dir.path().join("map.png")).unwrap(), b"old");
        std::fs::remove_dir_all(result.recovery_directory.unwrap()).unwrap();
    }

    #[test]
    fn successful_main_commit_is_not_relabelled_by_late_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = std::cell::Cell::new(false);
        let result = staged(dir.path()).publish_with(
            || cancel.get(),
            |_, index, _| {
                if index == 0 {
                    cancel.set(true);
                }
                Ok(())
            },
        );
        assert_eq!(result.state, ExportCommitState::Committed);
        assert_eq!(
            std::fs::read(dir.path().join("map.png")).unwrap(),
            b"new image"
        );
        assert_eq!(result.files.len(), 3);
    }
    #[test]
    fn external_edit_between_proof_and_exchange_retains_displaced_export_owner() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["map.png", "map.pgw", "map.prj"] {
            std::fs::write(directory.path().join(name), b"old").unwrap();
        }
        let done = staged(directory.path()).publish_with(
            || false,
            |rollback, index, target| {
                if !rollback && index == 1 {
                    std::fs::write(target, b"NEW").unwrap();
                }
                Ok(())
            },
        );
        assert_eq!(done.state, ExportCommitState::RecoveryRequired);
        let recovery = done.recovery_directory.unwrap();
        assert_eq!(
            std::fs::read(recovery.join("payload/map.pgw")).unwrap(),
            b"NEW"
        );
        assert_eq!(
            std::fs::read(directory.path().join("map.png")).unwrap(),
            b"old"
        );
        std::fs::remove_dir_all(recovery).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn export_parent_alias_change_does_not_publish_into_the_new_target_directory() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let alias = directory.path().join("selected");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        symlink(&first, &alias).unwrap();
        let done = staged(&alias).publish_with(
            || false,
            |rollback, index, _| {
                if !rollback && index == 1 {
                    std::fs::remove_file(&alias).unwrap();
                    symlink(&second, &alias).unwrap();
                }
                Ok(())
            },
        );
        assert_eq!(done.state, ExportCommitState::Uncommitted);
        assert_eq!(std::fs::read_dir(&first).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(&second).unwrap().count(), 0);
    }
}
