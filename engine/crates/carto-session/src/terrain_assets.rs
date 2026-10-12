//! Immutable, file-backed terrain ownership, independent of marker `Assets`.
//! The pool deliberately retains installed content until its last session,
//! history/preparation or save lease is dropped. No eager garbage collector.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use carto_core::terrain::{
    ManagedTerrainFile, TerrainDependencyState, TerrainLocation, TerrainSource,
};
use carto_data::terrain::{PreparedElevationSources, TerrainResolver};
use carto_terrain::TerrainReadControl;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::SessionError;

pub(crate) const COPY_BUFFER_BYTES: usize = 64 * 1024;
const MAX_ASSETS: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerrainSourceOwnership {
    #[default]
    Linked,
    ManagedCopy,
}

#[derive(Clone, Default)]
pub struct TerrainAssetStore(Arc<Mutex<Store>>);
#[derive(Default)]
struct Store {
    directory: Option<Arc<tempfile::TempDir>>,
    files: BTreeMap<String, ManagedAssetLease>,
}

#[derive(Clone, Debug)]
pub struct ManagedAssetLease {
    descriptor: ManagedTerrainFile,
    path: PathBuf,
    _directory: Arc<tempfile::TempDir>,
}
impl ManagedAssetLease {
    pub fn descriptor(&self) -> &ManagedTerrainFile {
        &self.descriptor
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub(crate) fn io(path: &Path, error: std::io::Error) -> SessionError {
    SessionError::Write {
        path: path.to_owned(),
        error,
    }
}
pub(crate) fn fail(message: impl Into<String>) -> SessionError {
    SessionError::Other(message.into())
}
pub(crate) fn check(control: &TerrainReadControl) -> Result<(), SessionError> {
    control.check_cancelled().map_err(|e| fail(e.to_string()))
}

/// Refuse symlinks at every component beneath the known directory, including
/// the final file. Return the contained path without following a foreign link.
pub(crate) fn contained(root: &Path, relative: &Path) -> Result<PathBuf, SessionError> {
    let mut result = root.to_path_buf();
    for part in relative.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(fail(
                "package paths must be relative and contain no traversal",
            ));
        };
        result.push(name);
        match fs::symlink_metadata(&result) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(fail("package assets cannot follow symbolic links"));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(&result, e)),
        }
    }
    Ok(result)
}

/// Fixed-buffer copy and hash. Nothing proportional to file size is allocated.
/// Output must be a private newly-created file, never a published package file.
pub(crate) fn copy_verified(
    source: &Path,
    target: &Path,
    expected: Option<&ManagedTerrainFile>,
    control: &TerrainReadControl,
) -> Result<(String, u64), SessionError> {
    check(control)?;
    let _memory = control
        .reserve_bytes(COPY_BUFFER_BYTES as u64)
        .map_err(|e| fail(e.to_string()))?;
    let metadata = fs::symlink_metadata(source).map_err(|e| io(source, e))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(fail(
            "managed terrain input must be a regular file, not a symbolic link",
        ));
    }
    if expected.is_some_and(|f| f.bytes != metadata.len()) {
        return Err(fail(
            "managed terrain file length differs from its recorded identity",
        ));
    }
    let mut input = File::open(source).map_err(|e| io(source, e))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|e| io(target, e))?;
    let result = (|| {
        let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
        let mut hash = Sha256::new();
        let mut bytes = 0u64;
        loop {
            check(control)?;
            let count = input.read(&mut buffer).map_err(|e| io(source, e))?;
            if count == 0 {
                break;
            }
            bytes = bytes
                .checked_add(count as u64)
                .ok_or_else(|| fail("terrain file length overflow"))?;
            if bytes > metadata.len() {
                return Err(fail("terrain file changed while copying"));
            }
            hash.update(&buffer[..count]);
            output
                .write_all(&buffer[..count])
                .map_err(|e| io(target, e))?;
        }
        let final_metadata = fs::symlink_metadata(source).map_err(|e| io(source, e))?;
        let open_metadata = input.metadata().map_err(|e| io(source, e))?;
        if !same_file_state(&metadata, &open_metadata)
            || !same_file_state(&metadata, &final_metadata)
        {
            return Err(fail("terrain/package file changed while copying"));
        }
        let hash = format!("{:x}", hash.finalize());
        if bytes != metadata.len()
            || expected.is_some_and(|f| !hash.eq_ignore_ascii_case(&f.sha256))
        {
            return Err(fail(
                "managed terrain file hash/length differs from its recorded identity",
            ));
        }
        check(control)?;
        output.sync_all().map_err(|e| io(target, e))?;
        Ok((hash, bytes))
    })();
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(target);
    }
    result
}

