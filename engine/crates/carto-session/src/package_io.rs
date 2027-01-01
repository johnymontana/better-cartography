//! Bounded package content I/O. AppKit owns its final replacement; CLI uses the
//! same immutable content object with an atomic directory exchange on macOS.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use carto_core::package::{self, Manifest};
use carto_core::terrain::ManagedTerrainFile;
use carto_core::{Assets, Layer, LayerKind, Project, VectorSource};
use carto_data::Database;
use carto_terrain::TerrainReadControl;

use crate::terrain_assets::{
    ManagedAssetLease, TerrainAssetStore, check, contained, copy_verified, fail, io,
};
use crate::{DataVersion, Session, SessionError};

mod compatibility;
use compatibility::PackageHeader;
pub use compatibility::{CompatibilityStatus, PackageCompatibility, StampState};

const MAX_JSON: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_SMALL_ASSETS: u64 = 64 * 1024 * 1024;
const MAX_TREE_ENTRIES: usize = 100_000;
const MAX_TREE_DEPTH: usize = 64;

/// Measure an edited candidate using the same pretty encoding as Project::to_json.
/// Stop at the package limit without allocating an expanded JSON string. Reserve
/// the parent identity and revision digits for both the edit and a subsequent
/// Save As, which can be the first write of an untitled document.
pub(crate) fn fits_after_import(candidate: Project) -> Result<bool, SessionError> {
    fits_metadata_limit(candidate, MAX_JSON)
}

