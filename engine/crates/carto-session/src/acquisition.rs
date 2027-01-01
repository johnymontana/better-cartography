//! Add to Map as a cancellable network job (#336, ADR 0014, CAT-04, CAT-05).
//!
//! A reviewed [`AcquisitionPlan`] runs as one `JobKind::Import` job of
//! `catalog.acquisition.run`, labelled "Adding <layer name>", whose
//! `JobProgress.stage` strings are exactly the plan's [`Stage::as_str`]s in
//! order. Three steps, so that no lock and no History transaction is held
//! across network or decode work:
//!
//! 1. [`Session::begin_acquisition`], short and under the caller's lock:
//!    the plan is checked (its id recomputed, `acquirable`, the document at
//!    the plan's `frozen_at_revision`, the dataset in this session's
//!    catalog, a runner for its stages), the document's identity, data
//!    version, CRS and view are captured with a clone of its database, and
//!    the job is registered.
//! 2. [`AcquisitionSnapshot::prepare`], off the lock: the runner resolves
//!    the release, downloads in bounded ranges and verifies into a private
//!    staging directory, then the working copy is written into a private
//!    candidate database, keeping (with `clip`) only the features that
//!    intersect the plan's frozen area; geometry is not cut. Every stage
//!    boundary and every chunk checks for Cancel.
//! 3. [`Session::commit_acquisition`], under the lock: `add_layer` checks
//!    the document is still the one planned (identity, data, CRS, and
//!    revision equal to `frozen_at_revision`), then publishes the candidate
//!    database and the new layer as one Undo step, "Add “<name>”".
//!
//! Cancel or failure at any stage commits nothing and leaves the document
//! and its live database untouched; dropping a [`PreparedAcquisition`]
//! publishes nothing and removes its staging. The job's result is
//! `{layer_id, snapshot, duplicate_ids}`, the [`SourceSnapshot`] recording
//! what was delivered (#57 stores it on the layer).
//!
//! Only the providers in [`RUNNABLE_PROVIDERS`] run in this build: the
//! loopback `fixture` provider, Natural Earth (#339), whose pinned files
//! are read from raw.githubusercontent.com, Overture (#340), whose
//! GeoParquet row groups are read from S3, Copernicus GLO-30 (#353), whose
//! 1° tiles become a terrain layer ([`terrain`]), and AWS Terrain Tiles
//! (#352), whose Terrarium tiles become one managed terrain layer through
//! the same seam. A provider without a runner is refused with
//! [`AcquisitionFailure::ProviderUnavailable`] naming the issue that adds
//! it, before any request is sent.
//!
//! An elevation dataset's working copy is a terrain import instead of a
//! vector one ([`Working::Terrain`]): captured at begin with the same
//! checks, prepared off the lock at `clip_write` as a managed copy of the
//! area's tiles, and committed as the same one Undo step.

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use carto_catalog::{
    AcquisitionPlan, Blocker, Catalog, Completeness, CredentialRef, DatasetDescriptor,
    GeographicBounds, SourceSnapshot, Stage,
};
use serde::Serialize;

use crate::jobs::{JobRequest, JobSpec, JobTicket, Started};
use crate::terrain::{
    INITIAL_MAP_SCALE_DENOMINATOR, PreparedTerrainImport, TerrainGridRequest,
    TerrainImportSnapshot, TerrainImportSpec, TerrainReadControl, initial_preprocessing,
};
use crate::{
    JobHandle, JobId, LayerSummary, PreparedVectorImport, Session, SessionError,
    TerrainSourceOwnership, ValidationProblem, VectorImportSnapshot,
};

mod arcgis;
#[cfg(test)]
mod boundary_tests;
mod census;
#[cfg(test)]
mod census_tests;
pub(crate) mod checkpoint;
mod cog;
mod copernicus;
#[cfg(test)]
mod copernicus_tests;
#[cfg(test)]
mod credential_tests;
mod firms;
mod gebco;
mod hydrosheds;
mod lookout;
mod natural_earth;
mod natural_earth_cache;
#[cfg(test)]
mod natural_earth_tests;
mod offline;
#[cfg(test)]
mod offline_tests;
mod ogc_features;
#[cfg(test)]
mod ogc_features_tests;
mod transfer;
mod water;
#[cfg(test)]
mod water_tests;
// WMS/WMTS imagery (#348).
mod ogc_imagery;
#[cfg(test)]
mod ogc_imagery_tests;
pub(crate) mod osm;
mod overture;
#[cfg(test)]
mod overture_tests;
mod pinned_files;
// Service imagery → a managed raster layer (#347; #348 calls it).
mod land_cover;
mod raster_commit;
mod regional;
mod runner;
pub use land_cover::LocalCover;
pub use regional::{PreparedRegion, RegionalFile, RegionalVector};
pub(crate) mod naip;
mod requester_pays;
// A STAC true-colour composite (#347).
mod stac_imagery;
pub(crate) mod swiss;
pub(crate) use stac_imagery::envelope as project_envelope;
pub use stac_imagery::review::{PreparedSceneRead, VerifiedSceneRead};
#[cfg(test)]
mod stac_imagery_tests;
mod terrain;
mod terrain_tiles;
#[cfg(test)]
mod terrain_tiles_tests;
#[cfg(test)]
mod tests;
mod usgs_3dep;
#[cfg(test)]
mod usgs_3dep_tests;
mod usgs_project;

pub use offline::{
    OFFLINE_OPERATION, OfflineOutcome, OfflineSnapshot, PinnedAssetReport, PreparedOffline,
};
pub(crate) use ogc_features::usable_next;
pub(crate) use runner::authority_matches;
use runner::{AcquisitionRunner, Delivered, StageContext};
use terrain::TerrainRunner;

/// The capability row and job operation id.
pub const ACQUISITION_OPERATION: &str = "catalog.acquisition.run";

/// The providers whose plans run in this build: the loopback fixture and
/// Natural Earth (#339) on the pinned-files runner, Overture (#340) on its
/// GeoParquet runner, Copernicus (#353) on the terrain runner and AWS
/// Terrain Tiles (#352) on the terrain-tiles runner. The others add a
/// runner of their own and their id here, one per line.
#[rustfmt::skip]
pub(crate) const RUNNABLE_PROVIDERS: &[&str] = &[
    "fixture",
    "natural-earth",
    "gbopen",
    "census",
    "gnis",
    "firms",
    "usgs-water",
    "usgs-hydro",
    "fws-nwi",
    "osm",
    "osm-local",
    "hydrosheds",
    "copernicus",
    "swisstopo",
    "gebco",
    "aws",
    "overture",
    "arcgis",
    "ogc-features",
    "wfs",
    "stac",
    "naip",
    "worldcover",
    "usgs",
    "wms",
    "wmts",
];

/// The terrain import budget of an elevation acquisition (as
/// `terrain.layer.import`'s).
const TERRAIN_BUDGET: u64 = 128 * 1024 * 1024;

/// The read control of a raster composite's capture (#347); its token is
/// the job's cancel flag, its runner reads under the download cap.
const RASTER_READ_BUDGET: u64 = 256 * 1024 * 1024;

/// Bounds on one acquisition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcquisitionLimits {
    /// Most bytes downloaded in all (256 MiB): a larger file fails
    /// [`AcquisitionFailure::SizeCap`] before its body is read.
    pub max_download_bytes: u64,
    /// One byte-range request (256 KiB): what is in memory at once.
    pub chunk_bytes: usize,
    /// How long one request may take (30 s).
    pub request_timeout: Duration,
    /// Retries after a 429, each after `Retry-After` (1).
    pub max_retries_after_429: u32,
}

impl Default for AcquisitionLimits {
    fn default() -> Self {
        AcquisitionLimits {
            max_download_bytes: carto_catalog::DEFAULT_TRANSFER_CAP,
            chunk_bytes: carto_catalog::DOWNLOAD_CHUNK_BYTES as usize,
            request_timeout: Duration::from_secs(30),
            max_retries_after_429: 1,
        }
    }
}

/// What a job waits on before a retry; a manual clock in tests.
pub trait Sleeper: Send + Sync {
    fn sleep(&self, d: Duration);
}

/// How one acquisition runs. The default: [`AcquisitionLimits::default`],
/// a sleep that Cancel interrupts, no stage hook. Resumable transfers
/// stage under their locked checkpoint, all others in temporary storage.
#[derive(Clone, Default)]
pub struct AcquisitionOptions {
    /// Fresh, explicit approval for this Add on the named AWS profile.
    /// Never read from a plan, project, previous attempt or model request.
    pub aws_payer: Option<String>,
    #[cfg(test)]
    pub natural_earth_cache: Option<PathBuf>,
    pub limits: AcquisitionLimits,
    /// Temporary root for acquisitions without a durable checkpoint.
    pub staging_dir: Option<PathBuf>,
    pub sleeper: Option<Arc<dyn Sleeper>>,
    /// Called as each stage is entered, before its work (tests mark and
    /// cancel here).
    pub stage_hook: Option<Arc<dyn Fn(Stage) + Send + Sync>>,
}

