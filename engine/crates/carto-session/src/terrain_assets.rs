//! Immutable, file-backed terrain ownership, independent of marker `Assets`.
//! The pool deliberately retains installed content until its last session,
//! history/preparation or save lease is dropped. No eager garbage collector.
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

use carto_core::terrain::{
    ManagedTerrainFile, TerrainDependencyState, TerrainLocation, TerrainSource,
};
use carto_data::terrain::{PreparedElevationSources, TerrainInputIdentity, TerrainResolver};
use carto_terrain::{TerrainReadControl, TerrainReadError};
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
#[derive(Clone, Default)]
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
    control.check_cancelled()?;
    Ok(())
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
    let _memory = control.reserve_bytes(COPY_BUFFER_BYTES as u64)?;
    let input_error = |error| match expected {
        Some(file) => SessionError::Terrain(TerrainReadError::InvalidSource(format!(
            "Managed terrain file is unavailable: {}. Restore this exact package asset from an intact copy, or import a new terrain layer with the replacement DEM. ({error})",
            file.path
        ))),
        None => io(source, error),
    };
    let identity_error = |message: &str| match expected {
        Some(file) => SessionError::Terrain(TerrainReadError::SourceChanged(format!(
            "{message}: {}. Restore the exact recorded file, or import a new terrain layer with the replacement DEM.",
            file.path
        ))),
        // Package database/ordinary asset copies also use this helper. Do not
        // classify their operational failures as terrain source quarantine.
        None => fail(format!("{message}: {}", source.display())),
    };
    let metadata = fs::symlink_metadata(source).map_err(&input_error)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(identity_error(
            "Managed terrain input must be a regular file, not a symbolic link",
        ));
    }
    if expected.is_some_and(|f| f.bytes != metadata.len()) {
        return Err(identity_error(
            "Managed terrain file length differs from its recorded identity",
        ));
    }
    let mut input = File::open(source).map_err(&input_error)?;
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
                return Err(identity_error("Terrain file changed while copying"));
            }
            hash.update(&buffer[..count]);
            output
                .write_all(&buffer[..count])
                .map_err(|e| io(target, e))?;
        }
        let final_metadata = fs::symlink_metadata(source).map_err(&input_error)?;
        let open_metadata = input.metadata().map_err(&input_error)?;
        if !same_file_state(&metadata, &open_metadata)
            || !same_file_state(&metadata, &final_metadata)
        {
            return Err(identity_error("Terrain/package file changed while copying"));
        }
        let hash = format!("{:x}", hash.finalize());
        if bytes != metadata.len()
            || expected.is_some_and(|f| !hash.eq_ignore_ascii_case(&f.sha256))
        {
            return Err(identity_error(
                "Managed terrain file hash/length differs from its recorded identity",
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
    #[cfg(test)]
    pub(crate) fn retained_file_paths(&self) -> Vec<PathBuf> {
        self.0
            .lock()
            .unwrap()
            .files
            .values()
            .map(|file| file.path.clone())
            .collect()
    }
    pub fn new() -> Self {
        Self::default()
    }
    pub(crate) fn new_in(scratch: &Path) -> Result<Self, SessionError> {
        let directory = tempfile::Builder::new()
            .prefix("carto-local-raster-")
            .tempdir_in(scratch)
            .map_err(|e| io(scratch, e))?;
        Ok(Self(Arc::new(Mutex::new(Store {
            directory: Some(Arc::new(directory)),
            ..Default::default()
        }))))
    }
    /// Build an independent inventory before the Command's final admission.
    /// The live pool must not retain an unpublished import's private files.
    /// Successful publication moves this prepared owner into the Session;
    /// refusal drops it outside the commit gate without changing the old pool.
    pub(crate) fn prepare_adoption(
        &self,
        other: &Self,
        files: &[ManagedTerrainFile],
    ) -> Result<Self, SessionError> {
        let current = self
            .0
            .lock()
            .map_err(|_| fail("terrain asset lock poisoned"))?
            .clone();
        let prepared = Self(Arc::new(Mutex::new(current)));
        prepared.adopt(other, files)?;
        Ok(prepared)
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
        self.materialize_observed(files, control, &mut None)
    }
    fn materialize_observed(
        &self,
        files: &[ManagedTerrainFile],
        control: &TerrainReadControl,
        failure: &mut Option<TerrainInputIdentity>,
    ) -> Result<Self, SessionError> {
        check(control)?;
        let leases = self.require_observed(files, failure)?;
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
            result
                .import_file(lease.path(), Some(lease.descriptor()), control)
                .inspect_err(|error| {
                    if matches!(
                        error,
                        SessionError::Terrain(
                            TerrainReadError::InvalidSource(_) | TerrainReadError::SourceChanged(_)
                        )
                    ) {
                        *failure = Some(TerrainInputIdentity::ManagedFile(
                            lease.descriptor().clone(),
                        ));
                    }
                })?;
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
        self.import_with_class(path, expected, control, false)
    }
    pub(crate) fn import_intake_raster(
        &self,
        path: &Path,
        control: &TerrainReadControl,
    ) -> Result<ManagedTerrainFile, SessionError> {
        Ok(self
            .import_with_class(path, None, control, true)?
            .descriptor()
            .clone())
    }
    fn import_with_class(
        &self,
        path: &Path,
        expected: Option<&ManagedTerrainFile>,
        control: &TerrainReadControl,
        imagery: bool,
    ) -> Result<ManagedAssetLease, SessionError> {
        if let Some(expected) = expected {
            expected
                .validate_package_file()
                .map_err(|e| fail(e.to_string()))?;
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
            path: if imagery {
                format!("assets/rasters/{hash}.tif")
            } else {
                format!("assets/terrain/{hash}.bin")
            },
            sha256: hash,
            bytes,
        });
        descriptor
            .validate_package_file()
            .map_err(|e| fail(e.to_string()))?;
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
        if descriptor.path.starts_with("assets/rasters/") {
            // A managed imagery composite (#347) renders from here until
            // the package holds it.
            carto_data::xyz::register_managed_raster(&descriptor.path, &installed);
        }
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
        self.require_observed(files, &mut None)
    }
    fn require_observed(
        &self,
        files: &[ManagedTerrainFile],
        failure: &mut Option<TerrainInputIdentity>,
    ) -> Result<Vec<ManagedAssetLease>, SessionError> {
        let store = self
            .0
            .lock()
            .map_err(|_| fail("terrain asset lock poisoned"))?;
        files.iter().map(|file| {
            store.files.get(&file.path).filter(|lease| lease.descriptor == *file).cloned().ok_or_else(|| {
                *failure = Some(TerrainInputIdentity::ManagedFile(file.clone()));
                TerrainReadError::InvalidSource(format!("Managed terrain asset is missing or changed: {}. Restore the exact recorded file, or import a new terrain layer with the replacement DEM.", file.path)).into()
            })
        }).collect()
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
            // A managed source already is a copy in the package (#318: a
            // relink or offline preparation keeps a layer's managed sources).
            if ownership == TerrainSourceOwnership::ManagedCopy
                && !matches!(source.location, TerrainLocation::Managed { .. })
            {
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

/// Latest verification per layer, independent of history and rendering requests.
/// Weak entries do not retain abandoned checks or controls.
#[derive(Default)]
pub(crate) struct TerrainVerificationRegistry(
    Mutex<HashMap<carto_core::LayerId, Weak<AtomicBool>>>,
);
impl TerrainVerificationRegistry {
    fn issue(&self, layer: carto_core::LayerId) -> Result<Arc<AtomicBool>, SessionError> {
        let mut checks = self
            .0
            .lock()
            .map_err(|_| fail("terrain verification registry unavailable"))?;
        checks.retain(|_, check| check.strong_count() > 0);
        if !checks.contains_key(&layer) && checks.len() >= 4096 {
            return Err(fail("too many concurrent terrain source checks"));
        }
        let current = Arc::new(AtomicBool::new(true));
        if let Some(previous) = checks
            .insert(layer, Arc::downgrade(&current))
            .and_then(|v| v.upgrade())
        {
            previous.store(false, Ordering::Release);
        }
        Ok(current)
    }
}
#[derive(Clone)]
struct VerificationCapture {
    instance: u64,
    owner: crate::AgentDocumentControl,
    agent: Option<(crate::AgentRunControl, u64)>,
    layer: carto_core::LayerId,
    document: carto_core::terrain::TerrainDocument,
    alive: crate::terrain::TerrainReadGuard,
    latest: Arc<AtomicBool>,
}
struct VerificationCompletion {
    capture: VerificationCapture,
    lease: crate::terrain::TerrainReadLease,
    failed_dependency: Option<TerrainInputIdentity>,
}
impl std::fmt::Debug for VerificationCompletion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerificationCompletion")
            .field("layer", &self.capture.layer)
            .finish_non_exhaustive()
    }
}
/// Plain source metadata captured under the engine lock. Hashing and native
/// opening run off-lock; finish_terrain_source_verification publishes runtime
/// invalidation only after checking this exact capture is still current.
#[derive(Clone)]
pub struct TerrainSourceCheck {
    document: carto_core::terrain::TerrainDocument,
    store: TerrainAssetStore,
    capture: Option<VerificationCapture>,
    url_resolver: Option<Arc<carto_data::terrain::TerrainUrlResolver>>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainSourceVerification {
    pub ready: bool,
    pub diagnostics: Vec<String>,
    // Deserialized/user-authored reports can never invalidate live render work.
    #[serde(skip)]
    completion: Option<Arc<VerificationCompletion>>,
}
pub(crate) fn same_source_inputs(
    a: &carto_core::terrain::TerrainDocument,
    b: &carto_core::terrain::TerrainDocument,
) -> bool {
    a.sources == b.sources
        && a.processing == b.processing
        && a.preprocessing == b.preprocessing
        && a.managed_files == b.managed_files
}
impl crate::Session {
    pub fn snapshot_terrain_sources(&self, id: &str) -> Result<TerrainSourceCheck, SessionError> {
        let document = self.terrain_document(id)?;
        let layer = Self::parse_id(id)?;
        let alive = self.terrain_read_guard()?;
        let latest = self.terrain_authoring.source_verifications.issue(layer)?;
        Ok(TerrainSourceCheck {
            capture: Some(VerificationCapture {
                instance: self.terrain_instance(),
                owner: self.agent_document_control(),
                agent: self.active_agent_run().map(|run| (run, self.revision())),
                layer,
                document: document.clone(),
                alive,
                latest,
            }),
            document,
            store: self.terrain_assets.clone(),
            url_resolver: None,
        })
    }
    /// Hash and reopen layer `id`'s exact recorded local inputs, as one
    /// inline terrain job (#328, `terrain.source.verify`, label "Verify
    /// terrain sources", stage `verify`, result `{"ready", "diagnostics"}`):
    /// [`snapshot_terrain_sources`](Self::snapshot_terrain_sources), its
    /// `verify` and [`finish_terrain_source_verification`](Self::finish_terrain_source_verification)
    /// in this one call, as `Engine.verify_terrain_sources` sequences them.
    /// Nothing in the document or history changes. Cancelling the job
    /// cancels `control`; a retried idempotency key returns the existing job.
    pub fn verify_terrain_sources_job(
        &mut self,
        id: &str,
        control: TerrainReadControl,
        request: crate::JobRequest,
    ) -> Result<crate::Started<TerrainSourceVerification>, SessionError> {
        Ok(
            match self.verify_terrain_sources_registered(id, control, request)? {
                crate::Started::New((_, verification)) => crate::Started::New(verification),
                crate::Started::Existing(record) => crate::Started::Existing(record),
            },
        )
    }
    /// [`verify_terrain_sources_job`](Self::verify_terrain_sources_job)
    /// with the new job's id.
    pub(crate) fn verify_terrain_sources_registered(
        &mut self,
        id: &str,
        control: TerrainReadControl,
        request: crate::JobRequest,
    ) -> Result<crate::Started<(crate::JobId, TerrainSourceVerification)>, SessionError> {
        self.verify_terrain_sources_registered_with_resolver(id, control, request, None)
    }

    pub(crate) fn verify_terrain_sources_local_registered(
        &mut self,
        id: &str,
        control: TerrainReadControl,
        request: crate::JobRequest,
    ) -> Result<crate::Started<(crate::JobId, TerrainSourceVerification)>, SessionError> {
        self.verify_terrain_sources_registered_with_resolver(
            id,
            control,
            request,
            Some(crate::terrain::local_only_url_resolver()),
        )
    }

    fn verify_terrain_sources_registered_with_resolver(
        &mut self,
        id: &str,
        control: TerrainReadControl,
        request: crate::JobRequest,
        resolver: Option<Arc<carto_data::terrain::TerrainUrlResolver>>,
    ) -> Result<crate::Started<(crate::JobId, TerrainSourceVerification)>, SessionError> {
        let cancel = control.clone();
        let mut spec = crate::JobSpec::import("terrain.source.verify", request)
            .labelled("Verify terrain sources")
            .on_cancel(move || cancel.cancel())
            .run_inline();
        spec.kind = crate::JobKind::Terrain;
        let job =
            match self.register_job_with_read_cancellation(spec, control.cancellation_token())? {
                crate::JobTicket::New(job) => job,
                crate::JobTicket::Existing(record) => return Ok(crate::Started::Existing(record)),
            };
        let cancelled = |e: SessionError| {
            if control.check_cancelled().is_err() {
                SessionError::Cancelled
            } else {
                e
            }
        };
        if let Err(e) = job.start_unless_cancelled(&|| control.check_cancelled().is_err()) {
            return Err(cancelled(e));
        }
        let job_id = job.id().clone();
        job.progress("verify", 0, None);
        let result = self
            .snapshot_terrain_sources(id)
            .and_then(|check| {
                let check = match resolver {
                    Some(resolver) => check.with_url_resolver(resolver),
                    None => check,
                };
                check.verify(&control)
            })
            .and_then(|result| self.finish_terrain_source_verification(result))
            .map_err(cancelled);
        let value = result
            .as_ref()
            .ok()
            .map(|v| serde_json::json!({ "ready": v.ready, "diagnostics": v.diagnostics }));
        job.finish(result, Vec::new(), value)
            .map(|v| crate::Started::New((job_id, v)))
    }
    /// No Command, source revision, dirty state or history is changed. A known
    /// bad input must retire its current Final image even without a pan/draw.
    /// Success retires old preparation too: the next request reopens the exact
    /// recorded inputs rather than trusting a previously cached native handle.
    pub fn finish_terrain_source_verification(
        &mut self,
        mut result: TerrainSourceVerification,
    ) -> Result<TerrainSourceVerification, SessionError> {
        let completed = result
            .completion
            .take()
            .ok_or_else(|| fail("source verification has no live capture"))?;
        completed.lease.check()?;
        let capture = &completed.capture;
        if capture.instance != self.terrain_instance()
            || !same_source_inputs(
                &capture.document,
                &self.terrain_document(&capture.layer.to_string())?,
            )
            || !capture.latest.load(Ordering::Acquire)
        {
            return Err(fail(
                "Terrain sources changed during verification; verify the current layer again.",
            ));
        }
        // Cache/controller locking, bounded vector allocation and channel
        // preparation precede Stop/Close admission. Refusal drops this unused
        // preparation outside either gate and leaves the old runtime intact.
        let controller = self.terrain_scene.clone();
        let mut prepared = controller
            .as_ref()
            .map(|controller| {
                controller.prepare_verified_sources(
                    &self.project,
                    capture.layer,
                    result.diagnostics.first().map(String::as_str),
                    completed.failed_dependency.as_ref(),
                )
            })
            .transpose()?;
        #[cfg(test)]
        if let Some(gate) = self.terrain_job_before_publication.take() {
            gate.hold();
        }
        let published = self.publish_captured_runtime_state(
            &capture.owner,
            capture
                .agent
                .as_ref()
                .map(|(run, revision)| (run, *revision)),
            || {
                completed.lease.check()?;
                capture.latest.store(false, Ordering::Release);
                Ok(prepared.take().map(|prepared| prepared.publish()))
            },
        )?;
        if let Some(published) = published {
            published.finish();
        }
        Ok(result)
    }
}
/// Retains the coherent managed root while the native prepared snapshot is in use.
pub(crate) struct PreparedTerrainSources {
    pub sources: PreparedElevationSources,
    _store: TerrainAssetStore,
    _root: Arc<tempfile::TempDir>,
}
impl TerrainSourceCheck {
    /// Source authority for this worker only; never serialized as document state.
    pub fn with_url_resolver(
        mut self,
        resolver: Arc<carto_data::terrain::TerrainUrlResolver>,
    ) -> Self {
        self.url_resolver = Some(resolver);
        self
    }

    pub(crate) fn new(
        document: carto_core::terrain::TerrainDocument,
        store: TerrainAssetStore,
    ) -> Self {
        Self {
            document,
            store,
            capture: None,
            url_resolver: None,
        }
    }
    pub(crate) fn prepare(
        &self,
        control: &TerrainReadControl,
    ) -> Result<PreparedTerrainSources, SessionError> {
        self.prepare_observed(control, &mut None)
    }
    fn prepare_observed(
        &self,
        control: &TerrainReadControl,
        failure: &mut Option<TerrainInputIdentity>,
    ) -> Result<PreparedTerrainSources, SessionError> {
        check(control)?;
        let store =
            self.store
                .materialize_observed(&self.document.managed_files, control, failure)?;
        let root = store.root()?;
        let resolver = TerrainResolver {
            package_dir: Some(root.path().to_path_buf()),
            url_resolver: self.url_resolver.clone(),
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
        let sources = carto_data::terrain::reopen_elevation_sources_detailed(
            &self.document.sources,
            &processing.grid,
            preprocessing,
            &resolver,
            control,
        )
        .map_err(|error| {
            *failure = error.dependency;
            SessionError::Terrain(error.error)
        })?;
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
        let lease = self
            .capture
            .as_ref()
            .map(|capture| {
                if !capture.latest.load(Ordering::Acquire) {
                    return Err(SessionError::Cancelled);
                }
                capture.alive.register(control)
            })
            .transpose()?;
        let mut failed_dependency = None;
        let result = self.prepare_observed(control, &mut failed_dependency);
        check(control)?;
        if let Some(lease) = &lease {
            lease.check()?;
        }
        // Cancellation, budget exhaustion and staging/I/O failures do not prove
        // that a recorded input is invalid. Preserve their typed failure; never
        // quarantine a good Final image merely because verification lacked RAM.
        let diagnostics = match result {
            Ok(_) => Vec::new(),
            Err(SessionError::Terrain(
                error @ (TerrainReadError::InvalidSource(_) | TerrainReadError::SourceChanged(_)),
            )) => vec![error.to_string()],
            Err(error) => return Err(error),
        };
        let completion = self.capture.zip(lease).map(|(capture, lease)| {
            Arc::new(VerificationCompletion {
                capture,
                lease,
                failed_dependency,
            })
        });
        Ok(TerrainSourceVerification {
            ready: diagnostics.is_empty(),
            diagnostics,
            completion,
        })
    }
}
