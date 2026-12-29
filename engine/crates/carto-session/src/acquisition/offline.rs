//! Prepare Offline (#359, ADR 0014's retained source, CAT-06): pin the
//! exact files a catalog layer's [`SourceSnapshot::resolved_assets`] lists
//! into the project package, as one cancellable `JobKind::Import` job of
//! `catalog.offline.run` labelled "Preparing “<layer name>” offline", and
//! report every file it cannot pin. Three steps, so that no lock and no
//! History transaction is held across the network:
//!
//! 1. [`Session::begin_offline_preparation`], short and under the lock: the
//!    layer must have a readable catalog source record; its provenance and
//!    the document's identity are captured, each asset is classified
//!    ([`crate::offline`]: pinned and present, pinnable, or a gap), the
//!    credential is resolved as an acquisition's is, and the job is
//!    registered.
//! 2. [`OfflineSnapshot::prepare`], off the lock, stages in order:
//!    `resolve_assets` (a HEAD per file; the total is held to
//!    [`AcquisitionLimits::max_download_bytes`] before any body is read),
//!    `download` (byte ranges into private staging, bytes), `verify` (each
//!    file's SHA-256 and size must equal what the acquisition recorded;
//!    files) and `pin` (each file imported into a private asset store at
//!    `assets/sources/<sha256>.<ext>`; files). A 404, a different digest, a
//!    timeout or a transport failure fails the job and publishes nothing.
//! 3. [`Session::commit_offline_preparation`], under the lock: the document
//!    must be the same one and the layer must still exist with exactly the
//!    provenance captured at begin (unrelated edits are kept); the pinned
//!    files and a [`SetLayerProvenance`] recording them on the snapshot are
//!    published as one Undo step, "Prepare “<name>” Offline". When nothing
//!    new was pinned the job completes with no commit and no Undo step.
//!
//! Only a location whose authority is the current catalog descriptor's
//! `network.destination_host` is ever requested: a project file is
//! untrusted input. Any other host is a `host_not_allowed` gap and is sent
//! nothing. An asset without a recorded SHA-256 (Overture's re-encoded
//! subset) is a `no_digest` gap: a copy could not be verified as the same
//! file. The layer's working copy is in the project either way.
//!
//! The stage hook ([`AcquisitionOptions::stage_hook`]) is called with
//! [`Stage::ResolveRelease`] for `resolve_assets`, [`Stage::Download`],
//! [`Stage::Verify`], [`Stage::ClipWrite`] for `pin` and
//! [`Stage::AddLayer`] at the commit.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use carto_catalog::{CredentialRef, GeographicBounds, PinnedCopy, SourceSnapshot, Stage};
use carto_core::command::SetLayerProvenance;
use carto_core::terrain::ManagedTerrainFile;
use carto_core::{LayerId, LayerSource};
use serde::{Deserialize, Serialize};

use super::pinned_files::{Client, Fetch, Probe, file_name};
use super::runner::{StageContext, without_query};
use super::{AcquisitionFailure, AcquisitionOptions, Basis, CancellableSleep, Sleeper, problem};
use crate::jobs::{JobRequest, JobSpec, JobTicket, Started};
use crate::offline::{AssetPlan, OfflineGap, OfflineState, pinned_path};
use crate::terrain::TerrainReadControl;
use crate::{JobHandle, JobId, Session, SessionError, TerrainAssetStore};

/// The capability row and job operation id.
pub const OFFLINE_OPERATION: &str = "catalog.offline.run";

/// The copy budget of the private asset store's imports.
const PIN_BUDGET: u64 = 16 * 1024 * 1024;