/// Why an acquisition did not publish. Its text is the job's diagnostic.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum AcquisitionFailure {
    #[error("stale plan: document changed: plan frozen at {expected}, now {actual}; plan again")]
    StalePlan { expected: u64, actual: u64 },
    #[error("the plan cannot be acquired: {}", blocker_reasons(.blockers))]
    NotAcquirable { blockers: Vec<Blocker> },
    #[error("this provider's acquisition is not in this build ({owner})")]
    ProviderUnavailable { owner: String },
    #[error("throttled: retry after {}", retry_text(.retry_after_s))]
    Throttled { retry_after_s: Option<u64> },
    /// Sign-in, not quota: no secret for the plan's profile on this Mac
    /// (refused before any request), or the server refused the one sent
    /// (401/403: expired or revoked). Separate from [`Self::Throttled`].
    #[error("sign-in required: {}", credential_text(.credential, *.reason))]
    AuthRequired {
        credential: CredentialRef,
        reason: AuthReason,
    },
    #[error("the download is larger than the {cap}-byte limit ({bytes} bytes)")]
    SizeCap { bytes: u64, cap: u64 },
    #[error("timed out waiting for {location}")]
    Timeout { location: String },
    #[error("download failed{}: {message}", .status.map(|s| format!(" (HTTP {s})")).unwrap_or_default())]
    Transport {
        status: Option<u16>,
        message: String,
    },
    #[error("{location} changed while it was downloaded, again after a restart; try later")]
    Changed { location: String },
    #[error(
        "An RGB band changed since preview or could not be verified. Find scenes and preview the bands again."
    )]
    PreviewChanged,
    #[error("verification failed: {reason}")]
    Verify { reason: String },
    /// The delivered data holds no feature in the area (after clipping, or
    /// none at all): a valid empty result, not a transfer failure, and no
    /// licence to add an empty layer. The job ends without publishing.
    #[error("no features in the area; nothing was added")]
    NoFeatures,
}

fn blocker_reasons(blockers: &[Blocker]) -> String {
    blockers
        .iter()
        .map(Blocker::reason)
        .collect::<Vec<_>>()
        .join("; ")
}

fn retry_text(seconds: &Option<u64>) -> String {
    seconds.map_or_else(
        || "a while (the server gave no time)".into(),
        |s| format!("{s} s"),
    )
}

/// Why sign-in is required (#338); #347 and #356 build on the names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthReason {
    /// The plan's profile has no secret on this Mac: refused before any
    /// request was sent.
    NotConnected,
    /// The server refused the request (401/403): the key expired, was
    /// revoked, or none was sent to a server that wants one.
    Refused,
}

fn credential_text(credential: &CredentialRef, reason: AuthReason) -> String {
    match (credential, reason) {
        (CredentialRef::None, _) => "the server asked for a credential and none was given".into(),
        (CredentialRef::Required { provider_profile }, _) => {
            format!("connect a {provider_profile} profile")
        }
        (CredentialRef::Profile { profile_id }, AuthReason::Refused) => format!(
            "profile “{profile_id}” was refused (expired or revoked); reconnect it in Catalog > \
             Connections"
        ),
        (CredentialRef::Profile { profile_id }, AuthReason::NotConnected) => {
            format!("profile “{profile_id}” is not connected on this Mac")
        }
    }
}

impl AcquisitionFailure {
    /// A stable code for the failure, for callers that branch on it (the
    /// app's card, #347, #356): `auth_required` (sign-in) is never
    /// `throttled` (quota).
    pub fn code(&self) -> &'static str {
        match self {
            AcquisitionFailure::StalePlan { .. } => "stale_plan",
            AcquisitionFailure::NotAcquirable { .. } => "not_acquirable",
            AcquisitionFailure::ProviderUnavailable { .. } => "provider_unavailable",
            AcquisitionFailure::Throttled { .. } => "throttled",
            AcquisitionFailure::AuthRequired { .. } => "auth_required",
            AcquisitionFailure::SizeCap { .. } => "size_cap",
            AcquisitionFailure::Timeout { .. } => "timeout",
            AcquisitionFailure::Transport { .. } => "transport",
            AcquisitionFailure::Changed { .. } | AcquisitionFailure::PreviewChanged => "changed",
            AcquisitionFailure::Verify { .. } => "verify",
            AcquisitionFailure::NoFeatures => "no_features",
        }
    }
}

/// The document an acquisition was planned against, captured at begin.
struct Basis {
    document_id: carto_core::DocumentId,
    instance: u64,
}

/// A registered acquisition, ready to run off the lock.
pub struct AcquisitionSnapshot {
    job: JobHandle,
    publication: Option<Arc<carto_core::command::CommitControl>>,
    capture: RoleCapture,
    options: AcquisitionOptions,
}

/// What one plan's acquisition captures under the lock, without a job: the
/// checked plan and dataset, its runner, the working copy's snapshot, its
/// cancel flag, the document basis, the resolved credential and the tile
/// index. A recipe (#361) captures one per role under one job.
pub(crate) struct RoleCapture {
    local_osm: Option<Vec<std::path::PathBuf>>,
    transfer: Option<checkpoint::Request>,
    cancel: Arc<AtomicBool>,
    plan: AcquisitionPlan,
    descriptor: DatasetDescriptor,
    runner: Runner,
    working: Working,
    basis: Basis,
    /// The plan's profile's secret, resolved at begin (#338); only
    /// `StageContext::bearer_for` hands it out.
    credential: Option<crate::Secret>,
    /// The tile index the plan's provider planned from (#353).
    tile_index: Option<Arc<carto_catalog::CopernicusTileIndex>>,
}

/// One role's prepared working copy, not yet published: what
/// [`prepare_role`] returns.
pub(crate) struct RolePrepared {
    checkpoint: Option<checkpoint::Checkpoint>,
    cancel: Arc<AtomicBool>,
    plan: AcquisitionPlan,
    working: PreparedWorking,
    snapshot: SourceSnapshot,
    duplicate_ids: Vec<String>,
    basis: Basis,
    // Dropped last: the downloaded files.
    staging: tempfile::TempDir,
}

/// The working copy an acquisition writes: a vector import, or a terrain
/// import for an elevation dataset (#353).
enum Working {
    Vector(VectorImportSnapshot),
    Terrain(TerrainImportSnapshot),
    /// A managed raster composite (#347): the read control whose token is
    /// the job's cancel flag.
    Raster(TerrainReadControl),
}

/// [`Working`], prepared. One per job and moved, not stored in bulk, so
/// the size difference of its variants does not matter.
#[allow(clippy::large_enum_variant)]
enum PreparedWorking {
    Vector(PreparedVectorImport),
    Terrain(PreparedTerrainImport),
    Raster(raster_commit::PreparedRasterAcquisition),
    /// A checked live WMS/WMTS link (#348): nothing stored.
    RasterLink(raster_commit::PreparedRasterLink),
}

impl std::fmt::Debug for AcquisitionSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcquisitionSnapshot")
            .field("job", self.job.id())
            .field("plan_id", &self.capture.plan.plan_id)
            .field("credential", &self.capture.credential)
            .finish_non_exhaustive()
    }
}

/// A downloaded, verified and area-filtered working copy, not yet published.
/// Dropping it publishes nothing, removes its staging and ends the job
/// (cancelled when a cancel was requested, else failed).
pub struct PreparedAcquisition {
    // Transient only. Never put a secret or its fingerprint in a receipt,
    // journal, debug rendering or checkpoint.
    grant: Option<String>,
    checkpoint: Option<checkpoint::Checkpoint>,
    job: JobHandle,
    publication: Option<Arc<carto_core::command::CommitControl>>,
    cancel: Arc<AtomicBool>,
    plan: AcquisitionPlan,
    working: PreparedWorking,
    snapshot: SourceSnapshot,
    duplicate_ids: Vec<String>,
    hook: Option<Arc<dyn Fn(Stage) + Send + Sync>>,
    basis: Basis,
    // Dropped last: the downloaded files.
    _staging: tempfile::TempDir,
}

/// A published acquisition.
#[derive(Debug, Clone, Serialize)]
pub struct AcquisitionOutcome {
    pub job_id: JobId,
    pub layer: LayerSummary,
    pub snapshot: SourceSnapshot,
    pub duplicate_ids: Vec<String>,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// The issue that adds acquisition for `provider_id` (or, for an unknown
/// provider, the stage shape it declares).
fn pending_owner(provider_id: &str, stages: &[Stage]) -> &'static str {
    match provider_id {
        "natural-earth" => "#339",
        "hydrosheds" => "#345",
        "census" => "#344",
        "gnis" | "ffla" => "#991",
        "osm" | "osm-local" => "#342",
        "overture" => "#340",
        "copernicus" => "#353",
        "gebco" => "#357",
        "aws" => "#352",
        "worldcover" => "#1160",
        "stac" => "#347",
        "naip" => "#1156",
        "usgs" => "#354",
        "wms" | "wmts" => "#348",
        _ if stages.contains(&Stage::ReadFooters) => "#340",
        _ if stages.contains(&Stage::ListTiles) => "#353",
        _ => "#58",
    }
}