fn fits_metadata_limit(mut candidate: Project, limit: u64) -> Result<bool, SessionError> {
    candidate.revision = candidate.revision.saturating_add(2);
    candidate.parent_document_id = Some(candidate.document_id);
    candidate.document_id = carto_core::DocumentId::new();

    struct Budget(u64);
    impl Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let Some(left) = self.0.checked_sub(bytes.len() as u64) else {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            };
            self.0 = left;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    match serde_json::to_writer_pretty(Budget(limit), &candidate) {
        Ok(()) => Ok(true),
        Err(e) if e.io_error_kind() == Some(std::io::ErrorKind::FileTooLarge) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn inventory(project: &Project) -> Result<Vec<ManagedTerrainFile>, SessionError> {
    fn visit(
        layers: &[Layer],
        files: &mut BTreeMap<String, ManagedTerrainFile>,
    ) -> Result<(), SessionError> {
        for layer in layers {
            match &layer.kind {
                LayerKind::Terrain { document } => {
                    for file in &document.managed_files {
                        if let Some(old) = files.insert(file.path.clone(), file.clone())
                            && old != *file
                        {
                            return Err(fail(
                                "terrain layers disagree about a managed file identity",
                            ));
                        }
                    }
                }
                LayerKind::Vector {
                    source:
                        VectorSource::Table {
                            derived: Some(derived),
                            ..
                        },
                    ..
                } => {
                    for file in &derived.input.managed_files {
                        if let Some(old) = files.insert(file.path.clone(), file.clone())
                            && old != *file
                        {
                            return Err(fail(
                                "derived terrain layers disagree about a managed file identity",
                            ));
                        }
                    }
                }
                LayerKind::Group { children } => visit(children, files)?,
                // A catalog imagery composite (#347), `assets/rasters/`.
                LayerKind::Raster { source, .. } => {
                    if let Some(file) = source.managed_file()
                        && let Some(old) = files.insert(file.path.clone(), file.clone())
                        && old != *file
                    {
                        return Err(fail("raster layers disagree about a managed file identity"));
                    }
                }
                _ => {}
            }
            // A catalog layer's source files pinned by Prepare Offline
            // (#359). A record this build cannot read pins nothing it knows
            // of; `Session::layer_source` reports it.
            if let Some(snapshot) = crate::layer_source::package_source(layer)? {
                for copy in snapshot
                    .resolved_assets
                    .iter()
                    .filter_map(|a| a.pinned.as_ref())
                {
                    let file = crate::offline::pinned_file(copy);
                    if let Some(old) = files.insert(file.path.clone(), file.clone())
                        && old != file
                    {
                        return Err(fail(
                            "catalog layers disagree about a pinned source file identity",
                        ));
                    }
                }
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    visit(&project.layers, &mut files)?;
    Ok(files.into_values().collect())
}
fn working_copy_root() -> PathBuf {
    carto_terrain::process_resources()
        .working_copy_root
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(tempfile::env::temp_dir)
}

fn control() -> TerrainReadControl {
    TerrainReadControl::new(128 * 1024 * 1024).expect("positive package I/O budget")
}
fn read_small(path: &Path, limit: u64) -> Result<Vec<u8>, SessionError> {
    let metadata = fs::symlink_metadata(path).map_err(|e| io(path, e))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > limit {
        return Err(fail(format!(
            "{} is not a bounded regular metadata file",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| io(path, e))?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| io(path, e))?;
    if bytes.len() as u64 > limit {
        return Err(fail("package metadata exceeded its size limit"));
    }
    Ok(bytes)
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| io(path, e))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| io(path, e))
}

#[derive(Clone)]
struct PortableOrigin {
    id: carto_core::DocumentId,
    revision: u64,
    assets: Assets,
    data: Option<DataVersion>,
}

/// Captured model, asset leases and independent database connection. No file I/O
/// is required after capture while holding the engine mutex.
pub struct PackageWriteSnapshot {
    portable_tiles: Vec<(String, crate::TerrainSourceCheck)>,
    portable_origin: Option<PortableOrigin>,
    project: Project,
    assets: Assets,
    managed: Vec<ManagedAssetLease>,
    database: Option<Database>,
    version: Option<DataVersion>,
    instance: u64,
    original: Option<PathBuf>,
}
/// Database export is ready but not publishable until the session verifies the
/// originating data identity. Fields/private constructor prevent skipping that.
pub struct PreparedPackageWrite {
    contents: PackageContents,
    version: Option<DataVersion>,
    instance: u64,
}
/// Coherent immutable snapshot. Cloning/retaining it keeps its files alive even
/// after the document is edited, reverted, closed or saved elsewhere.
#[derive(Clone)]
pub struct PackageContents {
    portable_origin: Option<PortableOrigin>,
    project: Arc<Project>,
    project_json: Arc<str>,
    assets: Assets,
    managed: Vec<ManagedAssetLease>,
    database: Option<PathBuf>,
    _working: Arc<tempfile::TempDir>,
    instance: u64,
    original: Option<PathBuf>,
}
pub(crate) mod portable;
impl PackageWriteSnapshot {
    pub fn prepare(self) -> Result<PreparedPackageWrite, SessionError> {
        let portable = self.portable_origin.is_some();
        if portable {
            for (layer_name, check) in self.portable_tiles {
                check.prepare(&control()).map_err(|error| fail(format!(
                    "Layer “{layer_name}” could not reopen its recorded elevation tiles offline: {error}"
                )))?;
            }
            portable::verify_images(&self.project, &self.assets)?;
        }
        let json = self.project.to_json()?;
        if json.len() as u64 > MAX_JSON {
            return Err(fail("project metadata exceeds 32 MiB"));
        }
        let working = Arc::new(
            tempfile::Builder::new()
                .prefix("carto-package-write-")
                .tempdir_in(working_copy_root())
                .map_err(|e| fail(e.to_string()))?,
        );
        let database = if let Some(db) = self.database {
            let path = working.path().join(package::DATABASE_FILE);
            db.copy_to_file(&path)?;
            // The exported copy excludes inactive historical generations. The
            // live private DB keeps them for Undo/Redo and in-flight readers.
            carto_data::derived_vector::prune_unreferenced_generations(
                &Database::open(&path)?,
                &crate::derived_terrain::referenced_generation_tables(&self.project),
            )?;
            Some(path)
        } else {
            None
        };
        Ok(PreparedPackageWrite {
            version: self.version,
            instance: self.instance,
            contents: PackageContents {
                portable_origin: self.portable_origin,
                project: Arc::new(self.project),
                project_json: Arc::from(json),
                assets: self.assets,
                managed: self.managed,
                database,
                _working: working,
                instance: self.instance,
                original: self.original,
            },
        })
    }
}
impl Session {
    /// Native save admission keeps its original UUID/revision until the actual
    /// writer captures metadata. Later AppKit scheduling cannot snapshot a new
    /// document which happens to use the same Engine object.
    pub fn snapshot_package_write_for_document(
        &self,
        document_id: &str,
        expected_revision: u64,
    ) -> Result<PackageWriteSnapshot, SessionError> {
        if document_id != self.document_id().to_string() {
            return Err(fail("Native save target was closed or replaced"));
        }
        self.check_revision(Some(expected_revision))?;
        self.snapshot_package_write()
    }

    /// Validate every image against the captured assets and embed permitted, verified
    /// links in a detached package. Locked artwork is preserved in the copy.
    pub fn snapshot_portable_package(
        &self,
        document_id: &str,
        revision: u64,
    ) -> Result<PackageWriteSnapshot, SessionError> {
        self.check_link_document(document_id, revision)?;
        self.require_layer_uses(
            &self.project.layers,
            None,
            crate::catalog_rights::CatalogUse::Embedding,
        )?;
        self.require_layer_uses(
            &self.project.layers,
            None,
            crate::catalog_rights::CatalogUse::Redistribution,
        )?;
        let mut snapshot = self.snapshot_package_write_for_document(document_id, revision)?;
        let mut assets = self.assets.clone();
        let mut blocked = Vec::new();
        snapshot.portable_tiles = portable::layer_dependencies(self, &mut blocked)?;
        for row in self.image_links().links {
            match crate::art::image_links::embedding_edits(&self.project, &mut assets, &row) {
                Ok(edits) => {
                    for (id, _, next) in edits {
                        snapshot
                            .project
                            .art_mut(id)
                            .expect("verified image in snapshot")
                            .kind = next;
                    }
                }
                Err(err) => blocked.push(err.to_string()),
            }
        }
        if !blocked.is_empty() {
            return Err(fail(blocked.join("\n")));
        }
        crate::art::image_links::check_package_images(&snapshot.project, &assets)?;
        snapshot.assets = assets.for_package(&snapshot.project);
        snapshot.portable_origin = Some(PortableOrigin {
            id: self.document_id(),
            revision,
            assets: self.assets.clone(),
            data: snapshot.version,
        });
        snapshot.project.parent_document_id = Some(snapshot.project.document_id);
        snapshot.project.document_id = carto_core::DocumentId::new();
        snapshot.project.revision = snapshot
            .project
            .revision
            .checked_add(1)
            .ok_or_else(|| fail("Document revision exhausted"))?;
        // The minimum reader version is recalculated after removed link metadata.
        snapshot.project.refresh_schema_version();
        Ok(snapshot)
    }

    pub fn snapshot_package_write(&self) -> Result<PackageWriteSnapshot, SessionError> {
        let epoch = self.agent_epoch.clone();
        if epoch.is_invalidated() {
            return Err(fail("Document incarnation is closed before save capture"));
        }
        // Validation and lease lookup are model-only. The native writer does
        // not block its engine for terrain byte copying or database export.
        if self.db.is_none() && contains_vectors(&self.project.layers) {
            return Err(fail("Cannot save vector layers without their data.duckdb"));
        }
        self.project
            .validate_terrain_storage()
            .map_err(|e| fail(e.to_string()))?;
        // A pinned source file (#359) that is not in the store (its package
        // copy was missing on open) is left out rather than failing the
        // save: the layer's data is its working copy, and the readiness
        // report names the file as missing_in_package.
        let (sources, terrain): (Vec<_>, Vec<_>) = inventory(&self.project)?
            .into_iter()
            .partition(|f| f.path.starts_with("assets/sources/"));
        let mut managed = self.terrain_assets.require(&terrain)?;
        for file in sources {
            if let Ok(lease) = self.terrain_assets.require(std::slice::from_ref(&file)) {
                managed.extend(lease);
            }
        }
        let database = self.db.as_ref().map(Database::try_clone).transpose()?;
        let version = database.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        });
        let snapshot = PackageWriteSnapshot {
            portable_tiles: Vec::new(),
            portable_origin: None,
            project: self.project.clone(),
            assets: self.assets.for_package(&self.project),
            managed,
            database,
            version,
            instance: self.terrain_instance(),
            original: self.package_dir.clone(),
        };
        #[cfg(test)]
        if let Some(gate) = &self.package_snapshot_before_publication {
            gate.wait();
            gate.wait();
        }
        // Only final scalar admission uses the epoch gate. Validation, SQL,
        // clones and any rejected snapshot destructors remain outside it.
        let publication = epoch.publication();
        let closed = epoch.is_invalidated();
        drop(publication);
        if closed {
            Err(fail("Document incarnation closed before save capture"))
        } else {
            Ok(snapshot)
        }
    }
    pub fn complete_package_write(
        &self,
        prepared: PreparedPackageWrite,
    ) -> Result<PackageContents, SessionError> {
        let current = self.db.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        });
        if prepared.contents.portable_origin.is_some() {
            prepared.contents.check_portable_origin(self)?;
        }
        if self.terrain_instance() != prepared.instance || current != prepared.version {
            return Err(fail("Map data changed while preparing the save; try again"));
        }
        Ok(prepared.contents)
    }
    /// Record successful publication with a short metadata-only update. A save
    /// which outlives New/Open must never relabel the replacement document.
    /// Later edits in the originating session do not invalidate its saved URL.
    pub fn record_package_write(
        &mut self,
        contents: &PackageContents,
        absolute_directory: PathBuf,
    ) -> bool {
        if self.terrain_instance() != contents.instance || !absolute_directory.is_absolute() {
            return false;
        }
        self.package_dir = Some(absolute_directory);
        // The package on disk now carries this session's identity.
        self.migrated_from_schema = None;
        true
    }
    /// Take on the identity a Save As wrote
    /// ([`PackageContents::with_new_document_identity`]) once it succeeded:
    /// as [`fork_document_identity`](Self::fork_document_identity), with
    /// the copy's id. Only the session the contents came from, still with
    /// the copy's parent as its id, adopts it; returns whether it did.
    pub fn adopt_document_identity(&mut self, contents: &PackageContents) -> bool {
        let copy = &contents.project;
        if self.terrain_instance() != contents.instance
            || copy.parent_document_id != Some(self.project.document_id)
        {
            return false;
        }
        let adopted = self.set_document_identity(copy.document_id);
        if adopted {
            // Save As wrote the copy's identity; nothing here was migrated.
            self.migrated_from_schema = None;
        }
        adopted
    }
}
impl PackageContents {
    pub(crate) fn matches_collected_assets(&self, assets: &Assets) -> bool {
        self.assets.iter().eq(assets.iter())
    }
    pub fn original_package_dir(&self) -> Option<&Path> {
        self.original.as_deref()
    }
    /// The same contents as a copy with its own identity (Save As, Save
    /// To, #496): a new document id, this one's as its parent, and the
    /// revision the fork commits ([`Session::fork_document_identity`]).
    /// Nothing in the session changes: a Save As that succeeds adopts the
    /// identity afterwards ([`Session::adopt_document_identity`]), so a
    /// failed or abandoned one leaves the open document as it was.
    pub fn with_new_document_identity(&self) -> Result<PackageContents, SessionError> {
        let mut project = (*self.project).clone();
        project.parent_document_id = Some(project.document_id);
        project.document_id = carto_core::DocumentId::new();
        project.revision += 1;
        let json = project.to_json()?;
        if json.len() as u64 > MAX_JSON {
            return Err(fail("project metadata exceeds 32 MiB"));
        }
        Ok(PackageContents {
            project: Arc::new(project),
            project_json: Arc::from(json),
            ..self.clone()
        })
    }
    pub fn project(&self) -> &Project {
        &self.project
    }
    /// Write to AppKit's supplied candidate URL. This does not rename a final
    /// package, access the session, or change a document's fileURL/change count.
    pub fn write_contents(
        &self,
        destination: &Path,
        original: Option<&Path>,
    ) -> Result<Manifest, SessionError> {
        self.write_contents_with_control(destination, original, &control())
    }
    pub fn write_contents_with_control(
        &self,
        destination: &Path,
        original: Option<&Path>,
        control: &TerrainReadControl,
    ) -> Result<Manifest, SessionError> {
        check(control)?;
        if destination.exists() {
            let meta = fs::symlink_metadata(destination).map_err(|e| io(destination, e))?;
            if !meta.is_dir()
                || meta.file_type().is_symlink()
                || fs::read_dir(destination)
                    .map_err(|e| io(destination, e))?
                    .next()
                    .is_some()
            {
                return Err(fail(
                    "package content destination must be a new or empty directory",
                ));
            }
        } else {
            fs::create_dir(destination).map_err(|e| io(destination, e))?;
        }
        for name in [package::ASSETS_DIR, package::CACHE_DIR] {
            let path = destination.join(name);
            fs::create_dir(&path).map_err(|e| io(&path, e))?;
        }
        if let Some(original) = original.filter(|p| p.exists()) {
            let root = fs::canonicalize(original).map_err(|e| io(original, e))?;
            if fs::canonicalize(destination).map_err(|e| io(destination, e))? == root {
                return Err(fail("package candidate must differ from its original"));
            }
            TreeCopy {
                root: &root,
                destination,
                assets: &self.assets,
                control,
                visited: 0,
            }
            .copy(&root, 0)?;
        }
        for (name, asset) in self.assets.iter() {
            let path = destination.join(package::ASSETS_DIR).join(name);
            write_new(&path, &asset.bytes)?;
        }
        for lease in &self.managed {
            check(control)?;
            let path = contained(destination, Path::new(&lease.descriptor().path))?;
            fs::create_dir_all(path.parent().expect("managed path parent"))
                .map_err(|e| io(&path, e))?;
            copy_verified(lease.path(), &path, Some(lease.descriptor()), control)?;
        }
        let database = self
            .database
            .as_ref()
            .map(|db| copy_verified(db, &destination.join(package::DATABASE_FILE), None, control))
            .transpose()?;
        let mut manifest = original
            .and_then(|p| read_small(&p.join(package::MANIFEST_FILE), 64 * 1024).ok())
            .and_then(|b| serde_json::from_slice::<Manifest>(&b).ok())
            .unwrap_or_default();
        let current = Manifest::new();
        manifest.schema_version = self.project.schema_version;
        manifest.engine_version = current.engine_version;
        manifest.modified = current.modified;
        manifest.consistency = Some(package::Consistency::new(
            self.project.revision,
            self.project_json.as_bytes(),
            database,
        )?);
        write_new(
            &destination.join(package::PROJECT_FILE),
            self.project_json.as_bytes(),
        )?;
        write_new(
            &destination.join(package::MANIFEST_FILE),
            manifest.to_json()?.as_bytes(),
        )?;
        check(control)?;
        File::open(destination)
            .and_then(|f| f.sync_all())
            .map_err(|e| io(destination, e))?;
        Ok(manifest)
    }
    /// Export the captured portable copy to a fresh sibling, never into the
    /// open document's package. Resolving the parent also catches symlink aliases.
    pub fn write_portable_new(&self, destination: &Path) -> Result<Manifest, SessionError> {
        self.write_portable_new_checked(destination, || Ok(()))
    }
    /// Revalidate the source document and observations after private disk
    /// staging, immediately before issuing the new-file publication.
    pub fn check_portable_origin(&self, session: &Session) -> Result<(), SessionError> {
        let origin = self
            .portable_origin
            .as_ref()
            .ok_or_else(|| fail("This snapshot was not prepared as a portable copy"))?;
        session.check_link_document(&origin.id.to_string(), origin.revision)?;
        let current = session.db.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: session.data_revision,
        });
        if current != origin.data {
            return Err(fail(
                "Map data changed while staging the portable copy. Try again.",
            ));
        }
        session.check_image_link_instance(self.instance)?;
        if !session.assets.same(&origin.assets) {
            return Err(fail(
                "The document or linked source observations changed while preparing the portable copy",
            ));
        }
        Ok(())
    }

    pub fn write_portable_new_checked(
        &self,
        destination: &Path,
        issue: impl FnOnce() -> Result<(), SessionError>,
    ) -> Result<Manifest, SessionError> {
        self.write_portable_verified(destination, |_| issue())
            .map(|(manifest, ())| manifest)
    }
    /// Reopen and verify the staged directory before admission. An error at
    /// either step discards only private staging and never replaces a file.
    pub(crate) fn write_portable_verified<T>(
        &self,
        destination: &Path,
        verify_and_issue: impl FnOnce(&Path) -> Result<T, SessionError>,
    ) -> Result<(Manifest, T), SessionError> {
        if self.portable_origin.is_none() {
            return Err(fail("This snapshot was not prepared as a portable copy"));
        }
        if !destination.is_absolute() {
            return Err(fail("A portable copy needs an absolute destination"));
        }
        if let Some(original) = &self.original {
            let parent = destination
                .parent()
                .ok_or_else(|| fail("Invalid portable destination"))?;
            if fs::canonicalize(parent)
                .map_err(|e| io(parent, e))?
                .starts_with(fs::canonicalize(original).map_err(|e| io(original, e))?)
            {
                return Err(fail("Choose a destination outside the working package"));
            }
        }
        self.write_atomic_new_checked(destination, verify_and_issue)
    }
    /// Trusted harness artifact publication. Never replace an existing target,
    /// including one created after the prepared absence proof was captured.
    pub fn write_atomic_new(&self, destination: &Path) -> Result<Manifest, SessionError> {
        self.write_atomic_new_checked(destination, |_| Ok(()))
            .map(|(manifest, ())| manifest)
    }

    fn write_atomic_new_checked<T>(
        &self,
        destination: &Path,
        verify_and_issue: impl FnOnce(&Path) -> Result<T, SessionError>,
    ) -> Result<(Manifest, T), SessionError> {
        let mut stage = crate::publication::PublicationStage::new_absent(destination)?;
        let manifest = self.write_contents(stage.candidate(), None)?;
        let result = verify_and_issue(stage.candidate())?;
        stage.mark_issued();
        stage.publish().map_err(|failure| {
            if failure.published {
                fail(format!(
                    "New package publication has uncertain effects: {}; recovery {:?}",
                    failure.error, failure.recovery_directory
                ))
            } else {
                failure.error
            }
        })?;
        Ok((manifest, result))
    }
    pub fn write_atomic(
        &self,
        destination: &Path,
        original: Option<&Path>,
    ) -> Result<Manifest, SessionError> {
        let mut stage = crate::publication::PublicationStage::new(destination)?;
        let manifest = self.write_contents(stage.candidate(), original)?;
        stage.mark_issued();
        stage.publish().map_err(|failure| {
            if failure.published {
                fail(format!("Package publication completed but durability is uncertain: {}; retained recovery at {:?}. Inspect the destination before retrying",failure.error,failure.recovery_directory))
            } else { failure.error }
        })?;
        Ok(manifest)
    }
}
pub(crate) fn exchange(candidate: &Path, destination: &Path) -> Result<(), SessionError> {
    // Darwin's atomic swap exists on every Apple platform (macOS 10.12,
    // iOS 10.0), so an iOS host replaces an existing package the same way.
    #[cfg(target_vendor = "apple")]
    {
        use std::os::unix::ffi::OsStrExt;
        let a = std::ffi::CString::new(candidate.as_os_str().as_bytes())
            .map_err(|_| fail("invalid candidate path"))?;
        let b = std::ffi::CString::new(destination.as_os_str().as_bytes())
            .map_err(|_| fail("invalid destination path"))?;
        // Atomic exchange keeps the original reachable if the operation fails.
        if unsafe {
            libc::renameatx_np(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_SWAP,
            )
        } != 0
        {
            return Err(io(destination, std::io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (candidate, destination);
        Err(fail(
            "atomic replacement of an existing package requires the macOS document writer",
        ))
    }
}
struct TreeCopy<'a> {
    root: &'a Path,
    destination: &'a Path,
    assets: &'a Assets,
    control: &'a TerrainReadControl,
    visited: usize,
}
impl TreeCopy<'_> {
    fn copy(&mut self, source: &Path, depth: usize) -> Result<(), SessionError> {
        if depth > MAX_TREE_DEPTH {
            return Err(fail("package directory depth exceeds 64"));
        }
        for entry in fs::read_dir(source).map_err(|e| io(source, e))? {
            check(self.control)?;
            let entry = entry.map_err(|e| io(source, e))?;
            self.visited += 1;
            if self.visited > MAX_TREE_ENTRIES {
                return Err(fail("package directory contains too many entries"));
            }
            let path = entry.path();
            let relative = path
                .strip_prefix(self.root)
                .map_err(|_| fail("invalid package entry"))?;
            if depth == 0
                && [
                    package::PROJECT_FILE,
                    package::MANIFEST_FILE,
                    package::DATABASE_FILE,
                ]
                .iter()
                .any(|n| relative == Path::new(n))
            {
                continue;
            }
            // Managed files are written from the inventory's leases, so a
            // file Undo released is not carried over from the original.
            if relative == Path::new("assets/terrain")
                || relative == Path::new("assets/sources")
                || relative == Path::new("assets/rasters")
            {
                continue;
            }
            if relative.parent() == Some(Path::new(package::ASSETS_DIR))
                && relative
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| self.assets.owns_package_name(n))
            {
                continue;
            }
            let cached = relative.starts_with(package::CACHE_DIR);
            let result = (|| {
                let path = contained(self.root, relative)?;
                let target = contained(self.destination, relative)?;
                let ty = entry.file_type().map_err(|e| io(&path, e))?;
                if ty.is_dir() {
                    fs::create_dir_all(&target).map_err(|e| io(&target, e))?;
                    self.copy(&path, depth + 1)?;
                } else if ty.is_file() {
                    #[cfg(test)]
                    if cached {
                        CACHE_COPY_HOOK.with(|hook| {
                            if let Some(callback) = hook.borrow_mut().take() {
                                callback(&path);
                            }
                        });
                    }
                    copy_verified(&path, &target, None, self.control)?;
                } else {
                    return Err(fail(
                        "package contains a symbolic link or unsupported special file",
                    ));
                }
                Ok(())
            })();
            if cached && result.is_err() {
                // Derived caches may be written concurrently; a stable file is
                // retained, but a missing/raced file must not make Save fail.
                // copy_verified removes partial targets before returning.
                check(self.control)?;
                continue;
            }
            result?;
        }
        Ok(())
    }
}
#[cfg(test)]
type CacheCopyHook = Option<Box<dyn FnOnce(&Path)>>;
#[cfg(test)]
thread_local! {static CACHE_COPY_HOOK: std::cell::RefCell<CacheCopyHook> = const {std::cell::RefCell::new(None)};}