/// One file pinned by a preparation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedAssetReport {
    pub location: String,
    /// `assets/sources/<sha256>.<ext>`, relative to the package.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// A finished preparation: the job's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OfflineOutcome {
    pub job_id: JobId,
    pub layer_id: String,
    /// Pinned by this job; empty when everything pinnable already was.
    pub pinned: Vec<PinnedAssetReport>,
    /// The checksum of the stored display image, never of unvisited tiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_image_sha256: Option<String>,
    /// Verified locally against the acquisition receipt, independent of
    /// the availability of any original publisher files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_subset_sha256: Option<String>,
    /// Files that were already pinned and present.
    pub already_pinned: usize,
    /// Files that cannot be pinned, and why.
    pub gaps: Vec<OfflineGap>,
    /// The layer's delivered area (lon/lat), as its snapshot records it.
    pub covered_area: Option<GeographicBounds>,
}

/// A file to fetch: its index in `resolved_assets`, location and identity.
struct Wanted {
    index: usize,
    location: String,
    sha256: String,
    bytes: Option<u64>,
}

/// A registered preparation, ready to run off the lock.
pub struct OfflineSnapshot {
    job: JobHandle,
    cancel: Arc<AtomicBool>,
    layer: LayerId,
    layer_name: String,
    provenance: Option<LayerSource>,
    snapshot: SourceSnapshot,
    image: Option<crate::terrain_assets::ManagedAssetLease>,
    wanted: Vec<Wanted>,
    subset: Option<(carto_data::DatabaseReadCapture, String, String)>,
    already_pinned: usize,
    gaps: Vec<OfflineGap>,
    credential_ref: CredentialRef,
    credential: Option<crate::Secret>,
    host: String,
    options: AcquisitionOptions,
    basis: Basis,
}

impl std::fmt::Debug for OfflineSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfflineSnapshot")
            .field("job", self.job.id())
            .field("layer", &self.layer)
            .field("credential", &self.credential)
            .finish_non_exhaustive()
    }
}

/// Verified copies in a private store, not yet published. Dropping it
/// publishes nothing and ends the job.
pub struct PreparedOffline {
    job: JobHandle,
    cancel: Arc<AtomicBool>,
    layer: LayerId,
    layer_name: String,
    provenance: Option<LayerSource>,
    snapshot: SourceSnapshot,
    verified_image_sha256: Option<String>,
    /// (index in `resolved_assets`, the pinned file, its location).
    pinned: Vec<(usize, ManagedTerrainFile, String)>,
    already_pinned: usize,
    gaps: Vec<OfflineGap>,
    store: TerrainAssetStore,
    hook: Option<Arc<dyn Fn(Stage) + Send + Sync>>,
    basis: Basis,
}

/// Why a layer cannot be prepared: its readiness, in words.
fn unsupported(session: &Session, layer: &carto_core::Layer) -> SessionError {
    let readiness = session.layer_readiness(layer);
    let why = match &readiness.state {
        OfflineState::Offline => "its data is already in the project".to_string(),
        OfflineState::NeedsNetwork { reason, owner, .. } => match owner {
            Some(owner) => format!("it needs the network ({reason}; {owner})"),
            None => format!("it needs the network ({reason})"),
        },
        OfflineState::Unknown { reason } => reason.clone(),
    };
    problem(
        "/layer_id",
        "unsupported",
        format!(
            "“{}” was not added from the catalog, so it has no source files to pin: {why}",
            layer.name
        ),
    )
}

impl Session {
    /// Ask every live `catalog.offline.run` job to stop, as Cancel does.
    /// Called with [`cancel_acquisitions`](Self::cancel_acquisitions) when
    /// the document closes. Returns how many jobs were asked.
    pub fn cancel_offline_preparations(&self) -> usize {
        let live: Vec<String> = self
            .jobs
            .list()
            .into_iter()
            .filter(|r| {
                r.operation_id.as_deref() == Some(OFFLINE_OPERATION) && !r.state.is_terminal()
            })
            .map(|r| r.id.to_string())
            .collect();
        live.iter()
            .filter(|id| self.jobs.cancel(id).unwrap_or(false))
            .count()
    }

