//! Prepare a remote terrain layer for offline use (#318, `terrain.offline.run`):
//! copy the part of its remote DEM the layer's processing grid needs into
//! the map, as one cancellable `JobKind::Import` job labelled "Preparing
//! “<name>” offline". The layer's processing grid is the frozen area: no
//! AOI is planned and no catalog descriptor is read. Three steps, so that
//! no lock and no History transaction is held across the network:
//!
//! 1. [`Session::begin_terrain_offline`], short and under the lock: the
//!    layer must be terrain, writable and unlocked with a remote source
//!    (`Https` or `TerrainTiles`); its document, source record and the
//!    document's identity are captured and the job is registered.
//! 2. [`TerrainOfflineSnapshot::prepare`], off the lock, stages in order:
//!    `resolve_assets` (a HEAD per HTTPS file, or the `z/x/y` tiles the
//!    grid's lon/lat envelope touches; files), `download` (byte ranges into
//!    private staging, held to [`AcquisitionLimits::max_download_bytes`],
//!    each tile to [`XYZ_TILE_BYTE_LIMIT`]; bytes), `verify` (an HTTPS file
//!    must be the recorded one, size and ETag, and readable as a north-up
//!    grid; a tile must decode; files). The recorded revision is checked
//!    on every response, not only the HEAD: each GET is sent with
//!    `If-Match: <recorded ETag>` and must answer that ETag and the recorded
//!    length (`Content-Range` total, or the whole body of a 200), so a
//!    server that refuses HEAD cannot slip a changed file through. and `materialise` (the HTTPS file
//!    cropped on whole pixels to the grid plus [`CROP_MARGIN_PX`] cells,
//!    keeping only the recorded band with its scale and offset, or
//!    the tiles mosaicked and cropped, then the M2 import preparation of the
//!    result as a managed copy on the layer's own grid).
//! 3. [`Session::commit_terrain_offline`] (stage `commit`), under the lock:
//!    the same document, and the terrain document exactly as captured (edits
//!    elsewhere are kept); one Undo step, "Prepare “<name>” Offline".
//!
//! Credentials are never recorded: the terrain URL carries none
//! (`resolve_url` refuses user information and queries) and no header is
//! sent. Each materialised source records where it came from in its
//! provenance (`materialised_from`). Afterwards `catalog.offline.describe`
//! reports the layer `offline`, covering the new grid's envelope.
//!
//! The stage hook ([`AcquisitionOptions::stage_hook`]) is called with
//! [`Stage::ResolveRelease`] for `resolve_assets`, [`Stage::Download`],
//! [`Stage::Verify`], [`Stage::ClipWrite`] for `materialise` and
//! [`Stage::AddLayer`] at the commit, as Prepare Offline's (#359).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use carto_catalog::{
    GeographicBounds, MAX_XYZ_TILES, Stage, XYZ_TILE_BYTE_LIMIT, xyz_range, xyz_tile_url,
};
use carto_core::command::TerrainSourceChangeKind;
use carto_core::terrain::{
    SourceRevision, TerrainAssumption, TerrainDocument, TerrainEncoding, TerrainLocation,
    VerticalUnit,
};
use carto_core::{Bbox, Crs, LayerId, LayerSource};
use carto_data::http::{HttpError, HttpRequest, HttpResponse};
use carto_data::terrain::{TerrariumTile, decode_terrain_tile, write_terrarium_mosaic};
use serde::{Deserialize, Serialize};

use super::{keep_request, problem};
use crate::acquisition::utc_today;
use crate::jobs::{JobHandle, JobRequest, JobSpec, JobTicket, Started};
use crate::terrain::{
    PreparedTerrainImport, TerrainGridRequest, TerrainImportSnapshot, TerrainImportSpec,
    TerrainReadControl, TerrainSourceRequest, TerrainUrlResolver,
};
use crate::{
    AcquisitionFailure, AcquisitionLimits, AcquisitionOptions, JobId, Session, SessionError,
    TerrainSourceOwnership,
};

/// The capability row and job operation id.
pub const TERRAIN_OFFLINE_OPERATION: &str = "terrain.offline.run";

/// Source cells kept around the grid on every side of a cropped file, as a
/// catalog terrain acquisition keeps them.
const CROP_MARGIN_PX: u32 = 2;

/// The decode, mosaic and preparation budget of one job.
const OFFLINE_BUDGET: u64 = 512 * 1024 * 1024;

/// How the job reaches the network: the acquisition limits and staging,
/// and an ephemeral URL resolver (a test's loopback server; never stored).
#[derive(Clone, Default)]
pub struct TerrainOfflineOptions {
    pub acquisition: AcquisitionOptions,
    pub url_resolver: Option<Arc<TerrainUrlResolver>>,
}

