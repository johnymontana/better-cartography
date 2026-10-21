//! The provider contract: one trait every data provider implements, so the
//! catalog, the CLI, the app and the assistant share one description of what
//! a provider offers and how acquiring from it proceeds.
//!
//! A provider declares
//!
//! - its descriptors ([`Provider::descriptors`]), bundled with the app;
//! - its network disclosure (each descriptor's `network`: destination host,
//!   what is sent, whether it can reveal the area);
//! - its stage names ([`Provider::stages`]), which #336's job reports as
//!   `JobProgress.stage`;
//! - its estimates ([`Provider::estimate`]), known only when computable
//!   offline or measured from pinned files, otherwise unknown with a reason;
//! - its plan step ([`Provider::plan`]); the plan → [`crate::SourceSnapshot`]
//!   step is #336's job, which runs the stages and records what was
//!   delivered.
//!
//! The default [`Provider::plan`] applies the rules every provider shares:
//! a licence of `check` blocks Add, `varies` requires per-item evidence, a
//! missing credential blocks with the provider profile it needs, and an area
//! outside a bounded coverage is unsupported. Nothing here touches the
//! network: plans are inspections.

use std::sync::Arc;

use crate::area::Area;
use crate::copernicus::{COPERNICUS_MAX_TILES, CopernicusTileIndex, TileCell};
use crate::descriptor::{Coverage, CredentialNeed, DatasetDescriptor, LicenceStatus};
use crate::plan::{
    AcquisitionPlan, Blocker, CredentialRef, DOWNLOAD_CHUNK_BYTES, Estimate, Estimates,
    PlanRequest, RESULT_CLIPPED_WORKING_COPY, Stage, plan_id,
};

/// The reason every estimate gives when no area was chosen.
pub const NO_AREA: &str = "no area";

/// One data provider.
pub trait Provider: Send + Sync {
    /// The provider id, the first segment of its descriptors' ids.
    fn id(&self) -> &str;

    /// Its descriptors, sorted by id.
    fn descriptors(&self) -> &[DatasetDescriptor];

    /// The stages acquiring `descriptor` runs, in order.
    fn stages(&self, descriptor: &DatasetDescriptor) -> Vec<Stage>;

    /// What acquiring `descriptor` for `area` would cost, as far as is
    /// known offline; every estimate unknown with [`NO_AREA`] when `area` is
    /// `None`.
    fn estimate(&self, descriptor: &DatasetDescriptor, area: Option<&Area>) -> Estimates;

    /// The 1° tile index a tiled provider plans from (Copernicus, #353),
    /// so that its job requests exactly the tiles its plan listed; `None`
    /// for a provider without one.
    fn tile_index(&self) -> Option<Arc<CopernicusTileIndex>> {
        None
    }

    /// Blockers specific to the family (tile caps, all-ocean areas); appended by the default plan.
    fn extra_blockers(&self, _descriptor: &DatasetDescriptor, _area: &Area) -> Vec<Blocker> {
        Vec::new()
    }

    /// The plan for `request`, with `area` already frozen. The default sets
    /// the blockers from the licence, the credential and the coverage; a
    /// provider that overrides it must keep those rules.
    fn plan(
        &self,
        descriptor: &DatasetDescriptor,
        area: Area,
        request: &PlanRequest,
        cached_on: &str,
    ) -> AcquisitionPlan {
        let mut blockers = Vec::new();
        match descriptor.licence.status {
            LicenceStatus::Known => {}
            LicenceStatus::Check => blockers.push(Blocker::LicenceToCheck {
                note: descriptor.licence.note.clone(),
            }),
            LicenceStatus::Varies => blockers.push(Blocker::LicenceVaries {
                evidence_needed: descriptor.licence.note.clone().unwrap_or_else(|| {
                    "per-item licence evidence for every source in the area".into()
                }),
            }),
        }
        let needed_profile = match &descriptor.credential {
            CredentialNeed::None => None,
            CredentialNeed::ApiKey { provider_profile } => Some(provider_profile.clone()),
            CredentialNeed::Account => Some(descriptor.provider_id.clone()),
        };
        let credential = match (needed_profile, &request.credential) {
            (None, _) => CredentialRef::None,
            (Some(_), offered @ CredentialRef::Profile { .. }) => offered.clone(),
            (Some(provider_profile), _) => {
                blockers.push(Blocker::CredentialMissing {
                    provider_profile: provider_profile.clone(),
                });
                CredentialRef::Required { provider_profile }
            }
        };
        if let Coverage::Bounds(coverage) = &descriptor.coverage
            && !coverage.intersects(&area.bounds)
        {
            blockers.push(Blocker::AreaUnsupported {
                reason: "the area is outside the dataset's coverage".into(),
            });
        }
        blockers.extend(self.extra_blockers(descriptor, &area));
        let layer_name = request
            .layer_name
            .clone()
            .unwrap_or_else(|| descriptor.title.clone());
        AcquisitionPlan {
            plan_id: plan_id(
                &descriptor.id,
                &descriptor.release.id,
                &area,
                request.clip,
                &layer_name,
            ),
            dataset_id: descriptor.id.clone(),
            title: descriptor.title.clone(),
            provider_id: descriptor.provider_id.clone(),
            release: descriptor.release.clone(),
            estimates: self.estimate(descriptor, Some(&area)),
            area,
            clip: request.clip,
            result: RESULT_CLIPPED_WORKING_COPY.into(),
            layer_name,
            destination: descriptor.network.clone(),
            credential,
            requested_detail: descriptor.detail.clone(),
            licence: descriptor.licence.clone(),
            attribution: descriptor.licence.attribution.clone(),
            stages: self.stages(descriptor),
            acquirable: blockers.is_empty(),
            blockers,
            cached_on: cached_on.into(),
        }
    }
}