    /// Check layer `layer_id` and register its preparation; see the module
    /// documentation. A retried idempotency key returns the recorded job.
    pub fn begin_offline_preparation(
        &self,
        layer_id: &str,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<OfflineSnapshot>, SessionError> {
        self.begin_offline_job(layer_id, request, options, false)
    }

    fn begin_offline_job(
        &self,
        layer_id: &str,
        request: JobRequest,
        options: AcquisitionOptions,
        inline: bool,
    ) -> Result<Started<OfflineSnapshot>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        let id = self.existing_layer(layer_id)?;
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?;
        let Some(LayerSource::Catalog { snapshot: value }) = &layer.source else {
            return Err(unsupported(self, layer));
        };
        let snapshot = SourceSnapshot::from_stored(value).map_err(|e| {
            problem(
                "/layer_id",
                "unsupported",
                format!(
                    "“{}”'s source record is not readable by this build: {e}",
                    layer.name
                ),
            )
        })?;
        // Only a managed package raster can be verified locally. A live
        // display reference has no working copy and grants no tile caching.
        let image = match &snapshot.ogc_imagery {
            Some(delivery)
                if delivery.plan.storage.mode
                    == carto_catalog::OgcImageryStorageMode::Materialize =>
            {
                let carto_core::LayerKind::Raster {
                    source:
                        carto_core::RasterSource::File {
                            managed: Some(file),
                            ..
                        },
                    ..
                } = &layer.kind
                else {
                    return Err(problem(
                        "/layer_id",
                        "missing_target",
                        "Missing managed display image",
                    ));
                };
                Some(
                    self.terrain_assets
                        .require(std::slice::from_ref(file))?
                        .pop()
                        .ok_or_else(|| {
                            problem("/layer_id", "missing_target", "No local image to verify")
                        })?,
                )
            }
            _ => None,
        };
        let subset = if snapshot.overture.is_some() {
            let (table, geometry, _) = self.layer_table(layer_id)?;
            let db = self.database().ok_or(AcquisitionFailure::NoFeatures)?;
            Some((
                db.capture_read_snapshot()?,
                table.to_owned(),
                geometry.to_owned(),
            ))
        } else {
            None
        };
        let mut wanted = Vec::new();
        let mut gaps = Vec::new();
        let mut already_pinned = 0;
        for (index, plan) in self.asset_plans(&snapshot).into_iter().enumerate() {
            match plan {
                AssetPlan::Pinned(_) => already_pinned += 1,
                AssetPlan::Pinnable {
                    location,
                    sha256,
                    bytes,
                    ..
                } => wanted.push(Wanted {
                    index,
                    location,
                    sha256: sha256.to_ascii_lowercase(),
                    bytes,
                }),
                AssetPlan::Gap(gap) => gaps.push(gap),
            }
        }
        if !wanted.is_empty() {
            self.require_snapshot_use(&snapshot, crate::catalog_rights::CatalogUse::Caching)?;
        }
        let descriptor = self.catalog().describe(&snapshot.dataset_id).cloned();
        // A key is resolved only when a file will be requested, and only
        // for the descriptor's declared host (`StageContext::bearer_for`).
        let credential = match (&descriptor, wanted.is_empty()) {
            (Some(descriptor), false) => self.credential_for(&snapshot.credential, descriptor)?,
            _ => None,
        };
        let host = descriptor
            .map(|d| d.network.destination_host)
            .unwrap_or_default();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let mut spec = JobSpec::import(OFFLINE_OPERATION, request)
            .labelled(format!("Preparing “{}” offline", layer.name))
            .for_layer(id)
            .on_cancel(move || flag.store(true, Ordering::Release));
        if inline {
            spec = spec.run_inline();
        }
        let job = match self.register_job_with_read_cancellation(spec, &cancel)? {
            JobTicket::New(handle) => handle,
            JobTicket::Existing(record) => return Ok(Started::Existing(record)),
        };
        Ok(Started::New(OfflineSnapshot {
            job,
            cancel,
            layer: id,
            layer_name: layer.name.clone(),
            provenance: layer.source.clone(),
            credential_ref: snapshot.credential.clone(),
            image,
            snapshot,
            subset,
            wanted,
            already_pinned,
            gaps,
            credential,
            host,
            options,
            basis: Basis {
                document_id: self.document_id(),
                instance: self.terrain_instance(),
            },
        }))
    }