/// A runner: one that writes a vector working copy, a terrain one, or a
/// managed raster (#347).
#[derive(Clone, Copy)]
enum Runner {
    Vector(&'static dyn AcquisitionRunner),
    Terrain(&'static dyn TerrainRunner),
    Raster(&'static dyn raster_commit::RasterRunner),
    /// A live raster link (#348): stores nothing; its working copy is
    /// [`Working::Raster`]'s cancel control.
    RasterLink(&'static dyn raster_commit::RasterLinkRunner),
}

impl Runner {
    fn stages(&self) -> &'static [Stage] {
        match self {
            Runner::Vector(r) => r.stages(),
            Runner::Terrain(r) => r.stages(),
            Runner::Raster(r) => r.stages(),
            Runner::RasterLink(r) => r.stages(),
        }
    }
}

/// The live-link stages of an imagery plan (#348).
const LIVE_STAGES: &[Stage] = &[Stage::ResolveRelease, Stage::Verify, Stage::AddLayer];

/// The runner for a plan's dataset (ADR 0014's table): by provider, one arm
/// each, then checked against the plan's stage list; `None` when the stages
/// are not the runner's. A tiled dataset (`xyz`, #352) runs on the
/// terrain-tiles runner: Copernicus and AWS share a stage list, so dispatch
/// cannot be by stages alone.
fn runner_for(descriptor: &DatasetDescriptor, stages: &[Stage]) -> Option<Runner> {
    let runner = match descriptor.provider_id.as_str() {
        "swisstopo" => Runner::Terrain(&swiss::SwissRunner),
        "natural-earth" if descriptor.id == carto_catalog::natural_earth::RELIEF_ID => {
            Runner::Raster(&natural_earth::ReliefRunner)
        }
        "gadm" => return None,
        "gebco" => Runner::Terrain(&gebco::GebcoRunner),
        "copernicus" => Runner::Terrain(&copernicus::CopernicusRunner),
        "firms" => Runner::Vector(&firms::FirmsRunner),
        "usgs-water" | "usgs-hydro" | "fws-nwi" => Runner::Vector(&water::WaterRunner),
        "overture" => Runner::Vector(&overture::OvertureRunner),
        "arcgis" => Runner::Vector(&arcgis::ArcgisRunner),
        "ogc-features" | "wfs" => Runner::Vector(&ogc_features::OgcFeaturesRunner),
        "naip" => Runner::Raster(&naip::Naip),
        "worldcover" => Runner::Raster(&land_cover::WorldCover),
        "stac" => Runner::Raster(&stac_imagery::StacImageryRunner),
        "usgs" => Runner::Terrain(&usgs_3dep::ThreeDepRunner),
        "wms" | "wmts" if stages == LIVE_STAGES => {
            Runner::RasterLink(&ogc_imagery::OgcImageryLiveRunner)
        }
        "wmts" => Runner::Raster(&ogc_imagery::OgcImageryTilesRunner),
        "wms" => Runner::Raster(&ogc_imagery::OgcImageryRunner),
        _ if descriptor.xyz.is_some() => Runner::Terrain(&terrain_tiles::TerrainTilesRunner),
        _ => Runner::Vector(&pinned_files::PinnedFilesRunner),
    };
    (stages == runner.stages()).then_some(runner)
}

/// What adding `plan` keeps, stated before the add (#779): the same text the
/// runner [`runner_for`] chooses records as `SourceSnapshot.delivered_detail`,
/// from the same function, so a comparison and the source record never
/// disagree. A runner that measures its delivery during the job (pinned
/// files, OGC features, STAC, WMS/WMTS) gives unknown with the reason. Never
/// a measurement; sends nothing.
pub(crate) fn planned_delivery(
    descriptor: &DatasetDescriptor,
    plan: &AcquisitionPlan,
) -> carto_catalog::Estimate<String> {
    use carto_catalog::Estimate;
    if let Some(boundary) = &descriptor.boundary
        && descriptor.unavailable.is_none()
    {
        return Estimate::known(boundary.detail());
    }
    if let Some(edition) = &descriptor.natural_earth {
        return Estimate::known(edition.detail());
    }
    match descriptor.provider_id.as_str() {
        "worldcover" => Estimate::known(land_cover::DETAIL.to_owned()),
        "swisstopo" => plan
            .requested_detail
            .clone()
            .map(Estimate::known)
            .unwrap_or_else(|| Estimate::unknown("Review the survey and spacing.")),
        "gebco" => Estimate::known(gebco::detail(descriptor)),
        "copernicus" => {
            let Some(product) = carto_catalog::CopernicusProduct::from_id(&descriptor.id) else {
                return Estimate::unknown("unrecognised Copernicus product");
            };
            let b = &plan.area.bounds;
            if b.north > 50.0 || b.south < -50.0 {
                Estimate::known_with(
                    copernicus::delivered_detail(product).to_owned(),
                    "above 50° latitude the longitudinal spacing is wider; measured from each \
                     tile during the add",
                )
            } else {
                Estimate::known(copernicus::delivered_detail(product).to_owned())
            }
        }
        carto_catalog::hydrosheds::PROVIDER => match &descriptor.detail {
            Some(detail) => Estimate::known_with(detail.clone(), descriptor.summary.clone()),
            None => Estimate::unknown(DELIVERY_MEASURED_DURING_ADD),
        },
        "overture" => Estimate::known_with(
            overture::OVERTURE_DELIVERED_CLAUSE.to_string(),
            "the bytes read are measured from the parts' footers during the add",
        ),
        "usgs" => match carto_catalog::three_dep_product(&descriptor.product) {
            Some(p) => Estimate::known(usgs_3dep::delivered_detail(
                p.native_resolution,
                p.native_resolution_m,
            )),
            None => Estimate::unknown("not a supported 3DEP product in this build"),
        },
        "ogc-features" | "wfs" | "stac" | "wms" | "wmts" => {
            Estimate::unknown(DELIVERY_MEASURED_DURING_ADD)
        }
        _ => match (&descriptor.xyz, plan.zoom) {
            (Some(xyz), Some(zoom)) => Estimate::known(terrain_tiles::delivered_detail(xyz, zoom)),
            _ => Estimate::unknown(DELIVERY_MEASURED_DURING_ADD),
        },
    }
}

/// Why [`planned_delivery`] is unknown for a runner that measures it.
pub(crate) const DELIVERY_MEASURED_DURING_ADD: &str =
    "measured during the add; the layer's Source section shows it";

impl Session {
    /// The catalog search, describe, plan and acquisition read: the bundled
    /// descriptors unless [`set_acquisition_catalog`](Self::set_acquisition_catalog)
    /// gave another.
    pub(crate) fn catalog(&self) -> &Catalog {
        self.acquisition_catalog
            .as_deref()
            .unwrap_or_else(|| Catalog::bundled())
    }

    /// Search, describe, plan and acquire from `catalog` instead of the
    /// bundled one: the bundled providers plus a test provider, for the
    /// loopback fixture (tests, `carto catalog … --fixture-base-url`, the
    /// app's debug QA root). Kept when another document is opened.
    pub fn set_acquisition_catalog(&mut self, catalog: Arc<Catalog>) {
        self.acquisition_catalog = Some(catalog);
    }

    /// The bundled catalog plus [`carto_catalog::FixtureProvider::pack`]
    /// served from `base_url` (`http://127.0.0.1:PORT`); `None` restores
    /// the bundled catalog. Debug QA and tests only: the fixture is never
    /// bundled.
    pub fn set_catalog_fixture_base_url(
        &mut self,
        base_url: Option<&str>,
    ) -> Result<(), SessionError> {
        let Some(base_url) = base_url else {
            self.acquisition_catalog = None;
            return Ok(());
        };
        if !url::Url::parse(base_url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some_and(crate::catalog_service::loopback)
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/"
        }) {
            return Err(SessionError::Other(
                "the fixture base URL must be a loopback http(s) origin".into(),
            ));
        }
        let bundled = Catalog::from_json(carto_catalog::BUNDLED_DESCRIPTORS)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        let cached_on = bundled.cached_on().to_string();
        let mut providers = bundled.into_providers();
        providers.push(Box::new(carto_catalog::FixtureProvider::pack(base_url)));
        // With the fixture recipe (#361), so the debug QA root and the CLI
        // can run a grouped add offline.
        let catalog = Catalog::from_providers(providers, cached_on)
            .map_err(|e| SessionError::Other(e.to_string()))?
            .with_recipes(vec![carto_catalog::fixture_recipe()]);
        self.acquisition_catalog = Some(Arc::new(catalog));
        Ok(())
    }

    /// The bundled catalog with Natural Earth's pinned files read from
    /// `base_url` (`http://127.0.0.1:PORT`, serving `<product>.geojson`)
    /// instead of raw.githubusercontent.com, through
    /// [`carto_catalog::natural_earth_rebased`]: release, licence, bytes and
    /// SHA-256 are kept, so Verify still checks the pinned file. `None`
    /// restores the bundled catalog. Tests and `carto catalog add
    /// --natural-earth-base-url` only; never a default.
    ///
    /// It does not compose with
    /// [`set_catalog_fixture_base_url`](Self::set_catalog_fixture_base_url):
    /// each rebuilds from the bundled catalog, so the last call wins.
    pub fn set_catalog_natural_earth_base_url(
        &mut self,
        base_url: Option<&str>,
    ) -> Result<(), SessionError> {
        let Some(base_url) = base_url else {
            self.acquisition_catalog = None;
            return Ok(());
        };
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(SessionError::Other(
                "the Natural Earth base URL must be http(s)".into(),
            ));
        }
        let rebased = carto_catalog::natural_earth_rebased(base_url)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        let bundled = Catalog::from_json(carto_catalog::BUNDLED_DESCRIPTORS)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        let cached_on = bundled.cached_on().to_string();
        let mut providers: Vec<_> = bundled
            .into_providers()
            .into_iter()
            .filter(|p| p.id() != carto_catalog::NATURAL_EARTH_PROVIDER_ID)
            .collect();
        providers.push(Box::new(rebased));
        let catalog = Catalog::from_providers(providers, cached_on)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        self.acquisition_catalog = Some(Arc::new(catalog));
        Ok(())
    }

    /// The bundled catalog with AWS Terrain Tiles read from `base_url`
    /// (`http://127.0.0.1:PORT`, serving `<z>/<x>/<y>.png`) instead of S3,
    /// through [`carto_catalog::terrain_tiles_rebased`]; release, licence
    /// and zoom range are kept. `None` restores the bundled catalog. Tests
    /// and `carto catalog add --terrain-tiles-base-url` only; never a
    /// default. Like the other overrides, the last call wins.
    pub fn set_catalog_terrain_tiles_base_url(
        &mut self,
        base_url: Option<&str>,
    ) -> Result<(), SessionError> {
        self.set_catalog_terrain_tiles(base_url, None)
    }

    /// [`set_catalog_terrain_tiles_base_url`](Self::set_catalog_terrain_tiles_base_url)
    /// with tiles of `tile_size` pixels (the committed fixture tiles are 16).
    pub(crate) fn set_catalog_terrain_tiles(
        &mut self,
        base_url: Option<&str>,
        tile_size: Option<u32>,
    ) -> Result<(), SessionError> {
        let Some(base_url) = base_url else {
            self.acquisition_catalog = None;
            return Ok(());
        };
        let rebased = carto_catalog::terrain_tiles_rebased(base_url, tile_size)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        self.replace_catalog_provider(Box::new(rebased))
    }

    /// The bundled catalog with Overture read from `base_url`
    /// (`http://127.0.0.1:PORT`) instead of S3, through
    /// [`carto_catalog::overture_rebased`]: Places gets the fixture pack's
    /// two GeoParquet parts at `<base>/release/<release>/theme=places/
    /// type=place/part-{0,1}.parquet`; release, licence and stages are kept.
    /// `None` restores the bundled catalog. Tests and `carto catalog add
    /// --overture-base-url` only; never a default. Like the other overrides
    /// it rebuilds from the bundled catalog, so the last call wins.
    pub fn set_catalog_overture_base_url(
        &mut self,
        base_url: Option<&str>,
    ) -> Result<(), SessionError> {
        let Some(base_url) = base_url else {
            self.acquisition_catalog = None;
            return Ok(());
        };
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(SessionError::Other(
                "the Overture base URL must be http(s)".into(),
            ));
        }
        let rebased = carto_catalog::overture_rebased(base_url)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        self.replace_catalog_provider(Box::new(rebased))
    }