fn same_file_state(before: &fs::Metadata, after: &fs::Metadata) -> bool {
    if !after.is_file()
        || after.file_type().is_symlink()
        || before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (
            before.dev(),
            before.ino(),
            before.ctime(),
            before.ctime_nsec(),
        ) != (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
        {
            return false;
        }
    }
    true
}

impl TerrainAssetStore {
    pub fn new() -> Self {
        Self::default()
    }
    /// Registry-only transfer: failed/canceled preparation owns its private
    /// pool; only a successful commit adopts its immutable file leases.
    pub fn adopt(&self, other: &Self, files: &[ManagedTerrainFile]) -> Result<(), SessionError> {
        let leases = other.require(files)?;
        let mut store = self
            .0
            .lock()
            .map_err(|_| fail("terrain asset lock poisoned"))?;
        let mut additional = 0usize;
        for lease in &leases {
            if let Some(existing) = store.files.values().find(|v| {
                v.descriptor
                    .path
                    .eq_ignore_ascii_case(&lease.descriptor.path)
            }) {
                if existing.descriptor != lease.descriptor {
                    return Err(fail(
                        "managed terrain path conflicts with different immutable content",
                    ));
                }
            } else {
                additional += 1;
            }
        }
        if store.files.len().saturating_add(additional) > MAX_ASSETS {
            return Err(fail("terrain managed asset inventory exceeds 65536 files"));
        }
        for lease in leases {
            store
                .files
                .entry(lease.descriptor.path.clone())
                .or_insert(lease);
        }
        Ok(())
    }
    pub fn existing_root(&self) -> Option<Arc<tempfile::TempDir>> {
        self.0.lock().ok().and_then(|s| s.directory.clone())
    }
    /// Make a coherent worker package root from leases which may have been
    /// adopted from multiple preparations. Performs bounded I/O off-lock.
    pub fn materialize(
        &self,
        files: &[ManagedTerrainFile],
        control: &TerrainReadControl,
    ) -> Result<Self, SessionError> {
        check(control)?;
        let leases = self.require(files)?;
        if let Some(first) = leases.first()
            && leases
                .iter()
                .all(|lease| Arc::ptr_eq(&first._directory, &lease._directory))
        {
            // Ordinary imported documents already have one immutable private
            // root; retaining its lease requires no second DEM copy.
            return Ok(Self(Arc::new(Mutex::new(Store {
                directory: Some(first._directory.clone()),
                files: leases
                    .into_iter()
                    .map(|lease| (lease.descriptor.path.clone(), lease))
                    .collect(),
            }))));
        }
        let result = Self::new();
        for lease in leases {
            result.import_file(lease.path(), Some(lease.descriptor()), control)?;
        }
        Ok(result)
    }
    /// A directory handle for native workers. Its lease must outlive every read.
    pub fn root(&self) -> Result<Arc<tempfile::TempDir>, SessionError> {
        let mut store = self
            .0
            .lock()
            .map_err(|_| fail("terrain asset lock poisoned"))?;
        if store.directory.is_none() {
            store.directory = Some(Arc::new(
                tempfile::Builder::new()
                    .prefix("carto-terrain-assets-")
                    .tempdir()
                    .map_err(|e| fail(e.to_string()))?,
            ));
        }
        Ok(store
            .directory
            .as_ref()
            .expect("initialized directory")
            .clone())
    }
    pub fn import_file(
        &self,
        path: &Path,
        expected: Option<&ManagedTerrainFile>,
        control: &TerrainReadControl,
    ) -> Result<ManagedAssetLease, SessionError> {
        if let Some(expected) = expected {
            expected.validate().map_err(|e| fail(e.to_string()))?;
        }
        let directory = self.root()?;
        let temporary = tempfile::Builder::new()
            .prefix("install-")
            .tempdir_in(directory.path())
            .map_err(|e| fail(e.to_string()))?;
        let candidate = temporary.path().join("content");
        let (hash, bytes) = copy_verified(path, &candidate, expected, control)?;
        if bytes == 0 {
            return Err(fail("managed terrain files must not be empty"));
        }
        let descriptor = expected.cloned().unwrap_or_else(|| ManagedTerrainFile {
            path: format!("assets/terrain/{hash}.bin"),
            sha256: hash,
            bytes,
        });
        descriptor.validate().map_err(|e| fail(e.to_string()))?;
        check(control)?;
        let mut store = self
            .0
            .lock()
            .map_err(|_| fail("terrain asset lock poisoned"))?;
        if let Some(existing) = store
            .files
            .values()
            .find(|v| v.descriptor.path.eq_ignore_ascii_case(&descriptor.path))
        {
            if existing.descriptor != descriptor {
                return Err(fail(
                    "managed terrain path conflicts with different immutable content",
                ));
            }
            return Ok(existing.clone());
        }
        if store.files.len() >= MAX_ASSETS {
            return Err(fail("terrain managed asset inventory exceeds 65536 files"));
        }
        let installed = contained(directory.path(), Path::new(&descriptor.path))?;
        fs::create_dir_all(installed.parent().expect("managed parent"))
            .map_err(|e| io(&installed, e))?;
        fs::rename(&candidate, &installed).map_err(|e| io(&installed, e))?;
        let lease = ManagedAssetLease {
            descriptor,
            path: installed,
            _directory: directory,
        };
        store
            .files
            .insert(lease.descriptor.path.clone(), lease.clone());
        Ok(lease)
    }
    /// Pure registry lookup: suitable for a short model/history commit.
    pub fn require(
        &self,
        files: &[ManagedTerrainFile],
    ) -> Result<Vec<ManagedAssetLease>, SessionError> {
        let store = self
            .0
            .lock()
            .map_err(|_| fail("terrain asset lock poisoned"))?;
        files.iter().map(|f| store.files.get(&f.path).filter(|v|v.descriptor==*f).cloned().ok_or_else(||fail(format!("Managed terrain asset is missing or changed: {}. Restore the recorded file before editing or saving.",f.path)))).collect()
    }
    /// Publish the prepared manifests and any acquired immutable dependencies.
    /// ManagedCopy supports ordinary local TIFFs; linked VRTs retain their
    /// ordered dependency fingerprints instead of rewriting source identities.
    pub fn persist_prepared(
        &self,
        prepared: &PreparedElevationSources,
        resolver: &TerrainResolver,
        ownership: TerrainSourceOwnership,
        control: &TerrainReadControl,
    ) -> Result<(Vec<TerrainSource>, Vec<ManagedTerrainFile>), SessionError> {
        let mut sources = Vec::new();
        let mut inventory = BTreeMap::new();
        for (info, manifest) in prepared.sources().iter().zip(prepared.manifests()) {
            check(control)?;
            let mut source = info.source.clone();
            if let TerrainLocation::LinkedFile { path } = &mut source.location {
                *path = fs::canonicalize(&*path)
                    .map_err(|e| io(Path::new(path), e))?
                    .to_str()
                    .ok_or_else(|| fail("linked terrain path is not UTF-8"))?
                    .to_owned();
            }
            if ownership == TerrainSourceOwnership::ManagedCopy {
                let TerrainLocation::LinkedFile { path } = &source.location else {
                    return Err(fail(
                        "Copy into map currently requires a local numeric TIFF; keep remote/VRT sources linked",
                    ));
                };
                if info.driver != "GTiff" || manifest.members.len() != 1 {
                    return Err(fail(
                        "Copying a VRT requires materializing it to GeoTIFF first; keep this VRT linked",
                    ));
                }
                let hash = match source.revision.as_ref() {
                    Some(carto_core::terrain::SourceRevision::Sha256 { value }) => value.clone(),
                    _ => return Err(fail("prepared local source has no content fingerprint")),
                };
                let bytes = fs::metadata(path)
                    .map_err(|e| io(Path::new(path), e))?
                    .len();
                let file = ManagedTerrainFile {
                    path: format!("assets/terrain/{hash}.tif"),
                    sha256: hash,
                    bytes,
                };
                self.import_file(Path::new(path), Some(&file), control)?;
                source.location = TerrainLocation::Managed { file: file.clone() };
                inventory.insert(file.path.clone(), file);
            }
            let mut manifest = manifest.clone();
            if let Some(root) = manifest.members.first_mut()
                && !matches!(source.location, TerrainLocation::TerrainTiles { .. })
            {
                root.location = source.location.clone();
            }
            for member in &mut manifest.members {
                if let TerrainLocation::LinkedFile { path } = &mut member.location {
                    *path = fs::canonicalize(&*path)
                        .map_err(|e| io(Path::new(path), e))?
                        .to_str()
                        .ok_or_else(|| fail("linked terrain dependency path is not UTF-8"))?
                        .to_owned();
                }
                if let TerrainDependencyState::Present {
                    managed_file: Some(file),
                    ..
                } = &member.state
                {
                    let staged = prepared.managed_file_path(file);
                    let path = if let Some(staged) = staged {
                        staged
                    } else {
                        contained(
                            resolver
                                .package_dir
                                .as_deref()
                                .ok_or_else(|| fail("managed source needs a package root"))?,
                            Path::new(&file.path),
                        )?
                    };
                    self.import_file(&path, Some(file), control)?;
                    inventory.insert(file.path.clone(), file.clone());
                }
                if let TerrainLocation::Managed { file } = &member.location
                    && !inventory.contains_key(&file.path)
                {
                    let path = contained(
                        resolver
                            .package_dir
                            .as_deref()
                            .ok_or_else(|| fail("managed source needs a package root"))?,
                        Path::new(&file.path),
                    )?;
                    self.import_file(&path, Some(file), control)?;
                    inventory.insert(file.path.clone(), file.clone());
                }
            }
            manifest.validate().map_err(|e| fail(e.to_string()))?;
            let root = self.root()?;
            let stage = tempfile::Builder::new()
                .prefix("manifest-")
                .tempdir_in(root.path())
                .map_err(|e| fail(e.to_string()))?;
            let path = stage.path().join("manifest.json");
            let file = File::create(&path).map_err(|e| io(&path, e))?;
            serde_json::to_writer(file, &manifest)?;
            let lease = self.import_file(&path, None, control)?;
            source
                .preparation
                .as_mut()
                .ok_or_else(|| fail("terrain source is unprepared"))?
                .dependency_manifest = lease.descriptor.clone();
            inventory.insert(lease.descriptor.path.clone(), lease.descriptor.clone());
            sources.push(source);
        }
        Ok((sources, inventory.into_values().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn control() -> TerrainReadControl {
        TerrainReadControl::new(2 * 1024 * 1024).unwrap()
    }
    #[test]
    fn copy_is_bounded_and_private_pool_drop_or_history_lease_controls_lifetime() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source");
        let mut source = File::create(&path).unwrap();
        let block = [57u8; 32768];
        for _ in 0..256 {
            source.write_all(&block).unwrap();
        }
        drop(source);
        let c = control();
        let preparation = TerrainAssetStore::new();
        let file = preparation.import_file(&path, None, &c).unwrap();
        assert_eq!(file.descriptor.bytes, 8 * 1024 * 1024);
        assert_eq!(c.peak_bytes(), COPY_BUFFER_BYTES as u64);
        assert_eq!(c.used_bytes(), 0);
        let retained = file.path.clone();
        let descriptor = file.descriptor.clone();
        let session = TerrainAssetStore::new();
        session
            .adopt(&preparation, std::slice::from_ref(&descriptor))
            .unwrap();
        drop(file);
        drop(preparation);
        assert!(retained.exists());
        let history = session.require(&[descriptor]).unwrap();
        drop(session);
        assert!(retained.exists());
        drop(history);
        assert!(!retained.exists());
    }
    #[test]
    fn cancellation_hash_collision_and_symlink_never_publish() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source");
        fs::write(&path, b"first").unwrap();
        let store = TerrainAssetStore::new();
        let c = control();
        let lease = store.import_file(&path, None, &c).unwrap();
        fs::write(&path, b"other").unwrap();
        assert!(
            store
                .import_file(&path, Some(lease.descriptor()), &c)
                .is_err()
        );
        let stopped = control();
        stopped.cancel();
        assert!(store.import_file(&path, None, &stopped).is_err());
        assert!(
            store
                .materialize(std::slice::from_ref(lease.descriptor()), &stopped)
                .is_err()
        );
        let other = TerrainAssetStore::new();
        let conflict = ManagedTerrainFile {
            path: lease.descriptor.path.clone(),
            sha256: format!("{:x}", Sha256::digest(b"other")),
            bytes: 5,
        };
        other.import_file(&path, Some(&conflict), &c).unwrap();
        assert!(store.adopt(&other, &[conflict]).is_err());
        assert_eq!(fs::read(lease.path()).unwrap(), b"first");
        #[cfg(unix)]
        {
            let link = temp.path().join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(store.import_file(&link, None, &c).is_err());
        }
    }
    #[test]
    fn dropping_uncommitted_store_removes_installed_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source");
        fs::write(&path, b"temporary").unwrap();
        let store = TerrainAssetStore::new();
        let lease = store.import_file(&path, None, &control()).unwrap();
        let installed = lease.path.clone();
        drop(lease);
        drop(store);
        assert!(!installed.exists());
    }
}