    /// Publish a prepared preparation; see the module documentation.
    pub fn commit_offline_preparation(
        &mut self,
        prepared: PreparedOffline,
    ) -> Result<OfflineOutcome, SessionError> {
        let PreparedOffline {
            job,
            cancel,
            layer,
            layer_name,
            provenance,
            mut snapshot,
            verified_image_sha256,
            pinned,
            already_pinned,
            gaps,
            store,
            hook,
            basis,
        } = prepared;
        if let Some(hook) = &hook {
            hook(Stage::AddLayer);
        }
        let n = pinned.len() as u64;
        let go_on = job.progress("pin", n, Some(n));
        let current = self.project.layer(layer).map(|l| &l.source);
        let checked = if !go_on || cancel.load(Ordering::Acquire) || job.cancel_requested() {
            Err(SessionError::Cancelled)
        } else if basis.document_id != self.document_id()
            || basis.instance != self.terrain_instance()
        {
            Err(SessionError::Other(
                "the document was closed or replaced while the source files were downloaded; \
                 nothing was pinned"
                    .into(),
            ))
        } else if current != Some(&provenance) {
            Err(problem(
                "/layer_id",
                "stale",
                "the layer's source changed (or the layer was removed) while its files were \
                 downloaded; prepare again",
            ))
        } else {
            Ok(())
        };
        if let Err(error) = checked {
            return job.finish(Err(error), Vec::new(), None);
        }
        let mut reports = Vec::with_capacity(pinned.len());
        let mut files = Vec::with_capacity(pinned.len());
        for (index, file, location) in pinned {
            if let Some(asset) = snapshot.resolved_assets.get_mut(index) {
                asset.pinned = Some(PinnedCopy {
                    path: file.path.clone(),
                    sha256: file.sha256.clone(),
                    bytes: file.bytes,
                });
            }
            reports.push(PinnedAssetReport {
                location,
                path: file.path.clone(),
                sha256: file.sha256.clone(),
                bytes: file.bytes,
            });
            files.push(file);
        }
        let outcome = OfflineOutcome {
            job_id: job.id().clone(),
            layer_id: layer.to_string(),
            verified_image_sha256,
            verified_subset_sha256: snapshot.overture.as_ref().map(|s| s.local_sha256.clone()),
            pinned: reports,
            already_pinned,
            gaps,
            covered_area: if snapshot.ogc_imagery.as_ref().is_some_and(|d| {
                d.plan.storage.mode == carto_catalog::OgcImageryStorageMode::Live
                    || !d.missing_tiles.is_empty()
            }) {
                None
            } else {
                snapshot.delivered_area
            },
        };
        let result = if files.is_empty() {
            Ok(())
        } else {
            self.publish_pins(layer, &layer_name, provenance, &snapshot, &store, &files)
        };
        drop(store);
        let outcome = result.map(|()| outcome);
        let value = outcome
            .as_ref()
            .ok()
            .and_then(|o| serde_json::to_value(o).ok());
        job.finish(outcome, Vec::new(), value)
    }