/// One file the job copied into the map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialisedTerrainFile {
    /// Where it came from: the HTTPS URL or the tile template.
    pub location: String,
    /// `assets/terrain/<sha256>.tif`, relative to the package.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// A finished preparation: the job's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainOfflineOutcome {
    pub job_id: JobId,
    pub layer_id: String,
    pub materialised: Vec<MaterialisedTerrainFile>,
    /// The processing grid's lon/lat envelope: what was asked for.
    pub requested_area: GeographicBounds,
    /// The lon/lat envelope of the pixels copied: what was delivered.
    pub covered_area: GeographicBounds,
    /// Bytes downloaded.
    pub bytes: u64,
    /// `geotiff`, `terrarium` or `mapbox_terrain_rgb`: the remote encoding.
    pub encoding: String,
}

/// The document a preparation started from.
#[derive(Clone, Copy)]
struct Basis {
    document_id: carto_core::DocumentId,
    instance: u64,
}

/// One remote source to fetch.
#[derive(Clone)]
enum Remote {
    File {
        index: usize,
        url: String,
        recorded: Option<SourceRevision>,
    },
    Tiles {
        index: usize,
        template: String,
        encoding: TerrainEncoding,
        zoom: u8,
        tile_size: u32,
    },
}

impl Remote {
    fn index(&self) -> usize {
        match self {
            Remote::File { index, .. } | Remote::Tiles { index, .. } => *index,
        }
    }
    fn location(&self) -> &str {
        match self {
            Remote::File { url, .. } => url,
            Remote::Tiles { template, .. } => template,
        }
    }
}

/// A registered preparation, ready to run off the lock.
pub struct TerrainOfflineSnapshot {
    job: JobHandle,
    cancel: Arc<AtomicBool>,
    layer: LayerId,
    expected: TerrainDocument,
    provenance: Option<LayerSource>,
    remotes: Vec<Remote>,
    requested_area: GeographicBounds,
    import: TerrainImportSnapshot,
    control: TerrainReadControl,
    options: TerrainOfflineOptions,
    basis: Basis,
}

/// Prepared managed copies, not yet published. Dropping it publishes
/// nothing and ends the job.
pub struct PreparedTerrainOffline {
    job: JobHandle,
    cancel: Arc<AtomicBool>,
    layer: LayerId,
    expected: TerrainDocument,
    provenance: Option<LayerSource>,
    remotes: Vec<Remote>,
    requested_area: GeographicBounds,
    covered_area: GeographicBounds,
    bytes: u64,
    import: PreparedTerrainImport,
    hook: Option<Arc<dyn Fn(Stage) + Send + Sync>>,
    basis: Basis,
}

impl TerrainOfflineSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }
}

impl PreparedTerrainOffline {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }
}

impl Session {
    /// Ask every live `terrain.offline.run` job to stop, as Cancel does.
    /// Closing the document also stops them (its terrain lifecycle cancels
    /// their read control). Returns how many jobs were asked.
    pub fn cancel_terrain_offline_preparations(&self) -> usize {
        let live: Vec<String> = self
            .jobs
            .list()
            .into_iter()
            .filter(|r| {
                r.operation_id.as_deref() == Some(TERRAIN_OFFLINE_OPERATION)
                    && !r.state.is_terminal()
            })
            .map(|r| r.id.to_string())
            .collect();
        live.iter()
            .filter(|id| self.jobs.cancel(id).unwrap_or(false))
            .count()
    }

    /// Check terrain layer `layer_id` and register its offline preparation;
    /// see the module documentation. A retried idempotency key returns the
    /// recorded job.
    pub fn begin_terrain_offline(
        &self,
        layer_id: &str,
        request: JobRequest,
        options: TerrainOfflineOptions,
    ) -> Result<Started<TerrainOfflineSnapshot>, SessionError> {
        self.begin_offline(layer_id, request, options, false)
    }