/// A CLI edit can take minutes between opening a document and staging its
/// replacement. Keep the directory alive to detect atomic exchanges, and
/// compare the exact, pre-migration project bytes for in-place edits.
pub(crate) struct CliOrigin {
    directory: File,
    lexical: PathBuf,
    project_hash: [u8; 32],
}

impl CliOrigin {
    fn open_directory(path: &Path) -> Result<File, SessionError> {
        use std::os::unix::fs::OpenOptionsExt;
        File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)
            .map_err(|e| io(path, e))
    }

    fn pin(directory: File, lexical: PathBuf, project: &[u8]) -> Box<Self> {
        use sha2::Digest;
        Box::new(Self {
            directory,
            lexical,
            project_hash: sha2::Sha256::digest(project).into(),
        })
    }

    fn stale() -> SessionError {
        fail("The package changed on disk. Reopen it and review the changes before retrying.")
    }

    fn verify_directory(&self, path: &Path) -> Result<(), SessionError> {
        use std::os::unix::fs::MetadataExt;
        let opened = self.directory.metadata().map_err(|e| io(path, e))?;
        let current = fs::metadata(path).map_err(|_| Self::stale())?;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return Err(Self::stale());
        }
        Ok(())
    }

    /// Hold an advisory lock on the existing project file through publication,
    /// never during acquisition. The stage checks the whole destination again.
    fn lock_current(&self, path: &Path) -> Result<File, SessionError> {
        use sha2::Digest;
        use std::os::unix::fs::OpenOptionsExt;
        let project = path.join(package::PROJECT_FILE);
        let lock = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&project)
            .map_err(|_| Self::stale())?;
        if !lock.metadata().map_err(|e| io(&project, e))?.is_file() {
            return Err(Self::stale());
        }
        lock.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => fail(
                "Cannot lock the package for saving. Another writer is active. Reopen and retry.",
            ),
            fs::TryLockError::Error(error) => io(&project, error),
        })?;
        self.verify_directory(path)?;
        let bytes = read_small(&project, MAX_JSON)?;
        let digest: [u8; 32] = sha2::Sha256::digest(&bytes).into();
        if digest != self.project_hash {
            return Err(Self::stale());
        }
        Ok(lock)
    }
}

