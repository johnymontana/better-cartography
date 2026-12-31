//! Crash cleanup only for our own unissued scratch. A locked per-build file in
//! the private job journal vouches for the nonce and original stage identity.
//! Recovery never scans destination folders, follows links, or removes a
//! published build. A foreign entry leaves the scratch in place for review.
use super::{PublicationStage, SessionError, folder::ALLOWED};
use carto_core::DocumentId;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
};
use uuid::Uuid;

pub(in crate::scene_surface) fn directory(root: &Path, document: DocumentId) -> PathBuf {
    root.join("private-scene-builds").join(document.to_string())
}
pub(crate) fn recover_on_open(root: &Path, document: DocumentId) {
    // Document open never waits on the output volume. One bounded worker
    // across documents. A full queue defers reclamation until the next open.
    static SENDER: OnceLock<mpsc::SyncSender<PathBuf>> = OnceLock::new();
    let queue = SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<PathBuf>(32);
        let _ = std::thread::Builder::new()
            .name("scene-stage-recovery".into())
            .spawn(move || {
                for dir in rx {
                    recover(&dir);
                }
            });
        tx
    });
    let _ = queue.try_send(directory(root, document));
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    directory: PathBuf,
    device: u64,
    inode: u64,
    candidate: String,
    nonce: Uuid,
}
pub(super) struct Lease {
    _file: tempfile::NamedTempFile,
}
impl Lease {
    pub fn create(journal: &Path, stage: &PublicationStage) -> Result<Self, SessionError> {
        Self::open(journal, stage).map_err(|error| SessionError::Write {
            path: journal.into(),
            error,
        })
    }
    fn open(journal: &Path, stage: &PublicationStage) -> io::Result<Self> {
        fs::create_dir_all(journal)?;
        let mut file = tempfile::Builder::new()
            .prefix("scene-build-")
            .suffix(".pending")
            .tempfile_in(journal)?;
        file.as_file().try_lock().map_err(io::Error::other)?;
        let directory = stage.recovery_directory();
        let metadata = fs::symlink_metadata(&directory)?;
        let record = Record {
            directory,
            device: metadata.dev(),
            inode: metadata.ino(),
            nonce: Uuid::new_v4(),
            candidate: stage
                .candidate()
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| io::Error::other("Expected a UTF-8 output name."))?
                .into(),
        };
        let marker = record.directory.join(format!(".scene-{}", record.nonce));
        File::create_new(marker)?.sync_all()?;
        file.write_all(&serde_json::to_vec(&record)?)?;
        file.as_file().sync_all()?;
        Ok(Self { _file: file })
    }
}
fn recover(journal: &Path) {
    let Ok(entries) = fs::read_dir(journal) else {
        return;
    };
    for entry in entries.flatten().take(128) {
        let path = entry.path();
        if path.extension().is_some_and(|s| s == "pending") {
            let _ = recover_one(&path);
        }
    }
}
fn recover_one(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() || file.try_lock().is_err() {
        return Ok(());
    }
    let record: Record = serde_json::from_reader((&file).take(16 * 1024))?;
    let root = &record.directory;
    if !root.is_absolute()
        || !root
            .file_name()
            .is_some_and(|s| s.as_encoded_bytes().starts_with(b".carto-effect-"))
        || Path::new(&record.candidate).file_name() != Some(record.candidate.as_ref())
    {
        return Ok(());
    }
    if !root.try_exists()? {
        return fs::remove_file(path);
    }
    let metadata = fs::symlink_metadata(root)?;
    if !metadata.is_dir() || metadata.dev() != record.device || metadata.ino() != record.inode {
        return Ok(());
    }
    let marker = root.join(format!(".scene-{}", record.nonce));
    if !fs::symlink_metadata(&marker)?.is_file() {
        return Ok(());
    }
    let candidate = root.join(&record.candidate);
    if candidate.try_exists()? {
        if !fs::symlink_metadata(&candidate)?.is_dir() {
            return Ok(());
        }
        let mut files = Vec::new();
        for item in fs::read_dir(&candidate)? {
            let item = item?;
            if !item.file_type()?.is_file()
                || !item.file_name().to_str().is_some_and(|name| {
                    name == "receipt.json"
                        || ALLOWED.contains(&name)
                        || super::folder::GLB_FILES.contains(&name)
                        || crate::scene_glb::kit::ALLOWED.contains(&name)
                        || super::folder::HANDOFF.contains(&name)
                })
            {
                return Ok(());
            }
            files.push(item.path());
        }
        for file in files {
            fs::remove_file(file)?;
        }
        fs::remove_dir(&candidate)?;
    }
    fs::remove_file(marker)?;
    fs::remove_dir(root)?;
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_abandoned_owned_scratch_is_reclaimed() {
        let temp = tempfile::tempdir().unwrap();
        let journal = temp.path().join("journal");
        let stage = PublicationStage::new_absent(&temp.path().join("trial")).unwrap();
        let lease = Lease::create(&journal, &stage).unwrap();
        fs::create_dir(stage.candidate()).unwrap();
        fs::write(stage.candidate().join("measurement.json"), b"partial").unwrap();
        recover(&journal);
        assert!(stage.candidate().exists());
        let (file, _) = lease._file.keep().unwrap();
        drop(file);
        recover(&journal);
        assert!(!stage.recovery_directory().exists());
        assert!(!stage.destination().exists());
    }
}