    /// The bundled catalog with Copernicus GLO-30's tiles read from
    /// `base_url` (`http://127.0.0.1:PORT`, serving `<name>/<name>.tif`)
    /// instead of copernicus-dem-30m.s3.amazonaws.com, through
    /// [`carto_catalog::copernicus_rebased`]: release, licence, elevation
    /// facts and the tile index are kept. `None` restores the bundled
    /// catalog. Tests and `carto catalog add --copernicus-base-url` only;
    /// never a default. Like the other overrides it rebuilds from the
    /// bundled catalog, so the last call wins.
    pub fn set_catalog_copernicus_base_url(
        &mut self,
        base_url: Option<&str>,
    ) -> Result<(), SessionError> {
        let Some(base_url) = base_url else {
            self.acquisition_catalog = None;
            return Ok(());
        };
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(SessionError::Other(
                "the Copernicus base URL must be http(s)".into(),
            ));
        }
        let rebased = carto_catalog::copernicus_rebased(base_url)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        self.replace_catalog_provider(Box::new(rebased))
    }

    /// The bundled catalog with the provider of `provider`'s id replaced
    /// (tests: a rebased provider with its own tile index).
    pub(crate) fn replace_catalog_provider(
        &mut self,
        provider: Box<dyn carto_catalog::Provider>,
    ) -> Result<(), SessionError> {
        let bundled = Catalog::from_json(carto_catalog::BUNDLED_DESCRIPTORS)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        let cached_on = bundled.cached_on().to_string();
        let mut providers: Vec<_> = bundled
            .into_providers()
            .into_iter()
            .filter(|p| p.id() != provider.id())
            .collect();
        providers.push(provider);
        let catalog = Catalog::from_providers(providers, cached_on)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        self.acquisition_catalog = Some(Arc::new(catalog));
        Ok(())
    }

    /// Ask every live `catalog.acquisition.run` job to stop, as Cancel
    /// does: its download stops at the next chunk or callback and nothing
    /// is published. Called when the document closes (the window's close
    /// and the session's drop), so a download never outlives its document.
    /// Returns how many jobs were asked.
    pub fn cancel_acquisitions(&self) -> usize {
        let live: Vec<String> = self
            .jobs
            .list()
            .into_iter()
            .filter(|r| {
                [
                    Some(ACQUISITION_OPERATION),
                    Some(REFRESH_PREVIEW_OPERATION),
                    Some(RECIPE_OPERATION),
                ]
                .contains(&r.operation_id.as_deref())
                    && !r.state.is_terminal()
            })
            .map(|r| r.id.to_string())
            .collect();
        live.iter()
            .filter(|id| self.jobs.cancel(id).unwrap_or(false))
            .count()
    }

    /// `request` with its idempotency key moved past any cancelled or
    /// failed acquisition it names, for a caller whose key is the plan's id
    /// (the app's Add to Map, #52): a second click while the job is live,
    /// or after it completed, still replays that job, but Add after Cancel
    /// or a failure starts a new one instead of returning the ended job.
    /// The retry key is `<key>#<n>`, the first that names no ended job.
    pub fn acquisition_retry_request(&self, request: JobRequest) -> JobRequest {
        self.retry_request_for(ACQUISITION_OPERATION, request)
    }

    /// Check `plan` and register its job; see the module documentation.
    /// A retried idempotency key returns the recorded job
    /// ([`Started::Existing`]) before the plan is checked, so a replay
    /// after the add (the document has moved on) is not refused as stale.
    pub fn begin_acquisition(
        &self,
        plan: AcquisitionPlan,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<AcquisitionSnapshot>, SessionError> {
        self.begin_acquisition_job(plan, request, options, false, None)
    }

    /// Resume a host-reviewed plan and the exact paused attempt the user saw.
    /// A new key keeps an interrupted prior process from replaying its job.
    pub fn begin_acquisition_resume(
        &self,
        plan: AcquisitionPlan,
        prior_job_id: &str,
        options: AcquisitionOptions,
    ) -> Result<Started<AcquisitionSnapshot>, SessionError> {
        self.begin_acquisition_job(
            plan,
            JobRequest::default(),
            options,
            false,
            Some(checkpoint::Review::Resume(prior_job_id.to_owned())),
        )
    }

    /// Host confirmation to discard only the paused attempt the user saw.
    /// A previous process's unfinished journal entry may be UnknownEffect, so
    /// do not submit the original plan key as an ordinary Add.
    pub fn begin_acquisition_restart(
        &self,
        plan: AcquisitionPlan,
        prior_job_id: &str,
        options: AcquisitionOptions,
    ) -> Result<Started<AcquisitionSnapshot>, SessionError> {
        self.begin_acquisition_job(
            plan,
            JobRequest::default(),
            options,
            false,
            Some(checkpoint::Review::Restart(prior_job_id.to_owned())),
        )
    }

    /// Synchronous host counterpart for the CLI.
    pub fn resume_acquisition(
        &mut self,
        plan: AcquisitionPlan,
        prior_job_id: &str,
        options: AcquisitionOptions,
    ) -> Result<AcquisitionOutcome, SessionError> {
        self.retry_acquisition(
            plan,
            checkpoint::Review::Resume(prior_job_id.to_owned()),
            options,
        )
    }

    /// Discard the exact reviewed paused attempt and begin a fresh CLI Add.
    pub fn restart_acquisition(
        &mut self,
        plan: AcquisitionPlan,
        prior_job_id: &str,
        options: AcquisitionOptions,
    ) -> Result<AcquisitionOutcome, SessionError> {
        self.retry_acquisition(
            plan,
            checkpoint::Review::Restart(prior_job_id.to_owned()),
            options,
        )
    }

    fn retry_acquisition(
        &mut self,
        plan: AcquisitionPlan,
        review: checkpoint::Review,
        options: AcquisitionOptions,
    ) -> Result<AcquisitionOutcome, SessionError> {
        let snapshot = self
            .begin_acquisition_job(plan, JobRequest::default(), options, true, Some(review))?
            .into_new()?;
        self.commit_acquisition(snapshot.prepare()?)
    }

    fn begin_acquisition_job(
        &self,
        mut plan: AcquisitionPlan,
        request: JobRequest,
        mut options: AcquisitionOptions,
        inline: bool,
        review: Option<checkpoint::Review>,
    ) -> Result<Started<AcquisitionSnapshot>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        // Service discovery and the user's licence entry may be newer than
        // the reviewed plan. Reconcile only their generated dates before
        // running the normal catalog, revision and transfer checks.
        transfer::refresh_service_dates(self, &mut plan);
        let mut capture = self.capture_role(&plan)?;
        if plan.dataset_id == carto_catalog::LANDSAT_DATASET
            || carto_catalog::naip::IDS.contains(&plan.dataset_id.as_str())
        {
            requester_pays::check_consent(
                &plan,
                capture.credential.as_ref(),
                options.aws_payer.as_deref(),
            )?;
        } else if options.aws_payer.is_some() {
            return Err(SessionError::Other(
                "Only bundled Landsat and NAIP imagery accept Requester Pays approval.".into(),
            ));
        }
        if let Some(limit) = plan.transfer.as_ref().and_then(|t| t.max_download_bytes) {
            options.limits.max_download_bytes = options.limits.max_download_bytes.min(limit);
        }
        if self.job_journal_root.is_some()
            && let Some(budget) = plan
                .transfer
                .as_ref()
                .and_then(|t| t.checkpoint_budget.as_ref())
        {
            options.limits.max_download_bytes =
                options.limits.max_download_bytes.min(budget.body_bytes);
            options.limits.chunk_bytes =
                options.limits.chunk_bytes.min(budget.buffer_bytes as usize);
        }
        capture.transfer =
            self.transfer_request(&plan, &capture.descriptor, &options.limits, review)?;
        let flag = capture.cancel.clone();
        // A job Cancel and the document lifecycle share this gate. Controlled
        // Agent dispatch keeps its own, independent Stop and ordering permit.
        // Paid S3 reads cannot resume, so they have no transfer checkpoint
        // to supply this gate when Cancel arrives during raster adoption.
        let publication = if plan.dataset_id == carto_catalog::lookout::DATASET
            || matches!(plan.provider_id.as_str(), "osm" | "osm-local")
            || capture.descriptor.provider_id == "firms"
            || capture.transfer.is_some()
            || options.aws_payer.is_some()
        {
            Some(self.agent_document_control().native_commit_control()?)
        } else {
            None
        };
        let stop = publication.clone();
        let mut spec = JobSpec::import(ACQUISITION_OPERATION, request)
            .labelled(format!("Adding {}", plan.layer_name))
            .on_cancel(move || {
                if let Some(gate) = &stop {
                    gate.stop();
                }
                flag.store(true, Ordering::Release);
            });
        if inline {
            spec = spec.run_inline();
        }
        let job = match self.register_job_with_read_cancellation(spec, &capture.cancel)? {
            JobTicket::New(handle) => handle,
            JobTicket::Existing(record) => return Ok(Started::Existing(record)),
        };
        Ok(Started::New(AcquisitionSnapshot {
            job,
            publication,
            capture,
            options,
        }))
    }

    /// Check `plan` and capture what its acquisition reads, under the lock
    /// and without registering a job: the plan's checks, its credential,
    /// the working copy's snapshot, the cancel flag and the tile index.
    pub(crate) fn capture_role(&self, plan: &AcquisitionPlan) -> Result<RoleCapture, SessionError> {
        let (descriptor, runner) = self.check_plan(plan)?;
        let credential = self.plan_credential(plan, &descriptor)?;
        let (working, cancel) = match runner {
            Runner::Vector(_) => (
                Working::Vector(self.snapshot_vector_import(
                    std::path::Path::new("acquisition"),
                    Some(&plan.layer_name),
                )?),
                Arc::new(AtomicBool::new(false)),
            ),
            Runner::Terrain(_) => {
                let control = TerrainReadControl::new(TERRAIN_BUDGET)?;
                // One flag: Cancel reaches the download and the terrain read.
                let cancel = control.cancellation_token().clone();
                let snapshot =
                    self.snapshot_terrain_import_unrecorded(self.terrain_spec(plan)?, control)?;
                (Working::Terrain(snapshot), cancel)
            }
            Runner::Raster(_) | Runner::RasterLink(_) => {
                let control = TerrainReadControl::new(RASTER_READ_BUDGET)?;
                // One flag: Cancel reaches the range reads too.
                let cancel = control.cancellation_token().clone();
                (Working::Raster(control), cancel)
            }
        };
        let tile_index = self
            .catalog()
            .provider(&plan.provider_id)
            .and_then(|p| p.tile_index(&plan.dataset_id));
        Ok(RoleCapture {
            local_osm: self.osm_paths(&descriptor)?,
            transfer: None,
            cancel,
            descriptor,
            runner,
            working,
            basis: Basis {
                document_id: self.document_id(),
                instance: self.terrain_instance(),
            },
            plan: plan.clone(),
            credential,
            tile_index,
        })
    }

    /// The terrain import an elevation acquisition prepares (#353): a
    /// managed copy, gridded at the source's native resolution in the first
    /// projected metric CRS the projection suggestions give for the area
    /// (refused when there is none), at the map's scale now; its sources
    /// are the tiles, filled in after the download.
    fn terrain_spec(&self, plan: &AcquisitionPlan) -> Result<TerrainImportSpec, SessionError> {
        // 3DEP files are NAD83 lon/lat: a NAD83 UTM zone needs no datum
        // shift (#354). Federal terrain stays entirely on its LV95 lattice.
        let crs = if plan.dataset_id == carto_catalog::swiss::ID {
            Some("EPSG:2056".to_string())
        } else if plan.provider_id == carto_catalog::USGS_PROVIDER_ID {
            carto_catalog::nad83_utm_crs_for(&plan.area.bounds)
        } else {
            terrain::processing_crs_for(&plan.area.bounds)
        };
        let crs = crs.ok_or_else(|| {
            problem(
                "/plan/area",
                "unsupported",
                "no projected metric CRS suits this area for terrain processing; choose a \
                 smaller area",
            )
        })?;
        let resolution_m = self
            .catalog()
            .describe(&plan.dataset_id)
            .and_then(|d| d.elevation.as_ref())
            .and_then(|e| e.native_resolution_m)
            .or_else(|| {
                plan.service_options
                    .as_ref()?
                    .survey
                    .as_ref()
                    .map(|s| s.choice.spacing.metres())
            })
            // GEBCO cells span 15 arc-seconds, about 464 m north-south.
            // Keep the projected display close to this spacing. The native
            // geographic grid remains untouched in the managed source.
            .unwrap_or(if plan.provider_id == "gebco" {
                464.0
            } else {
                30.0
            });
        let map_scale_denominator = self
            .host_context()
            .map(|h| h.canvas_size)
            .filter(|(w, h)| *w > 0 && *h > 0)
            .map(|(w, h)| self.view_scale_denominator(w, h))
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(INITIAL_MAP_SCALE_DENOMINATOR);
        Ok(TerrainImportSpec {
            sources: Vec::new(),
            ownership: TerrainSourceOwnership::ManagedCopy,
            processing: TerrainGridRequest::SourceExtent {
                crs: carto_core::Crs::parse_auth_string(&crs),
                resolution_m,
            },
            preprocessing: initial_preprocessing(),
            map_scale_denominator,
            pipeline: None,
            parent: None,
            index: None,
        })
    }

    /// The secret of the plan's profile, resolved now, under the lock and
    /// before a job is registered or anything is sent (#338). Only for a
    /// dataset that needs a credential, and only from a stored profile of
    /// the provider profile it needs; otherwise `AuthRequired` with
    /// `NotConnected`.
    fn plan_credential(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
    ) -> Result<Option<crate::Secret>, SessionError> {
        self.credential_for(&plan.credential, descriptor)
    }

    /// [`plan_credential`](Self::plan_credential) for a credential
    /// reference recorded elsewhere (a layer's source snapshot, #359).
    fn credential_for(
        &self,
        credential: &CredentialRef,
        descriptor: &DatasetDescriptor,
    ) -> Result<Option<crate::Secret>, SessionError> {
        let (Some(needed), CredentialRef::Profile { profile_id }) =
            (crate::credentials::needed_profile(descriptor), credential)
        else {
            return Ok(None);
        };
        if !carto_catalog::is_profile_id(profile_id) {
            return Err(problem(
                "/credential",
                "format",
                "Choose a valid account in Catalog > Connections.",
            ));
        }
        let refused = || AcquisitionFailure::AuthRequired {
            credential: credential.clone(),
            reason: AuthReason::NotConnected,
        };
        if needed == "firms"
            && (descriptor.provider_id != "firms"
                || carto_catalog::firms::days(&descriptor.id).is_err()
                || descriptor.source_location != carto_catalog::firms::ENDPOINT
                || descriptor.network.destination_host != carto_catalog::firms::HOST)
        {
            return Err(refused().into());
        }
        let expected = crate::ConnectionProfile {
            profile_id: profile_id.clone(),
            provider_profile: needed.to_owned(),
        };
        let secret = self
            .credential_store
            .as_ref()
            .ok_or_else(refused)?
            .resolve_for(&expected, &descriptor.network.destination_host)
            .map_err(|_| refused())?;
        Ok(Some(secret))
    }

    /// The checks [`begin_acquisition`](Self::begin_acquisition) makes, in
    /// order: the id, the plan's consistency, its blockers, the revision,
    /// the dataset and release, the provider.
    fn check_plan(
        &self,
        plan: &AcquisitionPlan,
    ) -> Result<(DatasetDescriptor, Runner), SessionError> {
        self.check_plan_for_area(plan, None)
    }

    /// A refresh uses the area stored with its source, even if the viewport
    /// or selection has since changed. Only the session supplies this value.
    fn check_plan_for_area(
        &self,
        plan: &AcquisitionPlan,
        recorded: Option<&carto_catalog::Area>,
    ) -> Result<(DatasetDescriptor, Runner), SessionError> {
        crate::catalog_service::check_firms_input("/plan/dataset_id", &plan.dataset_id)?;
        crate::catalog_service::check_firms_input("/plan/layer_name", &plan.layer_name)?;
        let recomputed = plan.expected_id();
        if plan.plan_id != recomputed {
            return Err(problem(
                "/plan_id",
                "mismatch",
                "the plan's id does not match its contents; use the plan exactly as \
                 catalog.acquisition.preview returned it",
            ));
        }
        if !plan.is_consistent() || plan.layer_name.trim().is_empty() {
            return Err(problem(
                "/plan",
                "range",
                "the plan is inconsistent (its acquirable flag, blockers or area); plan again",
            ));
        }
        if !plan.acquirable {
            return Err(AcquisitionFailure::NotAcquirable {
                blockers: plan.blockers.clone(),
            }
            .into());
        }
        if self.revision() != plan.area.frozen_at_revision {
            return Err(AcquisitionFailure::StalePlan {
                expected: plan.area.frozen_at_revision,
                actual: self.revision(),
            }
            .into());
        }
        let descriptor = self
            .catalog_for_dataset(&plan.dataset_id)
            .describe(&plan.dataset_id)
            .ok_or_else(|| {
                problem(
                    "/plan/dataset_id",
                    "missing_target",
                    format!("no catalog dataset {}", plan.dataset_id),
                )
            })?;
        if descriptor.release.id != plan.release.id || descriptor.provider_id != plan.provider_id {
            if descriptor.provider_id == plan.provider_id
                && let Some(review) =
                    carto_catalog::OvertureReleaseReview::for_release(descriptor, &plan.release.id)
            {
                return Err(problem("/plan/release", "stale", review.message));
            }
            return Err(problem(
                "/plan/release",
                "stale",
                format!(
                    "the plan is for release {} of {}, the catalog has {}; plan again",
                    plan.release.id, plan.dataset_id, descriptor.release.id
                ),
            ));
        }
        if let Some(reason) = self.registry_blocker(&plan.dataset_id) {
            return Err(problem("/plan/release", "stale", reason));
        }
        self.check_plan_matches_catalog(plan)?;
        self.check_scene_previews(plan)?;
        // A plan ID covers the frozen envelope, but cannot prove the
        // envelope was derived from these inputs in this document. The
        // same review applies even when no checkpoint may be stored.
        if plan.transfer.is_some() {
            // A feature-bound corridor records the generated vertices in
            // the frozen plan. Re-read the binding alone, then compare the
            // entire result, including the vertices, to the reviewed area.
            let mut kind = plan.area.kind.clone();
            if let carto_catalog::AreaKind::RouteCorridor {
                feature: Some(_),
                line,
                ..
            } = &mut kind
            {
                line.clear();
            }
            let matches_area = match recorded {
                Some(area) => area == &plan.area,
                None => {
                    matches!(self.freeze_area(kind)?, crate::catalog::Frozen::Area(area) if area == plan.area)
                }
            };
            if !matches_area {
                return Err(problem(
                    "/plan/area",
                    "stale",
                    "the transfer area changed, review a fresh plan",
                ));
            }
        }
        let owner = pending_owner(&plan.provider_id, &plan.stages);
        if !RUNNABLE_PROVIDERS.contains(&plan.provider_id.as_str()) {
            return Err(AcquisitionFailure::ProviderUnavailable {
                owner: owner.into(),
            }
            .into());
        }
        let runner = runner_for(descriptor, &plan.stages).ok_or_else(|| {
            SessionError::from(AcquisitionFailure::ProviderUnavailable {
                owner: owner.into(),
            })
        })?;
        Ok((descriptor.clone(), runner))
    }

    /// The catalog's own plan for `plan`'s request (dataset, area, clip,
    /// layer name, credential, zoom), compared with what the caller sent: the
    /// plan id covers only the request, so a hand-edited plan could
    /// otherwise drop a blocker or record a licence, attribution,
    /// destination or stage list the catalog never gave (#731, from #808).
    /// Live estimates and `cached_on` may differ. Pinned file sizes and
    /// survey tile counts are part of their respective reviews.
    fn check_plan_matches_catalog(&self, plan: &AcquisitionPlan) -> Result<(), SessionError> {
        let request = carto_catalog::PlanRequest {
            dataset_id: plan.dataset_id.clone(),
            area: plan.area.kind.clone(),
            clip: plan.clip,
            area_rule: plan.area_rule,
            layer_name: Some(plan.layer_name.clone()),
            credential: plan.credential.clone(),
            // A tiled plan is re-planned at its own zoom (#352).
            zoom: plan.zoom,
            // A STAC plan with its own normalized imagery request (#347).
            service_options: plan.service_options.clone(),
            // An imagery plan with its own resolved options (#348).
            ogc_imagery: plan
                .ogc_imagery
                .as_ref()
                .map(|i| carto_catalog::OgcImageryRequest {
                    style: Some(i.style.clone()),
                    crs: Some(i.crs.identifier.clone()),
                    format: Some(i.format.clone()),
                    time: i.time.clone(),
                    elevation: i.elevation.clone(),
                    resolution: Some(i.requested_resolution),
                    tile_matrix_set: i.tile_matrix_set.clone(),
                    tile_matrix: i.tile_matrix.clone(),
                    transparent: Some(i.transparent),
                    storage: Some(i.storage.mode),
                    keep_partial: i.keep_partial,
                }),
        };
        let expected = self
            .catalog_for_dataset(&plan.dataset_id)
            .plan(&request, plan.area.clone())
            .map_err(|_| {
                problem(
                    "/plan",
                    "stale",
                    "the installed catalog cannot reproduce this plan. Review it again in Catalog.",
                )
            })?;
        let mut expected = self.refine_imagery_plan(&request, expected)?;
        if expected.provider_id == "naip" {
            naip::qualify(&mut expected);
        }
        self.review_water(&mut expected)?;
        if let Some(limit) = plan.transfer.as_ref().and_then(|t| t.max_download_bytes) {
            crate::catalog_terrain::limit_terrain(&mut expected, limit)?;
        }
        let differs = [
            (
                expected.provider_id == "naip"
                    && (expected.requested_detail != plan.requested_detail
                        || expected.estimates.tiles != plan.estimates.tiles),
                "survey coverage",
            ),
            (expected.water != plan.water, "station review"),
            (
                expected.water.is_some() && expected.requested_detail != plan.requested_detail,
                "water measurement",
            ),
            (expected.blockers != plan.blockers, "blockers"),
            (expected.acquirable != plan.acquirable, "acquirable"),
            (
                expected.opentopography != plan.opentopography,
                "eligibility review",
            ),
            (expected.licence != plan.licence, "licence"),
            (expected.rights != plan.rights, "rights"),
            (
                expected.connection_scope != plan.connection_scope,
                "connection scope",
            ),
            (expected.attribution != plan.attribution, "attribution"),
            (expected.destination != plan.destination, "destination"),
            (expected.transfer != plan.transfer, "transfer budget"),
            (
                expected.provider_id == "osm"
                    && expected.estimates.download_bytes.value
                        != plan.estimates.download_bytes.value,
                "whole PBF size",
            ),
            (expected.stages != plan.stages, "stages"),
            (expected.release != plan.release, "release"),
            (expected.provider_id != plan.provider_id, "provider"),
            (expected.credential != plan.credential, "credential"),
            (expected.zoom != plan.zoom, "zoom"),
            (
                expected.service_options != plan.service_options,
                "service options",
            ),
            (expected.ogc_imagery != plan.ogc_imagery, "ogc_imagery"),
            (expected.area_rule != plan.area_rule, "area rule"),
        ];
        let fields: Vec<&str> = differs
            .iter()
            .filter(|(d, _)| *d)
            .map(|(_, f)| *f)
            .collect();
        if fields.is_empty() {
            return Ok(());
        }
        Err(problem(
            "/plan",
            "mismatch",
            format!(
                "the plan's {} differ from the catalog's plan for the same request; use the plan \
                 exactly as catalog.acquisition.preview returned it",
                fields.join(", ")
            ),
        ))
    }

    /// Publish a prepared acquisition: `add_layer`. Refused, publishing
    /// nothing, when the document is not the one planned or has changed
    /// since the plan's `frozen_at_revision`; the job ends with the result
    /// `{layer_id, snapshot, duplicate_ids}` or the failure.
    pub fn commit_acquisition(
        &mut self,
        prepared: PreparedAcquisition,
    ) -> Result<AcquisitionOutcome, SessionError> {
        let PreparedAcquisition {
            grant,
            mut checkpoint,
            job,
            publication,
            cancel,
            plan,
            working,
            snapshot,
            duplicate_ids,
            hook,
            basis,
            _staging,
        } = prepared;
        if let Some(hook) = &hook {
            hook(Stage::AddLayer);
        }
        let go_on = job.progress(Stage::AddLayer.as_str(), 0, None);
        let checked = if !go_on || cancel.load(Ordering::Acquire) || job.cancel_requested() {
            Err(SessionError::Cancelled)
        } else if basis.document_id != self.document_id()
            || basis.instance != self.terrain_instance()
        {
            Err(SessionError::Other(
                "the document was closed or replaced while the data was downloaded; nothing \
                 was added"
                    .into(),
            ))
        } else if self.revision() != plan.area.frozen_at_revision {
            Err(AcquisitionFailure::StalePlan {
                expected: plan.area.frozen_at_revision,
                actual: self.revision(),
            }
            .into())
        } else {
            // Service grants can change without touching the document's
            // revision. A non-resumable Add must honor that change too.
            self.check_plan(&plan).and_then(|(descriptor, _)| {
                let current = self.plan_credential(&plan, &descriptor)?;
                if current.as_ref().map(|key| checkpoint::digest(key.expose())) != grant {
                    return Err(problem(
                        "/plan/credential",
                        "stale",
                        "the connection changed during transfer, review a fresh plan",
                    ));
                }
                if let Some(checkpoint) = checkpoint.as_mut() {
                    let scope = transfer::scope(self, &plan, &descriptor)?;
                    checkpoint.publishing(&scope).map_err(transfer::failure)?;
                }
                Ok(())
            })
        };
        if let Err(error) = checked {
            drop(checkpoint);
            drop(working);
            return job.finish(Err(error), Vec::new(), None);
        }
        // Logical bytes of what is about to publish, not the HTTP payload.
        // Only a successful transaction can report this as final storage.
        let final_disk_bytes = checkpoint.as_ref().and_then(|_| match &working {
            PreparedWorking::Vector(prepared) => prepared.database_bytes(),
            PreparedWorking::Terrain(prepared) => prepared
                .document()
                .managed_files
                .iter()
                .try_fold(0u64, |n, file| n.checked_add(file.bytes)),
            PreparedWorking::Raster(prepared) => Some(prepared.file.bytes),
            PreparedWorking::RasterLink(_) => None,
        });
        // The layer carries its source record (#57) in the same Undo step.
        let result = match working {
            PreparedWorking::Vector(mut vector) => match serde_json::to_value(&snapshot) {
                Ok(value) => {
                    vector.set_layer_source(carto_core::LayerSource::Catalog { snapshot: value });
                    let label = format!("Add “{}”", plan.layer_name);
                    self.commit_vector_import_with_job(vector, label, publication.as_deref())
                }
                Err(error) => Err(error.into()),
            },
            // The terrain store holds its own copy of every tile; the staged
            // downloads are dropped only after the commit.
            PreparedWorking::Terrain(prepared) => terrain::commit_terrain_acquisition(
                self,
                prepared,
                &snapshot,
                &plan.layer_name,
                publication.as_deref(),
            ),
            PreparedWorking::Raster(prepared) => raster_commit::commit_raster_acquisition(
                self,
                prepared,
                &snapshot,
                &plan.layer_name,
                publication.as_deref(),
            ),
            PreparedWorking::RasterLink(prepared) => {
                raster_commit::commit_raster_link(self, prepared, &snapshot, &plan.layer_name)
            }
        };
        if let Some(checkpoint) = checkpoint.as_mut() {
            if result.is_ok() {
                checkpoint.committed(final_disk_bytes);
            } else {
                checkpoint.publication_failed(self.revision());
            }
        }
        drop(checkpoint);
        drop(_staging);
        let outcome = result.map(|layer| AcquisitionOutcome {
            job_id: job.id().clone(),
            layer,
            snapshot,
            duplicate_ids,
        });
        let value = outcome.as_ref().ok().map(|o| {
            serde_json::json!({
                "layer_id": o.layer.id,
                "snapshot": o.snapshot,
                "duplicate_ids": o.duplicate_ids,
            })
        });
        let added = job.finish(outcome, Vec::new(), value)?;
        // Only a reviewed plan that explicitly excludes checkpoints can
        // advance without a ledger. A missing or interrupted ledger for a
        // checkpointed Add is never evidence of completion.
        self.add_without_checkpoint = plan
            .transfer
            .as_ref()
            .filter(|transfer| transfer.checkpoint_budget.is_none())
            .map(|_| (plan.plan_id, added.job_id.clone()));
        Ok(added)
    }

    /// Begin, prepare and commit on the caller's thread: the CLI and the
    /// `catalog.acquisition.run` row. The job is inline (the engine lock is
    /// held for the download, as `terrain.layer_url.import` holds it), so
    /// an admission hold is refused rather than waited on; Cancel reaches
    /// it from another thread through the registry.
    pub fn run_acquisition(
        &mut self,
        plan: AcquisitionPlan,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<AcquisitionOutcome>, SessionError> {
        let snapshot = match self.begin_acquisition_job(plan, request, options, true, None)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        let prepared = snapshot.prepare()?;
        self.commit_acquisition(prepared).map(Started::New)
    }
}