/// An independently read package. The live session is untouched until this
/// finishes; nested terrain files/database stay file-backed in private storage.
pub struct PreparedPackageRead {
    project: Project,
    assets: Assets,
    store: TerrainAssetStore,
    database: Option<PathBuf>,
    working: Arc<tempfile::TempDir>,
    original: PathBuf,
    cli_origin: Option<Box<CliOrigin>>,
    diagnostics: Vec<String>,
    migrated_from_schema: Option<u32>,
}
impl PreparedPackageRead {
    /// Open a CLI command's existing package for in-place edits. AppKit
    /// coordinates its own saves and uses the ordinary package reader.
    pub fn open_cli(directory: &Path) -> Result<Self, SessionError> {
        let file = CliOrigin::open_directory(directory)?;
        Self::read(directory, &control(), Some(file))
    }

    pub fn open(directory: &Path) -> Result<Self, SessionError> {
        Self::open_with_control(directory, &control())
    }
    pub fn open_with_control(
        directory: &Path,
        control: &TerrainReadControl,
    ) -> Result<Self, SessionError> {
        Self::read(directory, control, None)
    }

    fn read(
        directory: &Path,
        control: &TerrainReadControl,
        cli_directory: Option<File>,
    ) -> Result<Self, SessionError> {
        let original = fs::canonicalize(directory).map_err(|e| io(directory, e))?;
        let header = PackageHeader::read(&original)?;
        let bytes = header.checked_project()?;
        let text = std::str::from_utf8(bytes).map_err(|_| fail("project.json is not UTF-8"))?;
        let project = Project::from_json(text)?;
        let migrated_from_schema = source_schema_version(text)?;
        let store = TerrainAssetStore::new();
        let mut diagnostics = Vec::new();
        for file in inventory(&project)? {
            check(control)?;
            let result = contained(&original, Path::new(&file.path))
                .and_then(|path| store.import_file(&path, Some(&file), control));
            if let Err(error) = result {
                check(control)?;
                diagnostics.push(format!("{}: {error}", file.path));
            }
        }
        let mut assets = Assets::new();
        let assetdir = contained(&original, Path::new(package::ASSETS_DIR))?;
        let mut remaining = MAX_SMALL_ASSETS;
        if assetdir.exists() {
            for entry in fs::read_dir(&assetdir).map_err(|e| io(&assetdir, e))? {
                let entry = entry.map_err(|e| io(&assetdir, e))?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if !carto_core::assets::is_plain_name(name)
                    || !entry
                        .file_type()
                        .map_err(|e| io(&entry.path(), e))?
                        .is_file()
                {
                    continue;
                }
                let bytes = read_small(&entry.path(), remaining)?;
                remaining -= bytes.len() as u64;
                assets
                    .insert(name, bytes)
                    .map_err(|e| fail(e.to_string()))?;
            }
        }
        let working = Arc::new(
            tempfile::Builder::new()
                .prefix("carto-package-read-")
                .tempdir_in(working_copy_root())
                .map_err(|e| fail(e.to_string()))?,
        );
        let (database, fingerprint) = if let Some(source) = header.database_path(&original)? {
            let path = working.path().join(package::DATABASE_FILE);
            let fingerprint = copy_verified(&source, &path, None, control)?;
            (Some(path), Some(fingerprint))
        } else {
            (None, None)
        };
        if header.stamp_state(fingerprint) == StampState::Torn {
            return Err(package::PackageError::PackageTorn.into());
        }
        if database.is_none() && contains_vectors(&project.layers) {
            return Err(fail("The map's data.duckdb is missing from the package"));
        }
        Ok(Self {
            project,
            assets,
            store,
            database,
            working,
            original,
            cli_origin: if let Some(file) = cli_directory {
                let lexical = std::path::absolute(directory).map_err(|e| io(directory, e))?;
                let origin = CliOrigin::pin(file, lexical, bytes);
                origin.verify_directory(directory)?;
                Some(origin)
            } else {
                None
            },
            diagnostics,
            migrated_from_schema,
        })
    }
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }
    pub fn into_session(self) -> Result<Session, SessionError> {
        let mut session = Session::new(self.project.name.clone());
        session.history = carto_core::command::History::new_at(self.project.revision);
        session.project = self.project;
        session.assets = self.assets;
        session.terrain_assets = self.store;
        if let Some(path) = self.database {
            session.attach_database(&path)?;
            if let Some(database) = &mut session.db {
                database.retain_directory(self.working.clone());
            }
        }
        session.package_working = Some(self.working);
        session.package_dir = Some(self.original);
        session.cli_origin = self.cli_origin;
        session.migrated_from_schema = self.migrated_from_schema;
        Ok(session)
    }
}