/// How a bundled provider acquires, which fixes its stages and estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    /// GeoParquet on S3, read by footers and row groups (#340).
    Overture,
    /// One pinned GeoJSON file per product (#339).
    NaturalEarth,
    /// 1° Cloud Optimized GeoTIFF tiles (#353).
    Copernicus,
    /// Terrarium PNG tiles by zoom (#352).
    AwsTerrain,
}

impl Family {
    pub(crate) fn of(provider_id: &str) -> Option<Family> {
        match provider_id {
            "overture" => Some(Family::Overture),
            "natural-earth" => Some(Family::NaturalEarth),
            "copernicus" => Some(Family::Copernicus),
            "aws" => Some(Family::AwsTerrain),
            _ => None,
        }
    }
}

const OVERTURE_UNKNOWN: &str =
    "Overture publishes no per-area counts; footers are read during the job";
const WORKING_COPY_UNKNOWN: &str =
    "the working copy's size depends on what lies inside the area; measured during the job";

/// A provider whose descriptors come from the bundled file.
pub struct BundledProvider {
    id: String,
    family: Family,
    descriptors: Vec<DatasetDescriptor>,
    /// The Copernicus tile index planned from; the bundled one when `None`.
    tile_index: Option<Arc<CopernicusTileIndex>>,
}

impl BundledProvider {
    /// `None` when `id` names no provider family this build knows.
    pub(crate) fn new(id: String, mut descriptors: Vec<DatasetDescriptor>) -> Option<Self> {
        let family = Family::of(&id)?;
        descriptors.sort_by(|a, b| a.id.cmp(&b.id));
        Some(BundledProvider {
            id,
            family,
            descriptors,
            tile_index: None,
        })
    }

    /// Plan Copernicus tiles from `index` instead of the bundled one.
    pub(crate) fn set_tile_index(&mut self, index: Option<Arc<CopernicusTileIndex>>) {
        self.tile_index = index;
    }

    fn tile_index(&self) -> &CopernicusTileIndex {
        self.tile_index
            .as_deref()
            .unwrap_or_else(|| CopernicusTileIndex::bundled())
    }
}

/// `N45_00_W030_00, N45_00_W029_00` for at most eight cells, then `+k more`.
fn cell_names(cells: &[TileCell]) -> String {
    const SHOWN: usize = 8;
    let mut text = cells
        .iter()
        .take(SHOWN)
        .map(TileCell::short_name)
        .collect::<Vec<_>>()
        .join(", ");
    if cells.len() > SHOWN {
        text.push_str(&format!(" +{} more", cells.len() - SHOWN));
    }
    text
}