impl AcquisitionSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }

    /// Run the stages `resolve_release` to `clip_write` off the lock; see
    /// the module documentation. On failure or cancel the job ends and
    /// nothing remains staged.
    pub fn prepare(self) -> Result<PreparedAcquisition, SessionError> {
        let AcquisitionSnapshot {
            job,
            publication,
            capture,
            options,
        } = self;
        let flag = capture.cancel.clone();
        if let Err(error) = job.start_unless_cancelled(&move || flag.load(Ordering::Acquire)) {
            return job.finish(Err(error), Vec::new(), None);
        }
        let grant = capture
            .credential
            .as_ref()
            .map(|key| checkpoint::digest(key.expose()));
        match prepare_role(&job, None, capture, &options) {
            Ok(RolePrepared {
                checkpoint,
                cancel,
                plan,
                working,
                snapshot,
                duplicate_ids,
                basis,
                staging,
            }) => Ok(PreparedAcquisition {
                grant,
                checkpoint,
                job,
                publication,
                cancel,
                plan,
                working,
                snapshot,
                duplicate_ids,
                hook: options.stage_hook.clone(),
                basis,
                _staging: staging,
            }),
            Err(error) => job.finish(Err(error), Vec::new(), None),
        }
    }
}

/// Run one captured plan's stages `resolve_release` to `clip_write` off the
/// lock, reporting progress on `job` (as `<role>/<stage>` with a role):
/// the private staging directory, the runner and the working copy. Ends
/// no job; on failure or cancel nothing remains staged.
pub(crate) fn prepare_role(
    job: &JobHandle,
    role: Option<&str>,
    capture: RoleCapture,
    options: &AcquisitionOptions,
) -> Result<RolePrepared, SessionError> {
    let RoleCapture {
        local_osm,
        transfer,
        cancel,
        plan,
        descriptor,
        runner,
        working,
        basis,
        credential,
        tile_index,
    } = capture;
    let default_sleeper = CancellableSleep(cancel.clone());
    let checkpoint = transfer
        .map(|request| request.start(job.id().to_string()))
        .transpose()
        .map_err(transfer::failure)?
        .map(std::cell::RefCell::new);
    let staging = match (&checkpoint, options.staging_dir.as_deref()) {
        (Some(owner), _) => owner.borrow().staging(),
        (None, Some(dir)) => tempfile::Builder::new()
            .prefix("carto-acquisition-")
            .tempdir_in(dir),
        (None, None) => tempfile::Builder::new()
            .prefix("carto-acquisition-")
            .tempdir(),
    }
    .map_err(|e| SessionError::Other(format!("making the staging directory: {e}")))?;
    let download_cap = plan.transfer.as_ref().and_then(|t| t.max_download_bytes);
    let mut cx = StageContext {
        provider_id: &plan.provider_id,
        checkpoint: checkpoint.as_ref(),
        local_budget: std::cell::Cell::new(
            (checkpoint.is_none()
                && (matches!(plan.provider_id.as_str(), "gebco" | "osm")
                    || download_cap.is_some()))
            .then(|| runner::LocalBudget::new(&options.limits, download_cap)),
        ),
        job,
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
        credential_host: &descriptor.network.destination_host,
        aws: if (plan.dataset_id == carto_catalog::LANDSAT_DATASET
            || carto_catalog::naip::IDS.contains(&plan.dataset_id.as_str()))
            && role.is_none()
        {
            requester_pays::check_consent(
                &plan,
                credential.as_ref(),
                options.aws_payer.as_deref(),
            )?;
            Some(requester_pays::Allowance::default())
        } else {
            None
        },
        progress_offset: 0,
        progress_total: None,
        tile_index,
        role,
    };
    let result = (|| {
        let written = match (runner, working) {
            (Runner::Vector(runner), Working::Vector(vector)) => {
                let delivered = if let Some(paths) = local_osm {
                    osm::local(&descriptor, paths, &mut cx)?
                } else {
                    runner.run(&plan, &descriptor, &mut cx)?
                };
                cx.enter(Stage::ClipWrite)?;
                let (prepared, snapshot, duplicate_ids) =
                    write_working_copy(&plan, &descriptor, vector, delivered, &cx)?;
                (PreparedWorking::Vector(prepared), snapshot, duplicate_ids)
            }
            (Runner::Terrain(runner), Working::Terrain(terrain)) => {
                let delivered = runner.run(&plan, &descriptor, &mut cx)?;
                cx.enter(Stage::ClipWrite)?;
                let (prepared, snapshot) = terrain::prepare_terrain_working_copy(
                    &plan,
                    &descriptor,
                    terrain,
                    delivered,
                    &cx,
                )?;
                (PreparedWorking::Terrain(prepared), snapshot, Vec::new())
            }
            (Runner::Raster(runner), Working::Raster(_control)) => {
                let delivered = runner.run(&plan, &descriptor, &mut cx)?;
                let (prepared, snapshot) = raster_commit::prepare_raster_working_copy(
                    &plan,
                    &descriptor,
                    delivered,
                    runner.accepts_partial(&plan),
                    &cx,
                )?;
                (PreparedWorking::Raster(prepared), snapshot, Vec::new())
            }
            (Runner::RasterLink(runner), Working::Raster(_control)) => {
                let delivered = runner.run(&plan, &descriptor, &mut cx)?;
                let (prepared, snapshot) =
                    raster_commit::prepare_raster_link(&plan, &descriptor, delivered)?;
                (PreparedWorking::RasterLink(prepared), snapshot, Vec::new())
            }
            _ => {
                return Err(SessionError::Other(
                    "the acquisition's runner and working copy disagree".into(),
                ));
            }
        };
        if cx.cancelled() {
            return Err(SessionError::Cancelled);
        }
        Ok(written)
    })();
    drop(cx);
    match result {
        Ok((working, snapshot, duplicate_ids)) => Ok(RolePrepared {
            checkpoint: checkpoint.map(std::cell::RefCell::into_inner),
            cancel,
            plan,
            working,
            snapshot,
            duplicate_ids,
            basis,
            staging,
        }),
        Err(error) => {
            drop(staging);
            Err(error)
        }
    }
}