/// The schema a project JSON source was written in, when older than the
/// oldest schema we still write: [`Project::from_json`] migrated it and assigned the document
/// id and revision, which are not on disk (#521). Call it on text
/// `Project::from_json` accepted; that stays the single migration gate.
pub(crate) fn source_schema_version(json: &str) -> Result<Option<u32>, SessionError> {
    #[derive(serde::Deserialize)]
    struct SourceVersion {
        schema_version: u32,
    }
    let SourceVersion { schema_version } =
        serde_json::from_str(json).map_err(|e| fail(e.to_string()))?;
    Ok((schema_version < carto_core::BASE_SCHEMA_VERSION).then_some(schema_version))
}
fn contains_vectors(layers: &[Layer]) -> bool {
    layers.iter().any(|l| match &l.kind {
        LayerKind::Vector { .. } => true,
        LayerKind::Group { children } => contains_vectors(children),
        _ => false,
    })
}

pub(crate) fn open_package(directory: &Path) -> Result<Session, SessionError> {
    PreparedPackageRead::open(directory)?.into_session()
}
pub(crate) fn save_package(
    session: &mut Session,
    directory: &Path,
) -> Result<Manifest, SessionError> {
    session
        .save_package_job(directory, crate::JobRequest::default())?
        .into_new()
}