    /// The pinned files and the snapshot recording them, as one Undo step.
    fn publish_pins(
        &mut self,
        layer: LayerId,
        layer_name: &str,
        old: Option<LayerSource>,
        snapshot: &SourceSnapshot,
        store: &TerrainAssetStore,
        files: &[ManagedTerrainFile],
    ) -> Result<(), SessionError> {
        let new = Some(LayerSource::Catalog {
            snapshot: serde_json::to_value(snapshot)?,
        });
        let mut assets = Some(self.terrain_assets.prepare_adoption(store, files)?);
        let current_assets = &mut self.terrain_assets;
        let result = self.history.transaction_for_with_publication(
            &mut self.project,
            format!("Prepare “{layer_name}” Offline"),
            None,
            |h, p| {
                h.execute(p, Box::new(SetLayerProvenance { layer, old, new }))?;
                Ok::<_, SessionError>(())
            },
            || {
                assets
                    .take()
                    .map(|assets| std::mem::replace(current_assets, assets))
            },
        );
        let (_, displaced) = result?;
        drop(displaced);
        Ok(())
    }

    /// Begin, prepare and commit on the caller's thread: the CLI and the
    /// `catalog.offline.run` row. The job is inline, as
    /// [`run_acquisition`](Self::run_acquisition)'s is.
    pub fn run_offline_preparation(
        &mut self,
        layer_id: &str,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<OfflineOutcome>, SessionError> {
        let snapshot = match self.begin_offline_job(layer_id, request, options, true)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        let prepared = snapshot.prepare()?;
        self.commit_offline_preparation(prepared).map(Started::New)
    }
}

impl OfflineSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }

    /// Run `resolve_assets` to `pin` off the lock; see the module
    /// documentation. On failure or cancel the job ends and nothing remains
    /// staged.
    pub fn prepare(self) -> Result<PreparedOffline, SessionError> {
        let OfflineSnapshot {
            job,
            cancel,
            layer,
            layer_name,
            provenance,
            snapshot,
            subset,
            wanted,
            already_pinned,
            gaps,
            image,
            credential_ref,
            credential,
            host,
            options,
            basis,
        } = self;
        let flag = cancel.clone();
        if let Err(error) = job.start_unless_cancelled(&move || flag.load(Ordering::Acquire)) {
            return job.finish(Err(error), Vec::new(), None);
        }
        let staging = match options.staging_dir.as_deref() {
            Some(dir) => tempfile::Builder::new()
                .prefix("carto-offline-")
                .tempdir_in(dir),
            None => tempfile::Builder::new().prefix("carto-offline-").tempdir(),
        };
        let staging = match staging {
            Ok(staging) => staging,
            Err(e) => {
                let error = SessionError::Other(format!("making the staging directory: {e}"));
                return job.finish(Err(error), Vec::new(), None);
            }
        };
        let default_sleeper = CancellableSleep(cancel.clone());
        let mut cx = StageContext {
            local_budget: std::cell::Cell::new(None),
            provider_id: &snapshot.provider_id,
            checkpoint: None,
            job: &job,
            cancel: &cancel,
            staging: staging.path(),
            limits: &options.limits,
            #[cfg(test)]
            natural_earth_cache: options.natural_earth_cache.as_deref(),
            sleeper: options
                .sleeper
                .as_deref()
                .unwrap_or(&default_sleeper as &dyn Sleeper),
            hook: options.stage_hook.as_deref(),
            stage: Stage::ResolveRelease,
            reached: Vec::new(),
            credential: credential.as_ref(),
            aws: None,
            credential_host: &host,
            progress_offset: 0,
            progress_total: None,
            tile_index: None,
            role: None,
        };
        let client = Client {
            credential: &credential_ref,
        };
        let mut verified_image_sha256 = None;
        let result = (|| {
            if let Some(asset) = image {
                enter_named(&mut cx, "verify_image", Stage::Verify)?;
                let (hash, meta) = crate::raster_prepare::digest(asset.path(), &cancel)?;
                if meta.len() != asset.descriptor().bytes || hash != asset.descriptor().sha256 {
                    return Err(AcquisitionFailure::Verify {
                        reason: "The local display image differs from the acquired copy. Restore the package or inspect the service again.".into(),
                    }.into());
                }
                verified_image_sha256 = Some(hash);
            }
            if let Some((db, table, geometry)) = subset
                && let Some(receipt) = &snapshot.overture
            {
                enter_named(&mut cx, "verify_subset", Stage::Verify)?;
                let control = TerrainReadControl::with_cancellation(PIN_BUDGET, cancel.clone())?;
                let read = db.prepare_cancellable(&control, "verify-overture-subset")?;
                let hash = super::overture::subset_checksum(
                    read.database(),
                    &table,
                    &geometry,
                    &receipt.options.fields,
                    &cancel,
                )?;
                if hash != receipt.local_sha256 {
                    return Err(AcquisitionFailure::Verify {
                        reason: "The local Overture subset differs from its acquisition checksum. Check edits or a changed database. No publisher file was requested.".into(),
                    }.into());
                }
            }
            run_stages(&mut cx, &client, &wanted, &cancel, &snapshot.dataset_id)
        })();
        drop(cx);
        drop(staging);
        match result {
            Ok((store, pinned)) => Ok(PreparedOffline {
                job,
                cancel,
                layer,
                layer_name,
                provenance,
                snapshot,
                verified_image_sha256,
                pinned,
                already_pinned,
                gaps,
                store,
                hook: options.stage_hook.clone(),
                basis,
            }),
            Err(error) => job.finish(Err(error), Vec::new(), None),
        }
    }
}