impl PreparedAcquisition {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }

    /// What was delivered, as the job's result will record it.
    pub fn snapshot(&self) -> &SourceSnapshot {
        &self.snapshot
    }

    /// Feature-key values that occur more than once in the working copy.
    pub fn duplicate_ids(&self) -> &[String] {
        &self.duplicate_ids
    }
}

/// Write `delivered` into the private candidate database (`clip_write`):
/// import, clip to the frozen area when the plan says so, list duplicate
/// feature keys, and record the [`SourceSnapshot`].
fn write_working_copy(
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
    mut vector: VectorImportSnapshot,
    delivered: Delivered,
    cx: &StageContext<'_>,
) -> Result<(PreparedVectorImport, SourceSnapshot, Vec<String>), SessionError> {
    vector.set_source(&delivered.file);
    let hydro = descriptor.provider_id == carto_catalog::hydrosheds::PROVIDER;
    if hydro && plan.clip {
        vector.set_source_window(plan.area.bounds.to_bbox());
    }
    let mut prepared = vector.prepare().map_err(|error| match error {
        SessionError::Cancelled => SessionError::Cancelled,
        SessionError::PrivatePreparation { message, .. } => AcquisitionFailure::Verify {
            reason: format!("the working copy could not be written: {message}"),
        }
        .into(),
        other => AcquisitionFailure::Verify {
            reason: format!("the working copy could not be written: {other}"),
        }
        .into(),
    })?;
    if cx.cancelled() {
        return Err(SessionError::Cancelled);
    }
    if descriptor.provider_id == "census" {
        census::validate(descriptor, &prepared)?;
    }
    if delivered.lookout.is_some() {
        lookout::type_observer_height(&prepared)?;
    }
    let mut transformations = delivered.transformations;
    let mut count = delivered.delivered_count;
    if plan.clip {
        // A rectangle keeps its envelope test, exactly as before #778; a
        // corridor or polygon is tested against its shape, and area_rule
        // clip cuts every feature to the area.
        let cut = plan.area_rule == carto_catalog::AreaRule::Clip;
        count = Some(
            if plan.area.footprint.is_none() && !cut && descriptor.provider_id != "census" {
                prepared.clip_to_lonlat_bounds(plan.area.bounds)?
            } else {
                prepared
                    .clip_to_lonlat_shape(&crate::catalog_area::clip_shape_wkt(&plan.area), cut)?
            },
        );
        transformations.push(if cut {
            carto_catalog::CUT_TO_AREA.into()
        } else {
            carto_catalog::KEPT_INTERSECTING_AREA.into()
        });
    }
    if count == Some(0) {
        return Err(AcquisitionFailure::NoFeatures.into());
    }
    if hydro {
        transformations.extend(hydrosheds::annotate(&prepared, descriptor)?);
    }
    if descriptor.provider_id == "census" {
        let (table, _) = prepared.table().ok_or(AcquisitionFailure::NoFeatures)?;
        let edition =
            carto_catalog::census::archive(&descriptor.id).ok_or(AcquisitionFailure::NoFeatures)?;
        let keys = prepared
            .candidate()
            .census_geoids(table, edition.level == "county")?;
        transformations.push(crate::acs::boundary_identity(&keys));
    }
    let mut duplicate_ids = delivered.duplicate_ids;
    if let Some(key) = &descriptor.feature_key {
        for id in duplicate_keys(&prepared, &key.column)? {
            if !duplicate_ids.contains(&id) {
                duplicate_ids.push(id);
            }
        }
    }
    if hydro && !duplicate_ids.is_empty() {
        return Err(AcquisitionFailure::Verify {
            reason: "Duplicate HydroSHEDS source IDs prevent reliable link classification.".into(),
        }
        .into());
    }
    let delivered_area = prepared
        .lonlat_extent()?
        .map(GeographicBounds::from_bbox)
        .filter(|_| count != Some(0));
    if delivered.completeness != Completeness::Complete {
        return Err(AcquisitionFailure::Verify {
            reason: "the delivered data is incomplete; nothing is added".into(),
        }
        .into());
    }
    let overture = if plan.provider_id == carto_catalog::OVERTURE_PROVIDER_ID {
        let (table, geometry) = prepared.table().ok_or(AcquisitionFailure::NoFeatures)?;
        let options =
            plan.overture_options()
                .cloned()
                .unwrap_or_else(|| carto_catalog::OvertureOptions {
                    fields: descriptor.columns.iter().map(|c| c.name.clone()).collect(),
                    split: false,
                });
        let local_sha256 = overture::subset_checksum(
            prepared.candidate(),
            table,
            geometry,
            &options.fields,
            cx.cancel,
        )?;
        Some(carto_catalog::OvertureSubset {
            options,
            local_sha256,
        })
    } else {
        None
    };
    let retrieved_on = delivered
        .firms
        .as_ref()
        .and_then(carto_catalog::firms::retrieval_date)
        .unwrap_or_else(utc_today);
    let snapshot = SourceSnapshot {
        firms: delivered.firms,
        class_legend: None,
        survey: None,
        overture,
        lookout: delivered.lookout,
        dataset_id: plan.dataset_id.clone(),
        provider_id: plan.provider_id.clone(),
        release: plan.release.clone(),
        plan_id: plan.plan_id.clone(),
        requested_area: plan.area.clone(),
        delivered_area,
        requested_detail: plan.requested_detail.clone(),
        delivered_detail: delivered
            .delivered_detail
            .or_else(|| crate::outdoors::coverage(descriptor, &prepared, count)),
        delivered_count: count,
        completeness: delivered.completeness,
        resolved_assets: delivered.assets,
        transformations,
        feature_key: descriptor.feature_key.clone(),
        licence: plan.licence.clone(),
        attribution: plan.attribution.clone(),
        retrieved_on,
        credential: plan.credential.clone(),
        imagery: None,
        ogc_imagery: None,
    };
    carto_catalog::firms::verify_snapshot(&snapshot).map_err(|reason| {
        AcquisitionFailure::Verify {
            reason: reason.into(),
        }
    })?;
    snapshot
        .validate_lookout_receipt()
        .map_err(|reason| AcquisitionFailure::Verify { reason })?;
    if snapshot.feature_key.is_some()
        && let Some((table, _)) = prepared.table()
    {
        refresh::retain_baseline(prepared.candidate(), table, &snapshot)?;
        if cx.cancelled() {
            return Err(SessionError::Cancelled);
        }
    }
    Ok((prepared, snapshot, duplicate_ids))
}