impl Session {
    /// Owned, keyed package checkpoint. The complete candidate precedes final
    /// issue admission, and the actual result is journaled separately from
    /// project History: document Undo never removes a published package.
    pub fn save_package_job(
        &mut self,
        directory: &Path,
        request: crate::JobRequest,
    ) -> Result<crate::Started<Manifest>, SessionError> {
        let saved = self.run_inline_staged(
            crate::JobSpec::export("document.package.save", request),
            |session| {
                let prepared = session.snapshot_package_write()?.prepare()?;
                let contents = session.complete_package_write(prepared)?;
                let stage = crate::publication::PublicationStage::new(directory)?;
                let absolute = stage.destination().to_path_buf();
                // Save As has its own destination basis. A missing or replaced
                // original must never be mistaken for a new Save As target.
                let lock = session
                    .cli_origin
                    .as_ref()
                    .filter(|origin| {
                        let original = contents.original_package_dir();
                        origin.lexical == absolute
                            || original == Some(absolute.as_path())
                            || fs::canonicalize(&absolute)
                                .is_ok_and(|path| original == Some(path.as_path()))
                    })
                    .map(|origin| origin.lock_current(&absolute))
                    .transpose()?;
                let original = contents
                    .original_package_dir()
                    .or_else(|| directory.exists().then_some(directory));
                let manifest = contents.write_contents(stage.candidate(), original)?;
                // An atomic exchange moves this exact directory into place.
                // Retain it only if this save succeeds.
                let next = if session.cli_origin.is_some() {
                    let file = CliOrigin::open_directory(stage.candidate())?;
                    Some(CliOrigin::pin(
                        file,
                        absolute.clone(),
                        contents.project_json.as_bytes(),
                    ))
                } else {
                    None
                };
                Ok((stage, (manifest, contents, absolute, lock, next)))
            },
            |(manifest, contents, absolute, ..)| {
                serde_json::json!({
                    "manifest":manifest,
                    "document_id":contents.project.document_id,
                    "written_revision":contents.project.revision,
                    "path":absolute,
                    "rollback_scope":"document-only"
                })
            },
            |session, (_, contents, absolute, ..)| {
                session.record_package_write(contents, absolute.clone());
            },
        )?;
        Ok(match saved {
            crate::Started::New((manifest, _, _, _lock, next)) => {
                self.cli_origin = next;
                crate::Started::New(manifest)
            }
            crate::Started::Existing(record) => crate::Started::Existing(record),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::*;
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

    #[test]
    fn cli_saves_refuse_other_writers_and_in_place_edits_and_repin_after_publish() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("map.bcarto");
        let project = path.join(package::PROJECT_FILE);
        Session::new("Original").save_package(&path).unwrap();
        let mut session = PreparedPackageRead::open_cli(&path)
            .unwrap()
            .into_session()
            .unwrap();
        session.set_crs("EPSG:3857").unwrap();
        let original = fs::read(&project).unwrap();
        let writer = File::open(&project).unwrap();
        writer.try_lock().unwrap();
        let error = session.save_package(&path).unwrap_err();
        assert!(error.to_string().contains("Cannot lock"), "{error}");
        assert_eq!(fs::read(&project).unwrap(), original);
        drop(writer);

        session.save_package(&path).unwrap();
        session.set_crs("EPSG:4326").unwrap();
        session.save_package(&path).unwrap();

        // An in-place edit can retain the document id and revision.
        let mut changed = fs::read(&project).unwrap();
        changed.push(b' ');
        fs::write(&project, &changed).unwrap();
        let error = session.save_package(&path).unwrap_err();
        assert!(error.to_string().contains("changed on disk"), "{error}");
        assert_eq!(fs::read(&project).unwrap(), changed);
    }

    #[test]
    fn cli_save_as_repins_the_copy_and_refuses_to_resurrect_it_after_removal() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("map.bcarto");
        let copy = root.path().join("copy.bcarto");
        Session::new("Original").save_package(&original).unwrap();
        let before = fs::read(original.join(package::PROJECT_FILE)).unwrap();
        let mut session = PreparedPackageRead::open_cli(&original)
            .unwrap()
            .into_session()
            .unwrap();
        session.set_crs("EPSG:3857").unwrap();
        session.save_package(&copy).unwrap();
        session.save_package(&copy).unwrap();
        assert_eq!(
            fs::read(original.join(package::PROJECT_FILE)).unwrap(),
            before
        );
        fs::rename(&copy, root.path().join("moved.bcarto")).unwrap();
        let error = session.save_package(&copy).unwrap_err();
        assert!(error.to_string().contains("changed on disk"), "{error}");
        assert!(!copy.exists());
    }

    #[test]
    fn import_budget_matches_pretty_project_bytes_including_save_as() {
        let mut project = Project::new("Δ map \"one\"");
        project.revision = 8;
        let mut copy = project.clone();
        copy.parent_document_id = Some(project.document_id);
        copy.document_id = carto_core::DocumentId::new();
        copy.revision = 10;
        let bytes = copy.to_json().unwrap().len() as u64;
        assert!(fits_metadata_limit(project.clone(), bytes).unwrap());
        assert!(!fits_metadata_limit(project, bytes - 1).unwrap());
    }

    #[test]
    fn close_refuses_late_ordinary_writer_capture_and_keeps_an_already_owned_snapshot() {
        let mut session = Session::new("Owned ordinary save");
        let already_owned = session.snapshot_package_write().unwrap();
        let lifecycle = session.agent_document_control();
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        session.package_snapshot_before_publication = Some(gate.clone());
        let worker = std::thread::spawn(move || {
            let late = session.snapshot_package_write();
            (session, late)
        });
        gate.wait();
        lifecycle.invalidate();
        gate.wait();
        let (session, late) = worker.join().unwrap();
        assert!(late.is_err());
        assert!(session.snapshot_package_write().is_err());
        let contents = session
            .complete_package_write(already_owned.prepare().unwrap())
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("actual-owned-save.bcarto");
        contents.write_atomic_new(&path).unwrap();
        let reopened = Session::open_package(&path).unwrap();
        assert_eq!(reopened.document_id(), session.document_id());
        assert_eq!(reopened.revision(), session.revision());
        assert_eq!(reopened.project.name, "Owned ordinary save");
    }

    #[test]
    fn close_wins_late_save_as_identity_adoption_without_reviving_controls_or_losing_actual_output()
    {
        let mut session = Session::new("Closed Save As source");
        let original = session.document_id();
        let revision = session.revision();
        let run = session.begin_agent_run(&original.to_string()).unwrap();
        let lifecycle = session.agent_document_control();
        let contents = session
            .complete_package_write(session.snapshot_package_write().unwrap().prepare().unwrap())
            .unwrap()
            .with_new_document_identity()
            .unwrap();
        let written_id = contents.project.document_id;
        let retained = contents.clone();
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        session.native_identity_before_publication = Some(gate.clone());
        let worker = std::thread::spawn(move || {
            let adopted = session.adopt_document_identity(&contents);
            (session, adopted)
        });
        gate.wait();
        lifecycle.invalidate();
        gate.wait();
        let (mut session, adopted) = worker.join().unwrap();
        assert!(!adopted);
        assert_eq!(session.document_id(), original);
        assert_eq!(session.revision(), revision);
        assert!(run.is_stopped());
        assert!(lifecycle.same_document(&session.agent_document_control()));
        assert!(session.agent_document_control().is_closed());
        assert!(session.begin_agent_run(&original.to_string()).is_err());
        assert_eq!(session.fork_document_identity(), original);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("actual-save-as.bcarto");
        retained.write_atomic_new(&path).unwrap();
        let reopened = Session::open_package(&path).unwrap();
        assert_eq!(reopened.document_id(), written_id);
        assert_eq!(reopened.revision(), revision + 1);
    }

    #[test]
    fn save_as_adopts_before_close_and_old_close_owner_cannot_revoke_the_copy() {
        let mut session = Session::new("Save As before Close");
        let original = session.document_id();
        let old = session.agent_document_control();
        let run = session.begin_agent_run(&original.to_string()).unwrap();
        let contents = session
            .complete_package_write(session.snapshot_package_write().unwrap().prepare().unwrap())
            .unwrap()
            .with_new_document_identity()
            .unwrap();
        assert!(session.adopt_document_identity(&contents));
        assert_eq!(session.document_id(), contents.project.document_id);
        assert_eq!(session.revision(), contents.project.revision);
        assert!(run.is_stopped());
        old.invalidate();
        assert!(!session.agent_document_control().is_closed());
        assert!(
            session
                .begin_agent_run(&session.document_id().to_string())
                .is_ok()
        );
    }

    fn terrain(session: &mut Session, path: &Path) -> String {
        terrain_with_ownership(session, path, TerrainSourceOwnership::ManagedCopy)
    }
    fn terrain_with_ownership(
        session: &mut Session,
        path: &Path,
        ownership: TerrainSourceOwnership,
    ) -> String {
        let mut dataset = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<f32, _>(path, 12, 12, 1)
            .unwrap();
        dataset
            .set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
            .unwrap();
        dataset
            .set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
            .unwrap();
        dataset
            .rasterband(1)
            .unwrap()
            .write(
                (0, 0),
                (12, 12),
                &mut Buffer::new((12, 12), vec![123.; 144]),
            )
            .unwrap();
        dataset.close().unwrap();
        let mut source = TerrainSourceRequest::linked(path.to_string_lossy());
        source.vertical_unit = Some(VerticalUnit::Metres);
        let specification = TerrainImportSpec {
            sources: vec![source],
            ownership,
            processing: TerrainGridRequest::Explicit {
                grid: ProcessingGrid {
                    crs: carto_core::Crs::Epsg { code: 2056 },
                    origin: [2_600_000., 1_200_000.],
                    resolution_m: 10.,
                    width: 12,
                    height: 12,
                },
            },
            preprocessing: TerrainPreprocessing {
                resampling: TerrainResampling::FootprintCubicV1(FootprintCubicV1 {
                    max_axis_samples: 64,
                    max_contributors: 4096,
                    max_stencil_residual_px: 0.01,
                }),
                void_fill: None,
            },
            map_scale_denominator: 25_000.,
            pipeline: None,
            parent: None,
            index: None,
        };
        let prepared = session
            .snapshot_terrain_import(specification, control())
            .unwrap()
            .prepare()
            .unwrap();
        session
            .commit_terrain_import(prepared, "Terrain")
            .unwrap()
            .id
    }

    #[test]
    fn scene_copy_opens_offline_and_cancelled_upgrade_preserves_the_legacy_package() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("elevation.tif");
        let original = temp.path().join("Tetons.bcarto");
        let copy = temp.path().join("Guide.bcarto");
        let mut session = Session::new("Tetons");
        let layer = terrain(&mut session, &source);
        session.save_package(&original).unwrap();
        drop(session);
        fs::remove_file(source).unwrap();

        let original_bytes = || {
            [package::PROJECT_FILE, package::MANIFEST_FILE]
                .map(|file| fs::read(original.join(file)).unwrap())
        };
        let before = original_bytes();
        let mut session = Session::open_package(&original).unwrap();
        let catalog = session.terrain_scenes();
        assert!(catalog.scenes.is_empty());
        assert_eq!(catalog.sources.len(), 1);
        assert_eq!(catalog.sources[0].layer_id, layer);
        assert!(!catalog.sources[0].uses_linked_files);
        assert!(catalog.edit_blocker.is_some());
        assert!(
            session
                .create_terrain_scene(&layer, "Unsafe", None, None, catalog.revision)
                .is_err()
        );
        assert_eq!(original_bytes(), before);
        let work = temp.path().join("Working.bcarto");
        let snapshot = session.snapshot_package_write().unwrap().prepare().unwrap();
        session
            .complete_package_write(snapshot)
            .unwrap()
            .with_new_document_identity()
            .unwrap()
            .write_atomic_new(&work)
            .unwrap();
        let mut session = Session::open_package(&work).unwrap();
        let catalog = session.terrain_scenes();
        assert!(catalog.edit_blocker.is_none());
        let created = session
            .create_terrain_scene(&layer, "East face", None, None, catalog.revision)
            .unwrap();
        assert_eq!(created.crop, catalog.sources[0].extent);
        assert_eq!(created.style_scale_denominator, 25_000.);
        assert!(created.source_current);
        assert!(session.project().pages.is_empty());
        let scene = session.project().scenes[0].clone();
        let snapshot = session.snapshot_package_write().unwrap().prepare().unwrap();
        let contents = session.complete_package_write(snapshot).unwrap();

        // Exercise both publication boundaries. An abandoned in-place save
        // never reaches the exchange, and a cancelled Save a Copy leaves no
        // partially readable package behind.
        {
            let stage = crate::publication::PublicationStage::new(&original).unwrap();
            contents
                .write_contents(stage.candidate(), Some(&original))
                .unwrap();
            let candidate = Session::open_package(stage.candidate()).unwrap();
            assert_eq!(
                candidate.project().scenes.as_slice(),
                std::slice::from_ref(&scene)
            );
        }
        let fork = contents;
        assert!(matches!(
            fork.write_atomic_new_checked(&copy, |_| Err::<(), _>(SessionError::Cancelled)),
            Err(SessionError::Cancelled)
        ));
        assert!(!copy.exists());
        assert_eq!(original_bytes(), before);
        let legacy = Session::open_package(&original).unwrap();
        assert!(legacy.project().scenes.is_empty());
        assert!(legacy.project().schema_version < 32);
        assert_eq!(fork.write_atomic_new(&copy).unwrap().schema_version, 32);
        assert_eq!(original_bytes(), before);
        drop(session);
        let back = Session::open_package(&copy).unwrap();
        assert_ne!(back.document_id(), legacy.document_id());
        assert_eq!(back.parent_document_id(), Some(legacy.document_id()));
        assert!(back.project().pages.is_empty());
        assert_eq!(back.project().scenes, [scene]);
        assert_eq!(back.terrain_scenes().scenes, [created]);
        assert!(
            back.snapshot_terrain_sources(&layer)
                .unwrap()
                .verify(&control())
                .unwrap()
                .ready
        );
    }