impl PreparedOffline {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }
}

/// Enter a stage whose name is not a catalog [`Stage`]'s: the hook gets
/// `hook_stage`, the job `name`.
fn enter_named(
    cx: &mut StageContext<'_>,
    name: &str,
    hook_stage: Stage,
) -> Result<(), SessionError> {
    cx.stage = hook_stage;
    cx.progress_offset = 0;
    cx.progress_total = None;
    if let Some(hook) = cx.hook {
        hook(hook_stage);
    }
    if !cx.job.progress(name, 0, None) || cx.cancelled() {
        return Err(SessionError::Cancelled);
    }
    Ok(())
}

/// Report `done` of `total` files of stage `name`.
fn files(cx: &StageContext<'_>, name: &str, done: u64, total: u64) -> Result<(), SessionError> {
    if !cx.job.progress(name, done, Some(total)) || cx.cancelled() {
        return Err(SessionError::Cancelled);
    }
    Ok(())
}

/// The four stages; the private store and what it pinned.
#[allow(clippy::type_complexity)]
fn run_stages(
    cx: &mut StageContext<'_>,
    client: &Client<'_>,
    wanted: &[Wanted],
    cancel: &Arc<AtomicBool>,
    dataset: &str,
) -> Result<(TerrainAssetStore, Vec<(usize, ManagedTerrainFile, String)>), SessionError> {
    let n = wanted.len() as u64;
    let cap = cx.limits().max_download_bytes;

    enter_named(cx, "resolve_assets", Stage::ResolveRelease)?;
    let mut cache = None;
    let mut cache_hit = None;
    if let [want] = wanted
        && let Some(entry) = super::natural_earth_cache::Entry::open(
            cx,
            dataset,
            &want.location,
            Some(&want.sha256),
            client.credential,
        )?
    {
        let path = cx
            .staging()
            .join(format!("0-{}", file_name(&want.location)));
        cache_hit = entry.restore(&want.location, &path)?;
        cache = Some(entry);
    }
    let mut probes: Vec<Probe> = Vec::with_capacity(wanted.len());
    let mut declared: u64 = 0;
    for (i, want) in wanted.iter().enumerate() {
        let probe = match &cache_hit {
            Some(hit) => Probe {
                length: hit.bytes,
                etag: None,
                last_modified: None,
            },
            None => client.probe(cx, &want.location)?,
        };
        if let (Some(recorded), Some(length)) = (want.bytes, probe.length)
            && recorded != length
        {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "{} is not the acquired file: it is {length} bytes, the source record says \
                     {recorded}",
                    without_query(&want.location)
                ),
            }
            .into());
        }
        declared = declared.saturating_add(probe.length.or(want.bytes).unwrap_or(0));
        if declared > cap {
            return Err(AcquisitionFailure::SizeCap {
                bytes: declared,
                cap,
            }
            .into());
        }
        probes.push(probe);
        files(cx, "resolve_assets", i as u64 + 1, n)?;
    }
    let total = probes
        .iter()
        .zip(wanted)
        .map(|(p, w)| p.length.or(w.bytes))
        .sum::<Option<u64>>();

    cx.enter(Stage::Download)?;
    let mut staged: Vec<PathBuf> = Vec::with_capacity(wanted.len());
    let mut done: u64 = 0;
    for (i, want) in wanted.iter().enumerate() {
        let path = cx
            .staging()
            .join(format!("{i}-{}", file_name(&want.location)));
        cx.set_progress_offset(done, total);
        if let Some(hit) = &cache_hit {
            cx.bytes(hit.bytes.unwrap_or_default(), hit.bytes)?;
            staged.push(path);
            continue;
        }
        let downloaded = match client.download(cx, &want.location, &probes[i], &path) {
            Err(Fetch::Changed) => {
                let probe = client.probe(cx, &want.location)?;
                match client.download(cx, &want.location, &probe, &path) {
                    Err(Fetch::Changed) => {
                        return Err(AcquisitionFailure::Changed {
                            location: without_query(&want.location),
                        }
                        .into());
                    }
                    other => other.map_err(Fetch::into_error)?,
                }
            }
            other => other.map_err(Fetch::into_error)?,
        };
        done = done.saturating_add(downloaded.asset.bytes.unwrap_or(0));
        if done > cap {
            return Err(AcquisitionFailure::SizeCap { bytes: done, cap }.into());
        }
        staged.push(path);
    }

    cx.enter(Stage::Verify)?;
    let mut verified = Vec::with_capacity(wanted.len());
    for (i, (want, path)) in wanted.iter().zip(&staged).enumerate() {
        let sha256 = super::sha256_file(path).map_err(|e| AcquisitionFailure::Verify {
            reason: format!("reading the downloaded file: {e}"),
        })?;
        if !sha256.eq_ignore_ascii_case(&want.sha256) {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "{} is not the acquired file: its SHA-256 is {sha256}, the source record's \
                     is {}",
                    without_query(&want.location),
                    want.sha256
                ),
            }
            .into());
        }
        let bytes = std::fs::metadata(path)
            .map_err(|error| SessionError::Write {
                path: path.clone(),
                error,
            })?
            .len();
        if want.bytes.is_some_and(|b| b != bytes) || bytes == 0 {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "{} is not the acquired file: it is {bytes} bytes",
                    without_query(&want.location)
                ),
            }
            .into());
        }
        if let Some(cache) = &cache
            && cache_hit.is_none()
        {
            cache.publish(path)?;
        }
        verified.push(ManagedTerrainFile {
            path: pinned_path(&want.location, &sha256),
            sha256,
            bytes,
        });
        cx.bytes(i as u64 + 1, Some(n))?;
    }

    enter_named(cx, "pin", Stage::ClipWrite)?;
    let control = TerrainReadControl::with_cancellation(PIN_BUDGET, cancel.clone())?;
    let store = TerrainAssetStore::new();
    let mut pinned = Vec::with_capacity(wanted.len());
    for (i, ((want, path), file)) in wanted.iter().zip(&staged).zip(verified).enumerate() {
        store
            .import_file(path, Some(&file), &control)
            .map_err(|error| {
                if cx.cancelled() {
                    SessionError::Cancelled
                } else {
                    error
                }
            })?;
        pinned.push((want.index, file, without_query(&want.location)));
        files(cx, "pin", i as u64 + 1, n)?;
    }
    if cx.cancelled() {
        return Err(SessionError::Cancelled);
    }
    Ok((store, pinned))
}
