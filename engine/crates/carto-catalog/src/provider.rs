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

use crate::area::Area;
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
        })
    }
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
                }
            }
            Family::Copernicus => Estimates {
                features: Estimate::unknown(
                    "a raster has cells, not features; see requests for the tile count",
                ),
                download_bytes: Estimate::unknown(
                    "tile sizes vary with the terrain; COG headers are read during the job",
                ),
                disk_bytes: Estimate::unknown(WORKING_COPY_UNKNOWN),
                // The cell count bounds the tiles, not the requests: each
                // tile is read with a header request and more for its data
                // blocks, so the request count is unknown until the job.
                requests: Estimate::unknown(format!(
                    "at most {} 1° tiles touch the area (open-ocean cells have none); each is \
                     read with several HTTPS byte-range requests, counted during the job",
                    area.bounds.degree_cells()
                )),
            },
            Family::AwsTerrain => Estimates::unknown(
                "the tile count depends on the zoom level, which #352 adds; no zoom is chosen",
            ),
        }
    }
}