/// Plain source metadata captured under the engine lock. Verification is an
/// explicit worker operation and never changes model/history/source revisions.
#[derive(Clone)]
pub struct TerrainSourceCheck {
    document: carto_core::terrain::TerrainDocument,
    store: TerrainAssetStore,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainSourceVerification {
    pub ready: bool,
    pub diagnostics: Vec<String>,
}
impl crate::Session {
    pub fn snapshot_terrain_sources(&self, id: &str) -> Result<TerrainSourceCheck, SessionError> {
        Ok(TerrainSourceCheck {
            document: self.terrain_document(id)?,
            store: self.terrain_assets.clone(),
        })
    }
}
/// Retains the coherent managed root while the native prepared snapshot is in use.
pub(crate) struct PreparedTerrainSources {
    pub sources: PreparedElevationSources,
    _store: TerrainAssetStore,
    _root: Arc<tempfile::TempDir>,
}
impl TerrainSourceCheck {
    pub(crate) fn new(
        document: carto_core::terrain::TerrainDocument,
        store: TerrainAssetStore,
    ) -> Self {
        Self { document, store }
    }
    pub(crate) fn prepare(
        &self,
        control: &TerrainReadControl,
    ) -> Result<PreparedTerrainSources, SessionError> {
        check(control)?;
        let store = self
            .store
            .materialize(&self.document.source_managed_files, control)?;
        let root = store.root()?;
        let resolver = TerrainResolver {
            package_dir: Some(root.path().to_path_buf()),
            ..Default::default()
        };
        let processing = self
            .document
            .processing
            .as_ref()
            .ok_or_else(|| fail("Terrain processing grid is unresolved"))?;
        let preprocessing = self
            .document
            .preprocessing
            .as_ref()
            .ok_or_else(|| fail("Terrain preprocessing policy is unresolved"))?;
        let sources = carto_data::terrain::reopen_elevation_sources(
            &self.document.sources,
            &processing.grid,
            preprocessing,
            &resolver,
            control,
        )?;
        check(control)?;
        Ok(PreparedTerrainSources {
            sources,
            _store: store,
            _root: root,
        })
    }
    pub fn verify(
        self,
        control: &TerrainReadControl,
    ) -> Result<TerrainSourceVerification, SessionError> {
        check(control)?;
        let result = self.prepare(control);
        check(control)?;
        Ok(match result {
            Ok(_) => TerrainSourceVerification {
                ready: true,
                diagnostics: vec![],
            },
            Err(error) => TerrainSourceVerification {
                ready: false,
                diagnostics: vec![error.to_string()],
            },
        })
    }
}