    fn begin_offline(
        &self,
        layer_id: &str,
        request: JobRequest,
        options: TerrainOfflineOptions,
        inline: bool,
    ) -> Result<Started<TerrainOfflineSnapshot>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        let (id, name, document, provenance) = self.terrain_layer_state(layer_id)?;
        self.terrain_writable()?;
        self.check_unlocked(id)?;
        let mut remotes = Vec::new();
        for (index, source) in document.sources.iter().enumerate() {
            match &source.location {
                TerrainLocation::Https { url } => remotes.push(Remote::File {
                    index,
                    url: url.clone(),
                    recorded: source.revision.clone(),
                }),
                TerrainLocation::TerrainTiles {
                    template,
                    encoding,
                    max_zoom,
                    tile_size,
                    ..
                } => remotes.push(Remote::Tiles {
                    index,
                    template: template.clone(),
                    encoding: *encoding,
                    zoom: source
                        .preparation
                        .as_ref()
                        .and_then(|p| p.acquisition_zoom)
                        .unwrap_or(*max_zoom),
                    tile_size: *tile_size,
                }),
                TerrainLocation::LegacyRaster { .. } => {
                    return Err(problem(
                        "/layer_id",
                        "unsupported",
                        format!("“{name}” has an unresolved legacy source; import it again"),
                    ));
                }
                TerrainLocation::LinkedFile { .. } | TerrainLocation::Managed { .. } => {}
            }
        }
        if remotes.is_empty() {
            return Err(problem(
                "/layer_id",
                "unsupported",
                format!(
                    "“{name}” reads no remote source: its elevation data is already on this Mac \
                     (copy a linked file into the map with terrain.source_link.set)"
                ),
            ));
        }
        let (Some(processing), Some(preprocessing), Some(map_scale_denominator)) = (
            &document.processing,
            &document.preprocessing,
            document.map_scale_denominator,
        ) else {
            return Err(problem(
                "/layer_id",
                "unsupported",
                format!("“{name}” is an unresolved legacy terrain layer"),
            ));
        };
        let requested_area = crate::offline::terrain_extent(&document).ok_or_else(|| {
            problem(
                "/layer_id",
                "unsupported",
                format!("“{name}”'s processing grid has no lon/lat envelope"),
            )
        })?;
        let cancel = Arc::new(AtomicBool::new(false));
        let control = TerrainReadControl::with_cancellation(OFFLINE_BUDGET, cancel.clone())?;
        let flag = cancel.clone();
        let read = control.clone();
        let mut spec = JobSpec::import(TERRAIN_OFFLINE_OPERATION, request)
            .labelled(format!("Preparing “{name}” offline"))
            .for_layer(id)
            .on_cancel(move || {
                flag.store(true, Ordering::Release);
                read.cancel();
            });
        if inline {
            spec = spec.run_inline();
        }
        let job = match self.register_job_with_read_cancellation(spec, &cancel)? {
            JobTicket::New(handle) => handle,
            JobTicket::Existing(record) => return Ok(Started::Existing(record)),
        };
        let import_spec = TerrainImportSpec {
            sources: Vec::new(),
            ownership: TerrainSourceOwnership::ManagedCopy,
            processing: TerrainGridRequest::Explicit {
                grid: processing.grid.clone(),
            },
            preprocessing: preprocessing.clone(),
            map_scale_denominator,
            pipeline: Some(document.pipeline.clone()),
            parent: None,
            index: None,
        };
        let import = match self.snapshot_terrain_import_unrecorded(import_spec, control.clone()) {
            Ok(import) => import.with_url_resolver(crate::terrain::local_only_url_resolver()),
            Err(error) => return job.finish(Err(error), Vec::new(), None),
        };
        Ok(Started::New(TerrainOfflineSnapshot {
            job,
            cancel,
            layer: id,
            expected: document,
            provenance,
            remotes,
            requested_area,
            import,
            control,
            options,
            basis: Basis {
                document_id: self.document_id(),
                instance: self.terrain_instance(),
            },
        }))
    }

    /// Publish a prepared offline copy; see the module documentation.
    pub fn commit_terrain_offline(
        &mut self,
        prepared: PreparedTerrainOffline,
    ) -> Result<TerrainOfflineOutcome, SessionError> {
        let PreparedTerrainOffline {
            job,
            cancel,
            layer,
            expected,
            provenance,
            remotes,
            requested_area,
            covered_area,
            bytes,
            import,
            hook,
            basis,
        } = prepared;
        if let Some(hook) = &hook {
            hook(Stage::AddLayer);
        }
        let go_on = job.progress("commit", 0, None);
        let current = self.project.layer(layer);
        let checked = if !go_on || cancel.load(Ordering::Acquire) || job.cancel_requested() {
            Err(SessionError::Cancelled)
        } else if basis.document_id != self.document_id()
            || basis.instance != self.terrain_instance()
        {
            Err(SessionError::Other(
                "the document was closed or replaced while the terrain was downloaded; nothing \
                 was copied"
                    .into(),
            ))
        } else if current.is_none_or(|l| {
            l.source != provenance
                || !matches!(&l.kind, carto_core::LayerKind::Terrain { document } if *document == expected)
        }) {
            Err(problem(
                "/layer_id",
                "stale",
                "the terrain layer changed (or was removed) while its source was downloaded; \
                 prepare again",
            ))
        } else {
            Ok(())
        };
        if let Err(error) = checked {
            return job.finish(Err(error), Vec::new(), None);
        }
        let result = self
            .commit_terrain_source_change(
                import,
                layer,
                TerrainSourceChangeKind::Offline,
                expected,
                provenance.clone(),
                provenance,
            )
            .map(|document| {
                let materialised = remotes
                    .iter()
                    .filter_map(
                        |remote| match &document.sources.get(remote.index())?.location {
                            TerrainLocation::Managed { file } => Some(MaterialisedTerrainFile {
                                location: remote.location().to_string(),
                                path: file.path.clone(),
                                sha256: file.sha256.clone(),
                                bytes: file.bytes,
                            }),
                            _ => None,
                        },
                    )
                    .collect();
                TerrainOfflineOutcome {
                    job_id: job.id().clone(),
                    layer_id: layer.to_string(),
                    materialised,
                    requested_area,
                    covered_area,
                    bytes,
                    encoding: match remotes.first() {
                        Some(Remote::Tiles {
                            encoding: TerrainEncoding::Terrarium,
                            ..
                        }) => "terrarium",
                        Some(Remote::Tiles {
                            encoding: TerrainEncoding::MapboxTerrainRgb,
                            ..
                        }) => "mapbox_terrain_rgb",
                        _ => "geotiff",
                    }
                    .into(),
                }
            });
        let value = result
            .as_ref()
            .ok()
            .and_then(|o| serde_json::to_value(o).ok());
        job.finish(result, Vec::new(), value)
    }

    /// Begin, prepare and commit on the caller's thread: the CLI and the
    /// `terrain.offline.run` row. The job is inline.
    pub fn run_terrain_offline(
        &mut self,
        layer_id: &str,
        request: JobRequest,
        options: TerrainOfflineOptions,
    ) -> Result<Started<TerrainOfflineOutcome>, SessionError> {
        let snapshot = match self.begin_offline(layer_id, request, options, true)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        let prepared = snapshot.prepare()?;
        self.commit_terrain_offline(prepared).map(Started::New)
    }
}

