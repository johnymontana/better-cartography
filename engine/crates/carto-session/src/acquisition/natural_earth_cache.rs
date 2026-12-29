//! Share verified *public, immutable* files across documents, world packs,
//! refreshes and Prepare Offline. Never use a project-provided digest,
//! location or file name as a cache key without matching our bundled pin.
use carto_catalog::{Catalog, CredentialRef, ResolvedAsset};
use std::fs::{self, File, TryLockError};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{AcquisitionFailure, runner::StageContext, sha256_file};
use crate::SessionError;

pub(super) struct Entry {
    // Held from the first lookup through verified, atomic publication.
    _lock: File,
    path: PathBuf,
    dataset: String,
    digest: String,
    bytes: u64,
}

fn failed(error: io::Error) -> SessionError {
    AcquisitionFailure::Verify {
        reason: format!(
            "Natural Earth cache unavailable ({:?}). Check free space and permissions, then retry.",
            error.kind()
        ),
    }
    .into()
}

impl Entry {
    pub(super) fn open(
        cx: &StageContext<'_>,
        dataset: &str,
        location: &str,
        digest: Option<&str>,
        credential: &CredentialRef,
    ) -> Result<Option<Self>, SessionError> {
        if !dataset.starts_with("natural-earth.") || *credential != CredentialRef::None {
            return Ok(None);
        }
        let catalog = Catalog::bundled();
        let Some(descriptor) = catalog.describe(dataset) else {
            return Ok(None);
        };
        let [pin] = descriptor.pinned_assets.as_slice() else {
            return Ok(None);
        };
        let (Some(hash), Some(bytes)) = (pin.sha256.as_ref(), pin.bytes) else {
            return Ok(None);
        };
        if descriptor.natural_earth.is_none() || Some(hash.as_str()) != digest {
            return Ok(None);
        }
        #[cfg(test)]
        let Some(root) = cx.natural_earth_cache.map(PathBuf::from) else {
            return Ok(None);
        };
        #[cfg(test)]
        if pin.location != location && !location.starts_with("http://127.0.0.1:") {
            return Ok(None);
        }
        #[cfg(not(test))]
        if pin.location != location {
            return Ok(None);
        }
        #[cfg(not(test))]
        let root =
            crate::FileCredentialStore::default_path().with_file_name("natural-earth-cache-v1");
        let cap = cx.limits().max_download_bytes;
        if bytes > cap {
            return Err(AcquisitionFailure::SizeCap { bytes, cap }.into());
        }
        fs::create_dir_all(&root).map_err(failed)?;
        if !root.symlink_metadata().map_err(failed)?.is_dir() {
            return Err(failed(io::ErrorKind::InvalidInput.into()));
        }
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(format!("{hash}.lock")))
            .map_err(failed)?;
        loop {
            if cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
                Err(TryLockError::Error(err)) => return Err(failed(err)),
            }
        }
        Ok(Some(Self {
            _lock: lock,
            path: root.join(hash),
            dataset: dataset.to_string(),
            digest: hash.clone(),
            bytes,
        }))
    }

    /// Stage a private, size-bounded copy and hash that actual copy. A
    /// damaged entry cannot trigger an undisclosed replacement transfer.
    pub(super) fn restore(
        &self,
        location: &str,
        stage: &Path,
    ) -> Result<Option<ResolvedAsset>, SessionError> {
        let metadata = match self.path.symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(failed(e)),
        };
        if metadata.is_file() && metadata.len() == self.bytes {
            let source = File::open(&self.path).map_err(failed)?;
            let copied = io::copy(
                &mut source.take(self.bytes + 1),
                &mut File::create(stage).map_err(failed)?,
            )
            .map_err(failed)?;
            if copied == self.bytes && sha256_file(stage).map_err(failed)? == self.digest {
                return Ok(Some(ResolvedAsset {
                    location: location.into(),
                    bytes: Some(copied),
                    sha256: Some(self.digest.clone()),
                    etag: None,
                    last_modified: None,
                    bbox: None,
                    pinned: None,
                    published_checksum: None,
                    item: None,
                }));
            }
        }
        if metadata.is_file() || metadata.is_symlink() {
            fs::remove_file(&self.path).map_err(failed)?;
        }
        let reason = format!(
            "Damaged Natural Earth cache entry for {} (SHA-256 {}). Review and retry online to fetch this file again.",
            self.dataset, self.digest
        );
        Err(AcquisitionFailure::Verify { reason }.into())
    }

    pub(super) fn publish(&self, path: &Path) -> Result<(), SessionError> {
        let mut input = File::open(path).map_err(failed)?;
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().expect("cache directory"))
            .map_err(failed)?;
        let n = io::copy(&mut input, &mut tmp).map_err(failed)?;
        if n != self.bytes || sha256_file(tmp.path()).map_err(failed)? != self.digest {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "{} changed before caching. Retry the transfer.",
                    self.dataset
                ),
            }
            .into());
        }
        tmp.persist(&self.path).map_err(|e| failed(e.error))?;
        Ok(())
    }
}