impl Provider for BundledProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn descriptors(&self) -> &[DatasetDescriptor] {
        &self.descriptors
    }

    fn stages(&self, _descriptor: &DatasetDescriptor) -> Vec<Stage> {
        use Stage::*;
        match self.family {
            Family::Overture => vec![
                ResolveRelease,
                ReadFooters,
                Download,
                Verify,
                ClipWrite,
                AddLayer,
            ],
            Family::NaturalEarth => vec![ResolveRelease, Download, Verify, ClipWrite, AddLayer],
            Family::Copernicus | Family::AwsTerrain => {
                vec![
                    ResolveRelease,
                    ListTiles,
                    Download,
                    Verify,
                    ClipWrite,
                    AddLayer,
                ]
            }
        }
    }

    fn estimate(&self, descriptor: &DatasetDescriptor, area: Option<&Area>) -> Estimates {
        let Some(area) = area else {
            return Estimates::unknown(NO_AREA);
        };
        match self.family {
            Family::Overture => Estimates::unknown(OVERTURE_UNKNOWN),
            Family::NaturalEarth => {
                // The whole pinned file is downloaded whatever the area, so
                // its measured size is the download; only numbers measured
                // from the pinned files are used.
                let bytes: Option<u64> = (!descriptor.pinned_assets.is_empty())
                    .then(|| descriptor.pinned_assets.iter().map(|a| a.bytes))
                    .and_then(|sizes| sizes.sum());
                let covers_release = match &descriptor.coverage {
                    Coverage::Bounds(coverage) => area.bounds.contains(coverage),
                    Coverage::Global => {
                        area.bounds.west <= -180.0
                            && area.bounds.east >= 180.0
                            && area.bounds.south <= -90.0
                            && area.bounds.north >= 90.0
                    }
                    Coverage::Described(_) => false,
                };
                let features = match (descriptor.feature_count, covers_release) {
                    (Some(n), true) => Estimate::known(n),
                    (Some(n), false) => Estimate::unknown(format!(
                        "the release has {n} features; how many reach into the area is counted \
                         when the job clips the file"
                    )),
                    (None, _) => Estimate::unknown("the release's features were not counted"),
                };
                Estimates {
                    features,
                    download_bytes: match bytes {
                        Some(n) => Estimate::known_with(
                            n,
                            "the whole pinned file, measured; downloaded whatever the area",
                        ),
                        None => Estimate::unknown("the pinned file was not measured"),
                    },
                    disk_bytes: Estimate::unknown(WORKING_COPY_UNKNOWN),
                    // #336's job sends one HEAD, then one byte-range GET
                    // per chunk; a server that ignores Range answers the
                    // first with the whole file.
                    requests: match bytes {
                        Some(n) => Estimate::known_with(
                            1 + n.div_ceil(DOWNLOAD_CHUNK_BYTES),
                            "at most: one HEAD, then one byte-range GET per 256 KiB; fewer if \
                             the server sends the whole file",
                        ),
                        None => Estimate::unknown(
                            "the pinned file was not measured, so its byte-range requests \
                             cannot be counted",
                        ),
                    },
                    tiles: None,
                }
            }
            Family::Copernicus => {
                let (present, no_tile) = self.tile_index().tiles_for(&area.bounds);
                let release = &descriptor.release.id;
                let mut tiles_reason = format!("1° tiles the {release} release has in the area");
                if !no_tile.is_empty() {
                    tiles_reason.push_str(&format!(
                        "; no tile for {} (open ocean)",
                        cell_names(&no_tile)
                    ));
                }
                Estimates {
                    features: Estimate::unknown(
                        "a raster has cells, not features; see tiles for the tile count",
                    ),
                    // Only the job's HEADs measure the tiles; no size is
                    // guessed here.
                    download_bytes: Estimate::unknown(
                        "tile sizes vary with the terrain (a full mountain tile is about 40 MB); \
                         list_tiles measures each with a HEAD, and an add over the 256 MiB \
                         download limit stops there, before any tile is downloaded",
                    ),
                    disk_bytes: Estimate::unknown(
                        "the managed copy holds each tile cropped to the area; its size is \
                         measured during the job",
                    ),
                    requests: Estimate::unknown(
                        "one HEAD per tile, then one ranged GET per 256 KiB; sizes are measured \
                         in list_tiles",
                    ),
                    tiles: Some(Estimate::known_with(present.len() as u64, tiles_reason)),
                }
            }
            Family::AwsTerrain => Estimates::unknown(
                "the tile count depends on the zoom level, which #352 adds; no zoom is chosen",
            ),
        }
    }

    fn tile_index(&self) -> Option<Arc<CopernicusTileIndex>> {
        (self.family == Family::Copernicus).then(|| {
            self.tile_index
                .clone()
                .unwrap_or_else(|| CopernicusTileIndex::shared().clone())
        })
    }

    fn extra_blockers(&self, _descriptor: &DatasetDescriptor, area: &Area) -> Vec<Blocker> {
        match self.family {
            Family::Copernicus => {
                let (present, _) = self.tile_index().tiles_for(&area.bounds);
                let n = present.len() as u64;
                if n == 0 {
                    vec![Blocker::AreaUnsupported {
                        reason: "no GLO-30 tile covers the area (open ocean)".into(),
                    }]
                } else if n > COPERNICUS_MAX_TILES {
                    vec![Blocker::AreaUnsupported {
                        reason: format!(
                            "the area touches {n} tiles; this build adds at most \
                             {COPERNICUS_MAX_TILES}"
                        ),
                    }]
                } else {
                    Vec::new()
                }
            }
            Family::Overture | Family::NaturalEarth | Family::AwsTerrain => Vec::new(),
        }
    }
}