/// The stages' shared state.
struct Cx<'a> {
    job: &'a JobHandle,
    cancel: &'a Arc<AtomicBool>,
    limits: &'a AcquisitionLimits,
    hook: Option<&'a (dyn Fn(Stage) + Send + Sync)>,
    resolver: Option<&'a TerrainUrlResolver>,
    staging: &'a Path,
}

impl Cx<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire) || self.job.cancel_requested()
    }

    fn enter(&self, name: &str, stage: Stage) -> Result<(), SessionError> {
        if let Some(hook) = self.hook {
            hook(stage);
        }
        self.progress(name, 0, None)
    }

    fn progress(&self, name: &str, done: u64, total: Option<u64>) -> Result<(), SessionError> {
        if !self.job.progress(name, done, total) || self.cancelled() {
            return Err(SessionError::Cancelled);
        }
        Ok(())
    }

    /// The URL actually requested for durable `url`.
    fn resolve(&self, url: &str) -> Result<String, SessionError> {
        match self.resolver {
            Some(resolve) => resolve(url).map_err(SessionError::from),
            None => Ok(url.to_string()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn send(
        &self,
        url: &str,
        location: &str,
        range: Option<(u64, u64)>,
        if_match: Option<&str>,
        limit: usize,
        head: bool,
    ) -> Result<HttpResponse, SessionError> {
        if self.cancelled() {
            return Err(SessionError::Cancelled);
        }
        let request = HttpRequest {
            url,
            range,
            if_match,
            bearer: None,
            limit,
            timeout: self.limits.request_timeout,
        };
        let response = if head {
            carto_data::http::head(&request, self.cancel)
        } else {
            carto_data::http::fetch(&request, self.cancel)
        };
        let response = response.map_err(|error| match error {
            HttpError::Cancelled => SessionError::Cancelled,
            HttpError::Timeout => AcquisitionFailure::Timeout {
                location: location.into(),
            }
            .into(),
            HttpError::TooLarge { limit } if limit as u64 >= self.limits.max_download_bytes => {
                AcquisitionFailure::SizeCap {
                    bytes: limit as u64 + 1,
                    cap: self.limits.max_download_bytes,
                }
                .into()
            }
            HttpError::TooLarge { limit } => AcquisitionFailure::Transport {
                status: None,
                message: format!(
                    "{location}: the server sent more than the {limit} bytes asked for"
                ),
            }
            .into(),
            HttpError::InvalidUrl(message) | HttpError::Transport(message) => {
                AcquisitionFailure::Transport {
                    status: None,
                    message: format!("{location}: {message}"),
                }
                .into()
            }
        })?;
        if response.status == 429 {
            return Err(AcquisitionFailure::Throttled {
                retry_after_s: response.header("retry-after").and_then(|v| v.parse().ok()),
            }
            .into());
        }
        Ok(response)
    }
}

fn failed(location: &str, response: &HttpResponse) -> SessionError {
    let what = match response.status {
        404 | 410 => "not found",
        401 | 403 => "refused (no credential is sent for terrain)",
        500..=599 => "the server failed",
        _ => "unexpected response",
    };
    AcquisitionFailure::Transport {
        status: Some(response.status),
        message: format!("{location}: {what}"),
    }
    .into()
}

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
    let fail = |error| SessionError::Write {
        path: path.to_path_buf(),
        error,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    std::fs::write(path, bytes).map_err(fail)
}

/// `Content-Range: bytes a-b/n`.
fn content_range(response: &HttpResponse) -> Option<(u64, u64, Option<u64>)> {
    let value = response.header("content-range")?.strip_prefix("bytes ")?;
    let (span, total) = value.split_once('/')?;
    let (a, b) = span.split_once('-')?;
    Some((
        a.trim().parse().ok()?,
        b.trim().parse().ok()?,
        total.trim().parse().ok(),
    ))
}

/// What a HEAD said of a file.
struct Probe {
    /// The recorded length, which the HEAD (when answered) agreed with.
    length: u64,
}

/// The lon/lat envelope of `bbox` in `crs`, its edges sampled.
fn lonlat_envelope(bbox: Bbox, crs: &str) -> Option<GeographicBounds> {
    const N: usize = 16;
    let (w, h) = (bbox.max_x - bbox.min_x, bbox.max_y - bbox.min_y);
    let mut edge = Vec::with_capacity(4 * N);
    for i in 0..N {
        let t = i as f64 / N as f64;
        edge.push([bbox.min_x + t * w, bbox.min_y]);
        edge.push([bbox.max_x, bbox.min_y + t * h]);
        edge.push([bbox.max_x - t * w, bbox.max_y]);
        edge.push([bbox.min_x, bbox.max_y - t * h]);
    }
    let points = carto_data::window::transform_points(&edge, crs, carto_catalog::AREA_CRS)
        .into_iter()
        .collect::<Option<Vec<[f64; 2]>>>()?;
    let mut b = GeographicBounds {
        west: f64::INFINITY,
        south: f64::INFINITY,
        east: f64::NEG_INFINITY,
        north: f64::NEG_INFINITY,
    };
    for [x, y] in points {
        b.west = b.west.min(x);
        b.east = b.east.max(x);
        b.south = b.south.min(y);
        b.north = b.north.max(y);
    }
    b.is_valid().then_some(b)
}

fn union(a: Option<GeographicBounds>, b: GeographicBounds) -> GeographicBounds {
    match a {
        None => b,
        Some(a) => GeographicBounds {
            west: a.west.min(b.west),
            south: a.south.min(b.south),
            east: a.east.max(b.east),
            north: a.north.max(b.north),
        },
    }
}

/// What the network stages staged for one remote source.
enum Staged {
    File {
        path: PathBuf,
    },
    Tiles {
        /// (x, y, png) per tile.
        pngs: Vec<(u32, u32, PathBuf)>,
    },
}

impl TerrainOfflineSnapshot {
    /// Run `resolve_assets` to `materialise` off the lock; see the module
    /// documentation. On failure or cancel the job ends and nothing remains
    /// staged.
    pub fn prepare(self) -> Result<PreparedTerrainOffline, SessionError> {
        let TerrainOfflineSnapshot {
            job,
            cancel,
            layer,
            expected,
            provenance,
            remotes,
            requested_area,
            import,
            control,
            options,
            basis,
        } = self;
        let flag = cancel.clone();
        if let Err(error) = job.start_unless_cancelled(&move || flag.load(Ordering::Acquire)) {
            return job.finish(Err(error), Vec::new(), None);
        }
        let staging = match options.acquisition.staging_dir.as_deref() {
            Some(dir) => tempfile::Builder::new()
                .prefix("carto-terrain-offline-")
                .tempdir_in(dir),
            None => tempfile::Builder::new()
                .prefix("carto-terrain-offline-")
                .tempdir(),
        };
        let staging = match staging {
            Ok(staging) => staging,
            Err(e) => {
                let error = SessionError::Other(format!("making the staging directory: {e}"));
                return job.finish(Err(error), Vec::new(), None);
            }
        };
        let cx = Cx {
            job: &job,
            cancel: &cancel,
            limits: &options.acquisition.limits,
            hook: options.acquisition.stage_hook.as_deref(),
            resolver: options.url_resolver.as_deref(),
            staging: staging.path(),
        };
        let result = run_stages(&cx, &expected, &remotes, import, &control);
        drop(staging);
        let result = result.map_err(|error| {
            if cancel.load(Ordering::Acquire)
                || job.cancel_requested()
                || control.check_cancelled().is_err()
            {
                SessionError::Cancelled
            } else {
                error
            }
        });
        match result {
            Ok((import, covered_area, bytes)) => Ok(PreparedTerrainOffline {
                job,
                cancel,
                layer,
                expected,
                provenance,
                remotes,
                requested_area,
                covered_area,
                bytes,
                import,
                hook: options.acquisition.stage_hook.clone(),
                basis,
            }),
            Err(error) => job.finish(Err(error), Vec::new(), None),
        }
    }
}

/// The four stages: the prepared managed copy, the covered area and the
/// bytes downloaded.
fn run_stages(
    cx: &Cx<'_>,
    document: &TerrainDocument,
    remotes: &[Remote],
    mut import: TerrainImportSnapshot,
    control: &TerrainReadControl,
) -> Result<(PreparedTerrainImport, GeographicBounds, u64), SessionError> {
    let grid = &document
        .processing
        .as_ref()
        .ok_or_else(|| verify("the layer has no processing grid"))?
        .grid;
    let cap = cx.limits.max_download_bytes;

    // resolve_assets: a HEAD per file, the tile list per template.
    cx.enter("resolve_assets", Stage::ResolveRelease)?;
    let lonlat = crate::offline::terrain_extent(document)
        .ok_or_else(|| verify("the processing grid has no lon/lat envelope"))?;
    let mut probes: Vec<Option<Probe>> = Vec::with_capacity(remotes.len());
    let mut wanted: Vec<Vec<(u32, u32)>> = Vec::with_capacity(remotes.len());
    let mut declared = 0u64;
    let mut files = 0u64;
    for remote in remotes {
        match remote {
            Remote::File { url, recorded, .. } => {
                // The M2 import records a strong ETag and the length of every
                // HTTPS source; without them nothing proves the bytes are
                // the layer's.
                let Some(SourceRevision::Remote {
                    etag: recorded_etag,
                    content_length,
                    ..
                }) = recorded
                else {
                    return Err(verify(format!(
                        "{url} has no recorded ETag and length to check the download against; \
                         import it again"
                    )));
                };
                let resolved = cx.resolve(url)?;
                let response = cx.send(&resolved, url, None, None, 0, true)?;
                let (length, etag) = if matches!(response.status, 403 | 405 | 501) {
                    (None, None)
                } else if (200..300).contains(&response.status) {
                    (
                        response
                            .header("content-length")
                            .and_then(|v| v.parse::<u64>().ok()),
                        response.header("etag").map(str::to_owned),
                    )
                } else {
                    return Err(failed(url, &response));
                };
                // A HEAD that answers is checked here; one that is refused
                // (or omits a field) proves nothing, and download_file
                // checks every GET against the record anyway.
                if length.is_some_and(|l| l != *content_length)
                    || etag.as_ref().is_some_and(|e| e != recorded_etag)
                {
                    return Err(AcquisitionFailure::Changed {
                        location: url.clone(),
                    }
                    .into());
                }
                let length = *content_length;
                declared = declared.saturating_add(length);
                if declared > cap {
                    return Err(AcquisitionFailure::SizeCap {
                        bytes: declared,
                        cap,
                    }
                    .into());
                }
                probes.push(Some(Probe { length }));
                wanted.push(Vec::new());
                files += 1;
            }
            Remote::Tiles { zoom, .. } => {
                let range = xyz_range(&lonlat, *zoom);
                let n = range.count();
                if n > MAX_XYZ_TILES {
                    return Err(problem(
                        "/layer_id",
                        "range",
                        format!(
                            "the layer's grid needs {n} tiles at z{zoom}; at most {MAX_XYZ_TILES}"
                        ),
                    ));
                }
                probes.push(None);
                wanted.push(range.tiles().collect());
                files += n;
            }
        }
        cx.progress("resolve_assets", files, None)?;
    }

    // download: byte ranges into staging.
    cx.enter("download", Stage::Download)?;
    let total: Option<u64> = remotes
        .iter()
        .zip(&probes)
        .map(|(r, p)| match r {
            Remote::File { .. } => p.as_ref().map(|p| p.length),
            Remote::Tiles { .. } => None,
        })
        .sum();
    let mut done = 0u64;
    let mut staged = Vec::with_capacity(remotes.len());
    for (i, (remote, probe)) in remotes.iter().zip(&probes).enumerate() {
        match remote {
            Remote::File { url, recorded, .. } => {
                let probe = probe.as_ref().expect("a probed file");
                let Some(SourceRevision::Remote {
                    etag,
                    content_length,
                    ..
                }) = recorded
                else {
                    unreachable!("resolve_assets refused a file without a remote revision")
                };
                let path = cx.staging.join(format!("{i}-source.tif"));
                let pinned = Pinned {
                    etag,
                    length: *content_length,
                };
                done = download_file(cx, url, probe, pinned, &path, done, total)?;
                staged.push(Staged::File { path });
            }
            Remote::Tiles { template, zoom, .. } => {
                let mut pngs = Vec::new();
                for &(x, y) in &wanted[i] {
                    let durable = xyz_tile_url(template, *zoom, x, y);
                    let resolved = cx.resolve(&durable)?;
                    let response = cx.send(
                        &resolved,
                        &durable,
                        None,
                        None,
                        XYZ_TILE_BYTE_LIMIT as usize,
                        false,
                    )?;
                    if response.status != 200 {
                        return Err(failed(&durable, &response));
                    }
                    done = done.saturating_add(response.bytes.len() as u64);
                    if done > cap {
                        return Err(AcquisitionFailure::SizeCap { bytes: done, cap }.into());
                    }
                    let png = cx
                        .staging
                        .join(format!("{i}-tiles"))
                        .join(format!("{zoom}-{x}-{y}.png"));
                    write_file(&png, &response.bytes)?;
                    pngs.push((x, y, png));
                    cx.progress("download", done, None)?;
                }
                staged.push(Staged::Tiles { pngs });
            }
        }
    }

    // verify: each file a north-up grid, each tile decodable.
    cx.enter("verify", Stage::Verify)?;
    let mut decoded: Vec<Vec<TerrariumTile>> = Vec::with_capacity(remotes.len());
    let mut checked = 0u64;
    for (remote, staged) in remotes.iter().zip(&staged) {
        match (remote, staged) {
            (Remote::File { url, .. }, Staged::File { path }) => {
                let facts = carto_data::raster_crop::grid_facts(path)
                    .map_err(|e| verify(format!("{url} is not a readable GeoTIFF: {e}")))?;
                if facts.extent.is_none() || facts.bands < 1 {
                    return Err(verify(format!("{url} has no north-up elevation grid")));
                }
                let band = document.sources[remote.index()].band.band;
                if band > facts.bands {
                    return Err(verify(format!(
                        "{url} has {} band(s); the layer reads band {band}",
                        facts.bands
                    )));
                }
                decoded.push(Vec::new());
                checked += 1;
                cx.progress("verify", checked, Some(files))?;
            }
            (
                Remote::Tiles {
                    template,
                    encoding,
                    zoom,
                    tile_size,
                    ..
                },
                Staged::Tiles { pngs },
            ) => {
                let mut tiles = Vec::with_capacity(pngs.len());
                for (x, y, png) in pngs {
                    let bytes = std::fs::read(png).map_err(|error| SessionError::Write {
                        path: png.clone(),
                        error,
                    })?;
                    let tif = png.with_extension("tif");
                    decode_terrain_tile(&bytes, *encoding, *tile_size, &tif, control).map_err(
                        |e| {
                            verify(format!(
                                "tile {zoom}/{x}/{y} of {template} is not a {tile_size}×{tile_size} \
                                 elevation PNG: {e}"
                            ))
                        },
                    )?;
                    tiles.push(TerrariumTile {
                        zoom: *zoom,
                        x: *x,
                        y: *y,
                        tif,
                    });
                    checked += 1;
                    cx.progress("verify", checked, Some(files))?;
                }
                decoded.push(tiles);
            }
            _ => unreachable!("staged in remote order"),
        }
    }

    // materialise: crop or mosaic, then the M2 preparation as managed copies.
    cx.enter("materialise", Stage::ClipWrite)?;
    let today = utc_today();
    let mut requests: Vec<TerrainSourceRequest> =
        document.sources.iter().map(keep_request).collect();
    let mut covered: Option<GeographicBounds> = None;
    for ((remote, staged), tiles) in remotes.iter().zip(&staged).zip(&decoded) {
        let source = &document.sources[remote.index()];
        let (path, horizontal_crs, vertical_unit, area) = match (remote, staged) {
            (Remote::File { url, .. }, Staged::File { path }) => {
                let crs = source
                    .horizontal_crs
                    .as_ref()
                    .ok_or_else(|| verify(format!("{url} has no recorded CRS")))?
                    .to_auth_string();
                let bounds = carto_data::terrain::processing_grid_extent(grid, &crs)
                    .map_err(|e| verify(format!("the grid in {url}'s CRS: {e}")))?;
                let out = path.with_file_name(format!("{}-cropped.tif", remote.index()));
                // The recorded band, as the copy's only band, with its scale
                // and offset, so the re-preparation reads the same heights.
                let info = carto_data::raster_crop::crop_band_geotiff(
                    path,
                    source.band.band,
                    bounds,
                    CROP_MARGIN_PX,
                    &out,
                )
                .map_err(|e| verify(format!("cropping {url}: {e}")))?;
                let area = lonlat_envelope(info.extent, &crs)
                    .ok_or_else(|| verify(format!("{url}'s crop has no lon/lat envelope")))?;
                // Pass the unit and CRS only when the source assumed them, so
                // a detected value is not recorded as a caller's override.
                let assumed = |field: &str| {
                    source
                        .provenance
                        .assumptions
                        .iter()
                        .any(|a| a.field == field)
                };
                (
                    out,
                    assumed("horizontal_crs")
                        .then(|| source.horizontal_crs.clone())
                        .flatten(),
                    assumed("vertical_unit").then_some(source.band.vertical_unit),
                    area,
                )
            }
            (
                Remote::Tiles {
                    tile_size,
                    template,
                    ..
                },
                Staged::Tiles { .. },
            ) => {
                let crop = carto_data::terrain::processing_grid_extent(grid, "EPSG:3857")
                    .map_err(|e| verify(format!("the grid in Web Mercator: {e}")))?;
                let out = cx.staging.join(format!("{}-mosaic.tif", remote.index()));
                let mosaic = write_terrarium_mosaic(
                    tiles,
                    *tile_size,
                    Some([crop.min_x, crop.min_y, crop.max_x, crop.max_y]),
                    &out,
                    control,
                )
                .map_err(|e| verify(format!("mosaicking {template}: {e}")))?;
                let b = mosaic.bounds_3857;
                let area = lonlat_envelope(Bbox::new(b[0], b[1], b[2], b[3]), "EPSG:3857")
                    .ok_or_else(|| verify("the mosaic has no lon/lat envelope"))?;
                (
                    out,
                    Some(Crs::WEB_MERCATOR),
                    Some(VerticalUnit::Metres),
                    area,
                )
            }
            _ => unreachable!("staged in remote order"),
        };
        covered = Some(union(covered, area));
        let mut provenance = source.provenance.clone();
        provenance.assumptions.retain(|a| {
            !(a.field == "vertical_unit" && vertical_unit.is_some()
                || a.field == "horizontal_crs" && horizontal_crs.is_some())
        });
        provenance.assumptions.push(TerrainAssumption {
            field: "materialised_from".into(),
            value: remote
                .location()
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .into(),
            reason: format!("terrain.offline.run {today}"),
        });
        let mut request = TerrainSourceRequest::linked(
            path.to_str()
                .ok_or_else(|| verify("the staging path is not UTF-8"))?
                .to_owned(),
        );
        // A tile mosaic and a cropped file both hold the elevation in band 1.
        request.band = 1;
        request.horizontal_crs = horizontal_crs;
        request.vertical_unit = vertical_unit;
        request.provenance = provenance;
        requests[remote.index()] = request;
    }
    import.set_sources(requests);
    let prepared = import.prepare().map_err(|error| match error {
        SessionError::Cancelled
        | SessionError::Terrain(carto_terrain::TerrainReadError::Cancelled) => {
            SessionError::Cancelled
        }
        SessionError::Acquisition(failure) => failure.into(),
        other => verify(format!("the copy could not be prepared: {other}")),
    })?;
    if cx.cancelled() {
        return Err(SessionError::Cancelled);
    }
    let covered = covered.ok_or_else(|| verify("nothing was copied"))?;
    Ok((prepared, covered, done))
}

/// The revision the layer recorded for a remote file: what every response
/// must be.
#[derive(Clone, Copy)]
struct Pinned<'a> {
    etag: &'a str,
    length: u64,
}

/// The whole file at `url` into `path`, in byte ranges; `done` bytes of
/// `total` were downloaded before it. Returns the new running total.
///
/// Every GET carries `If-Match: <recorded ETag>`; a 412, a missing or
/// different ETag, or a length other than the recorded one (the
/// `Content-Range` total, or a 200's whole body) is
/// [`AcquisitionFailure::Changed`]: the file is no longer the one the
/// layer was prepared from, and nothing is copied.
fn download_file(
    cx: &Cx<'_>,
    url: &str,
    probe: &Probe,
    pinned: Pinned<'_>,
    path: &Path,
    before: u64,
    total: Option<u64>,
) -> Result<u64, SessionError> {
    use std::io::Write;
    let cap = cx.limits.max_download_bytes;
    let chunk = cx.limits.chunk_bytes.max(1) as u64;
    let resolved = cx.resolve(url)?;
    let mut file = std::fs::File::create(path).map_err(|error| SessionError::Write {
        path: path.to_path_buf(),
        error,
    })?;
    let changed = || -> SessionError {
        AcquisitionFailure::Changed {
            location: url.into(),
        }
        .into()
    };
    debug_assert_eq!(probe.length, pinned.length);
    let length = pinned.length;
    let mut done = 0u64;
    while done < length {
        let last = (done + chunk - 1).min(length - 1);
        let limit = if done == 0 {
            usize::try_from(cap).unwrap_or(usize::MAX)
        } else {
            chunk as usize
        };
        let response = cx.send(
            &resolved,
            url,
            Some((done, last)),
            Some(pinned.etag),
            limit,
            false,
        )?;
        if response.status == 412 {
            return Err(changed());
        }
        if !matches!(response.status, 200 | 206) {
            return Err(failed(url, &response));
        }
        if response.header("etag") != Some(pinned.etag) {
            return Err(changed());
        }
        let got = response.bytes.len() as u64;
        match response.status {
            206 => {
                let (start, end, whole) = content_range(&response).ok_or_else(|| {
                    SessionError::from(AcquisitionFailure::Transport {
                        status: Some(206),
                        message: format!("{url}: a byte range without a valid Content-Range"),
                    })
                })?;
                if whole != Some(length) {
                    return Err(changed());
                }
                if start != done || got == 0 || end + 1 - start != got {
                    return Err(AcquisitionFailure::Transport {
                        status: Some(206),
                        message: format!(
                            "{url}: the server sent bytes {start}-{end} for {done}-{last}"
                        ),
                    }
                    .into());
                }
            }
            200 if done == 0 => {
                if got != length {
                    return Err(changed());
                }
            }
            _ => return Err(failed(url, &response)),
        }
        file.write_all(&response.bytes)
            .map_err(|error| SessionError::Write {
                path: path.to_path_buf(),
                error,
            })?;
        done += got;
        let running = before.saturating_add(done);
        if running > cap {
            return Err(AcquisitionFailure::SizeCap {
                bytes: running,
                cap,
            }
            .into());
        }
        cx.progress("download", running, total)?;
    }
    if done == 0 {
        return Err(verify(format!("{url} is empty")));
    }
    Ok(before.saturating_add(done))
}