/// Values of `column` that occur more than once in the candidate table;
/// none when the delivered data has no such column (the key is the
/// descriptor's promise, not the data's).
fn duplicate_keys(
    prepared: &PreparedVectorImport,
    column: &str,
) -> Result<Vec<String>, SessionError> {
    let Some((table, _)) = prepared.table() else {
        return Ok(Vec::new());
    };
    let database = prepared.candidate();
    if !database.describe(table)?.iter().any(|c| c.name == column) {
        return Err(AcquisitionFailure::Verify {
            reason: format!("the delivered data has no {column} column, its feature key"),
        }
        .into());
    }
    let c = carto_data::quote_ident(column);
    let rows = database.query_json(&format!(
        "SELECT CAST({c} AS VARCHAR) AS id FROM {} WHERE {c} IS NOT NULL \
         GROUP BY 1 HAVING count(*) > 1 ORDER BY 1",
        carto_data::quote_ident(table)
    ))?;
    Ok(rows
        .iter()
        .filter_map(|row| serde_json::from_str::<serde_json::Value>(row).ok())
        .filter_map(|v| v["id"].as_str().map(str::to_owned))
        .collect())
}

/// The lowercase hex SHA-256 of a file, read in chunks.
pub(crate) fn sha256_file(path: &std::path::Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// A provider with no runner in this build (ids outside
/// [`RUNNABLE_PROVIDERS`]): the bundled GLO-30 descriptor under the
/// provider id `pending`, keeping its tiled stages. Every bundled provider
/// runs since #353, #352 and #340, so the refusal of a provider still
/// waiting for its runner is tested through this one.
#[cfg(test)]
pub(crate) struct PendingProvider(Vec<DatasetDescriptor>);

#[cfg(test)]
impl PendingProvider {
    pub(crate) const DATASET: &'static str = "pending.glo-30";

    pub(crate) fn new() -> Self {
        let mut d = Catalog::bundled()
            .describe("copernicus.glo-30")
            .expect("bundled GLO-30")
            .clone();
        d.provider_id = "pending".into();
        d.id = Self::DATASET.into();
        PendingProvider(vec![d])
    }
}

#[cfg(test)]
impl carto_catalog::Provider for PendingProvider {
    fn id(&self) -> &str {
        "pending"
    }
    fn descriptors(&self) -> &[DatasetDescriptor] {
        &self.0
    }
    fn stages(&self, _: &DatasetDescriptor) -> Vec<Stage> {
        vec![
            Stage::ResolveRelease,
            Stage::ListTiles,
            Stage::Download,
            Stage::Verify,
            Stage::ClipWrite,
            Stage::AddLayer,
        ]
    }
    fn estimate(
        &self,
        _: &DatasetDescriptor,
        _: Option<&carto_catalog::Area>,
    ) -> carto_catalog::Estimates {
        carto_catalog::Estimates::unknown("a test provider without a runner")
    }
}

/// Today in UTC, `YYYY-MM-DD`.
pub(crate) fn utc_today() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    civil_date((seconds / 86_400) as i64)
}