    #[test]
    fn missing_managed_scene_input_preserves_the_binding_and_prevents_reuse() {
        let temp = tempfile::tempdir().unwrap();
        let mut session = Session::new("Tetons");
        let layer = terrain(&mut session, &temp.path().join("elevation.tif"));
        let saved = session
            .create_terrain_scene(&layer, "East face", None, None, session.revision())
            .unwrap();
        let dir = temp.path().join("Guide.bcarto");
        session.save_package(&dir).unwrap();
        let asset = session.terrain_document(&layer).unwrap().managed_files[0]
            .path
            .clone();
        drop(session);
        fs::remove_file(dir.join(asset)).unwrap();
        let mut reopened = Session::open_package(&dir).unwrap();
        let catalog = reopened.terrain_scenes();
        assert!(catalog.sources.is_empty());
        assert!(!catalog.scenes[0].source_current);
        assert_eq!(catalog.scenes[0].scene_id, saved.scene_id);
        assert!(
            reopened
                .create_terrain_scene(&layer, "Invalid", None, None, catalog.revision)
                .is_err()
        );
        assert_eq!(reopened.terrain_scenes(), catalog);
        assert!(reopened.snapshot_package_write().is_err());
    }

    #[test]
    fn managed_first_save_save_as_reopen_and_undo_need_no_original_or_cache() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("height.tif");
        let mut session = Session::new("Managed");
        let id = terrain(&mut session, &source);
        let expected = session.terrain_document(&id).unwrap();
        fs::remove_file(&source).unwrap();
        session.undo().unwrap();
        assert!(session.list_layers().is_empty());
        session.redo().unwrap();
        let first = temp.path().join("first.bcarto");
        session.save_package(&first).unwrap();
        let mut reopened = Session::open_package(&first).unwrap();
        assert_eq!(reopened.terrain_document(&id).unwrap(), expected);
        let second = temp.path().join("second.bcarto");
        reopened.save_package(&second).unwrap();
        drop(reopened);
        drop(session);
        fs::remove_dir_all(first).unwrap();
        let restored = Session::open_package(&second).unwrap();
        assert_eq!(restored.terrain_document(&id).unwrap(), expected);
        let store = restored
            .terrain_assets
            .materialize(&expected.managed_files, &control())
            .unwrap();
        let root = store.root().unwrap();
        let resolver = TerrainResolver {
            package_dir: Some(root.path().into()),
            ..Default::default()
        };
        let mut wrong_grid = expected.processing.as_ref().unwrap().grid.clone();
        wrong_grid.crs = carto_core::Crs::Epsg { code: 32632 };
        assert!(
            carto_data::terrain::reopen_elevation_sources(
                &expected.sources,
                &wrong_grid,
                expected.preprocessing.as_ref().unwrap(),
                &resolver,
                &control(),
            )
            .is_err(),
            "restore must not execute the recorded operation against another CRS"
        );
        let mut wrong_band = expected.sources.clone();
        wrong_band[0].band.scale = 2.;
        assert!(
            carto_data::terrain::reopen_elevation_sources(
                &wrong_band,
                &expected.processing.as_ref().unwrap().grid,
                expected.preprocessing.as_ref().unwrap(),
                &resolver,
                &control(),
            )
            .is_err(),
            "restore must not silently reinterpret immutable raw heights"
        );
        let ready = carto_data::terrain::reopen_elevation_sources(
            &expected.sources,
            &expected.processing.as_ref().unwrap().grid,
            expected.preprocessing.as_ref().unwrap(),
            &resolver,
            &control(),
        )
        .unwrap();
        let control = control();
        let mut provider = NativeElevationProvider::open(&ready, &control).unwrap();
        let tile = provider
            .read(
                GridWindow {
                    x: 4,
                    y: 4,
                    width: 1,
                    height: 1,
                },
                &control,
            )
            .unwrap();
        assert!(tile.valid[0]);
        let TerrainValues::Elevation(values) = &tile.values else {
            panic!("elevation")
        };
        assert_eq!(values.as_slice(), [123.]);
    }
    #[test]
    fn ready_snapshot_survives_session_drop_and_model_edits_but_data_edits_refuse() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("height.tif");
        let mut session = Session::new("Snapshot");
        let id = terrain(&mut session, &source);
        let snapshot = session.snapshot_package_write().unwrap();
        session
            .set_terrain_settings(
                &id,
                TerrainSettings {
                    map_scale_denominator: 100_000.,
                },
            )
            .unwrap();
        let contents = session
            .complete_package_write(snapshot.prepare().unwrap())
            .unwrap();
        let recorded = temp.path().join("recorded.bcarto");
        assert!(session.record_package_write(&contents, recorded.clone()));
        assert_eq!(session.package_dir(), Some(recorded.as_path()));
        assert_eq!(
            session.terrain_settings(&id).unwrap().map_scale_denominator,
            100_000.
        );
        drop(session);
        fs::remove_file(source).unwrap();
        let path = temp.path().join("snapshot.bcarto");
        contents.write_contents(&path, None).unwrap();
        let saved = Session::open_package(&path).unwrap();
        assert_eq!(
            saved.terrain_settings(&id).unwrap().map_scale_denominator,
            25_000.
        );
        let mut session = Session::new("Data");
        let geo = temp.path().join("point.geojson");
        fs::write(&geo,r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[0,0]},"properties":{"v":1}}]}"#).unwrap();
        session.import_vector(&geo, None).unwrap();
        let prepared = session.snapshot_package_write().unwrap().prepare().unwrap();
        session.import_vector(&geo, Some("Other")).unwrap();
        assert!(session.complete_package_write(prepared).is_err());
    }
    #[test]
    fn immutable_snapshot_failure_keeps_previous_package_and_unknown_subtrees() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("height.tif");
        let mut session = Session::new("Atomic");
        let id = terrain(&mut session, &source);
        let path = temp.path().join("atomic.bcarto");
        session.save_package(&path).unwrap();
        fs::create_dir_all(path.join("assets/other/sub")).unwrap();
        fs::write(path.join("assets/other/sub/custom"), b"retained").unwrap();
        session.save_package(&path).unwrap();
        assert_eq!(
            fs::read(path.join("assets/other/sub/custom")).unwrap(),
            b"retained"
        );
        let old = fs::read(path.join("project.json")).unwrap();
        let contents = session
            .complete_package_write(session.snapshot_package_write().unwrap().prepare().unwrap())
            .unwrap();
        let file = session.terrain_document(&id).unwrap().managed_files[0].clone();
        let lease = session.terrain_assets.require(&[file]).unwrap().remove(0);
        fs::write(lease.path(), b"corrupt").unwrap();
        assert!(contents.write_atomic(&path, Some(&path)).is_err());
        assert_eq!(fs::read(path.join("project.json")).unwrap(), old);
        assert!(Session::open_package(&path).is_ok());
    }
    #[test]
    fn missing_managed_file_preserves_model_with_diagnostic_without_silent_save() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("height.tif");
        let mut session = Session::new("Missing");
        let id = terrain(&mut session, &source);
        let expected = session.terrain_document(&id).unwrap();
        let path = temp.path().join("missing.bcarto");
        session.save_package(&path).unwrap();
        fs::remove_file(path.join(&expected.managed_files[0].path)).unwrap();
        let read = PreparedPackageRead::open(&path).unwrap();
        assert_eq!(read.diagnostics().len(), 1);
        let restored = read.into_session().unwrap();
        assert_eq!(restored.terrain_document(&id).unwrap(), expected);
        assert!(restored.snapshot_package_write().is_err());
    }
    #[test]
    fn linked_source_verification_is_explicit_and_never_changes_model_or_history() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("linked.tif");
        let mut session = Session::new("Linked");
        let id = terrain_with_ownership(&mut session, &source, TerrainSourceOwnership::Linked);
        let document = session.terrain_document(&id).unwrap();
        let generation = session.terrain_generation();
        let original = fs::read(&source).unwrap();
        assert!(
            session
                .snapshot_terrain_sources(&id)
                .unwrap()
                .verify(&control())
                .unwrap()
                .ready
        );
        // Same length and a still-present file must not silently select a new
        // source identity/operation. Preparation's recorded hash is authoritative.
        let mut changed = original.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        fs::write(&source, &changed).unwrap();
        let check = session
            .snapshot_terrain_sources(&id)
            .unwrap()
            .verify(&control())
            .unwrap();
        assert!(!check.ready);
        assert!(!check.diagnostics.is_empty());
        fs::remove_file(&source).unwrap();
        let check = session
            .snapshot_terrain_sources(&id)
            .unwrap()
            .verify(&control())
            .unwrap();
        assert!(!check.ready);
        assert!(!check.diagnostics.is_empty());
        assert_eq!(session.terrain_document(&id).unwrap(), document);
        assert_eq!(session.terrain_generation(), generation);
        session.undo().unwrap();
        assert!(
            session.list_layers().is_empty(),
            "verification added no history entry"
        );
        session.redo().unwrap();
        assert_eq!(session.terrain_document(&id).unwrap(), document);
        fs::write(&source, original).unwrap();
        assert!(
            session
                .snapshot_terrain_sources(&id)
                .unwrap()
                .verify(&control())
                .unwrap()
                .ready
        );
    }
    #[test]
    fn first_terrain_save_then_vector_import_keeps_live_database_private() {
        let temp = tempfile::tempdir().unwrap();
        let mut session = Session::new("First save");
        terrain(&mut session, &temp.path().join("height.tif"));
        let package = temp.path().join("first.bcarto");
        session.save_package(&package).unwrap();
        assert!(!package.join(package::DATABASE_FILE).exists());
        let vector = temp.path().join("point.geojson");
        fs::write(&vector, r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[0,0]},"properties":{"v":1}}]}"#).unwrap();
        session.import_vector(&vector, None).unwrap();
        assert!(
            !package.join(package::DATABASE_FILE).exists(),
            "import must not mutate the published package"
        );
        session.save_package(&package).unwrap();
        assert_eq!(
            Session::open_package(&package).unwrap().list_layers().len(),
            2
        );
        session.undo().unwrap();
        session.save_package(&package).unwrap();
        assert_eq!(
            Session::open_package(&package).unwrap().list_layers().len(),
            1
        );
        session.redo().unwrap();
        session.save_package(&package).unwrap();
        assert_eq!(
            Session::open_package(&package).unwrap().list_layers().len(),
            2
        );
    }
    #[test]
    fn independent_database_connection_retains_private_files_after_document_close() {
        let temp = tempfile::tempdir().unwrap();
        let mut session = Session::new("Connection lease");
        let vector = temp.path().join("point.geojson");
        fs::write(&vector, r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[0,0]},"properties":{}}]}"#).unwrap();
        session.import_vector(&vector, None).unwrap();
        let package = temp.path().join("saved.bcarto");
        session.save_package(&package).unwrap();
        drop(session);
        let session = Session::open_package(&package).unwrap();
        let working = session.package_working.as_ref().unwrap().path().to_owned();
        let db = session.db.as_ref().unwrap().try_clone().unwrap();
        drop(session);
        fs::remove_dir_all(package).unwrap();
        assert!(working.exists());
        let table = db.list_tables().unwrap().remove(0).name;
        assert_eq!(db.row_count(&table).unwrap(), 1);
        drop(db);
        assert!(
            !working.exists(),
            "last connection owns the private directory lease"
        );
    }
    #[test]
    fn vector_without_database_refuses_snapshot_and_preserves_existing_package() {
        use carto_core::{VectorSource, VectorStyle};

        for nested in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let existing = temp.path().join("existing.bcarto");
            let new = temp.path().join("new.bcarto");
            let mut session = Session::new("Empty");
            session.save_package(&existing).unwrap();
            let saved_project = fs::read(existing.join("project.json")).unwrap();
            let saved_manifest = fs::read(existing.join("manifest.json")).unwrap();
            let vector = Layer::vector(
                "Missing data",
                VectorSource::Table {
                    table: "countries".into(),
                    geometry_column: "geom".into(),
                    crs: Crs::WGS84,
                    derived: None,
                },
                VectorStyle::default_polygon(),
            );
            session.project.layers = vec![if nested {
                Layer::group("Group", vec![vector])
            } else {
                vector
            }];
            let before = session.project_json().unwrap();
            let error = match session.snapshot_package_write() {
                Err(error) => error,
                Ok(_) => panic!("vector metadata without a database must not be publishable"),
            };
            assert!(error.to_string().contains("data.duckdb"));
            assert!(session.save_package(&new).is_err());
            assert!(!new.exists(), "refusal happens before creating a package");
            assert!(session.save_package(&existing).is_err());
            assert_eq!(
                fs::read(existing.join("project.json")).unwrap(),
                saved_project
            );
            assert_eq!(
                fs::read(existing.join("manifest.json")).unwrap(),
                saved_manifest
            );
            assert!(
                Session::open_package(&existing)
                    .unwrap()
                    .list_layers()
                    .is_empty()
            );
            assert_eq!(session.project_json().unwrap(), before);
            assert!(!session.can_undo());
            assert!(!session.can_redo());
        }
    }
    #[test]
    fn prepared_write_cannot_be_completed_in_another_empty_document() {
        let old = Session::new("Old");
        let prepared = old.snapshot_package_write().unwrap().prepare().unwrap();
        let replacement = Session::new("Replacement");
        assert!(replacement.complete_package_write(prepared).is_err());
    }
    #[test]
    fn stable_cache_is_copied_but_a_raced_derived_file_is_omitted() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("old.bcarto");
        let mut session = Session::new("Cache");
        session.save_package(&original).unwrap();
        fs::write(original.join("cache/stable"), b"stable").unwrap();
        let contents = session
            .complete_package_write(session.snapshot_package_write().unwrap().prepare().unwrap())
            .unwrap();
        let first = temp.path().join("first.bcarto");
        contents.write_contents(&first, Some(&original)).unwrap();
        assert_eq!(fs::read(first.join("cache/stable")).unwrap(), b"stable");
        CACHE_COPY_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(|p| fs::remove_file(p).unwrap())));
        let second = temp.path().join("second.bcarto");
        contents.write_contents(&second, Some(&original)).unwrap();
        assert!(!second.join("cache/stable").exists());
        assert!(Session::open_package(&second).is_ok());
    }
}