/// The proleptic Gregorian date `days` after 1970-01-01 (H. Hinnant's
/// `civil_from_days`).
pub(crate) fn civil_date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The default [`Sleeper`]: real time, in short steps, so Cancel ends the
/// wait.
struct CancellableSleep(Arc<AtomicBool>);

impl Sleeper for CancellableSleep {
    fn sleep(&self, d: Duration) {
        let end = std::time::Instant::now() + d;
        while !self.0.load(Ordering::Acquire) {
            let Some(left) = end.checked_duration_since(std::time::Instant::now()) else {
                return;
            };
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
}

// Refresh a catalog layer with a preview (#360).
mod refresh;
pub use refresh::{
    EditPolicy, PreparedRefresh, REFRESH_APPLY_OPERATION, REFRESH_COMPARE_STAGE,
    REFRESH_PREVIEW_OPERATION, RefreshAddedColumn, RefreshAnalysis, RefreshApplyRequest,
    RefreshApproval, RefreshAttributeChange, RefreshBlocker, RefreshChange, RefreshColumnMapping,
    RefreshConflict, RefreshCounts, RefreshDiff, RefreshEdits, RefreshFieldDelta, RefreshGrid,
    RefreshHistory, RefreshInspection, RefreshLabelOverrides, RefreshMappingChoice, RefreshOutcome,
    RefreshPreview, RefreshRecord, RefreshReference, RefreshResolution, RefreshSchema,
    RefreshSnapshot, RefreshVersion,
};
pub use refresh::{RefreshFeatureOverride, RefreshFeatureOverrides};
#[cfg(test)]
mod refresh_tests;

// A suggested basemap: one recipe, one job, one grouped Undo step (#361).
mod recipe;
pub use recipe::{
    PreparedRecipe, RECIPE_ADD_GROUP_STAGE, RECIPE_OPERATION, RecipeOutcome, RecipePlanRequest,
    RecipeRoleOutcome, RecipeSnapshot, RoleStatus,
};
#[cfg(test)]
mod recipe_tests;
