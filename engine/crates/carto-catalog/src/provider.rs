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
use crate::copernicus::{COPERNICUS_MAX_TILES, CopernicusProduct, CopernicusTileIndex, TileCell};
use crate::descriptor::{Coverage, CredentialNeed, DatasetDescriptor, LicenceStatus};
use crate::plan::{
    AcquisitionPlan, AreaRule, Blocker, CredentialRef, DOWNLOAD_CHUNK_BYTES, Estimate, Estimates,
    PlanRequest, RESULT_CLIPPED_WORKING_COPY, Stage, plan_id_full,
};
use crate::xyz::{MAX_XYZ_TILES, XYZ_TILE_BYTE_LIMIT, xyz_area_pixels, xyz_range};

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
    fn tile_index(&self, _dataset_id: &str) -> Option<Arc<CopernicusTileIndex>> {
        None
    }

    /// The catalog this provider forwards to, when it is a forwarding
    /// provider of [`Catalog::with_service_providers`](crate::Catalog::with_service_providers);
    /// `None` for a provider that implements itself.
    #[doc(hidden)]
    fn forwarded_from(&self) -> Option<&Arc<crate::Catalog>> {
        None
    }

    /// This provider as the USGS 3DEP provider (#354), so a search's
    /// selection can be added to it; `None` for every other provider.
    #[doc(hidden)]
    fn as_usgs(&self) -> Option<&crate::usgs::UsgsProvider> {
        None
    }

    /// Blockers specific to the family (tile caps, all-ocean areas); appended by the default plan.
    fn extra_blockers(&self, _descriptor: &DatasetDescriptor, _area: &Area) -> Vec<Blocker> {
        Vec::new()
    }

    /// [`estimate`](Self::estimate) at a tile zoom, for a tiled dataset's
    /// plan; the default ignores the zoom.
    fn estimate_at(
        &self,
        descriptor: &DatasetDescriptor,
        area: Option<&Area>,
        zoom: Option<u8>,
    ) -> Estimates {
        let _ = zoom;
        self.estimate(descriptor, area)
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
        shared_plan(self, descriptor, area, request, cached_on)
    }
}

/// The default [`Provider::plan`], callable by a provider that overrides
/// it to adjust the result (a service plan's `cached_on`, #349).
pub(crate) fn shared_plan<P: Provider + ?Sized>(
    provider: &P,
    descriptor: &DatasetDescriptor,
    area: Area,
    request: &PlanRequest,
    cached_on: &str,
) -> AcquisitionPlan {
    {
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
        let connection_scope = match (&needed_profile, &request.credential) {
            (Some(provider), CredentialRef::Profile { profile_id }) => {
                Some(crate::ConnectionScope {
                    profile_id: profile_id.clone(),
                    provider_profile: provider.clone(),
                    destination_host: descriptor.network.destination_host.clone(),
                    intended_use: crate::ConnectionUse::AcquireSnapshot,
                    cost: if descriptor.id == crate::LANDSAT_DATASET
                        || crate::naip::IDS.contains(&descriptor.id.as_str())
                    {
                        crate::ConnectionCost::AwsRequesterPays
                    } else {
                        crate::ConnectionCost::NoCharge
                    },
                })
            }
            _ => None,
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
                reason: format!(
                    "the area is outside the dataset's coverage ({}…{}, {}…{}); choose an area \
                     inside it or another dataset",
                    degrees(coverage.west),
                    degrees(coverage.east),
                    degrees(coverage.south),
                    degrees(coverage.north)
                ),
            });
        }
        if descriptor.provider_id == "gebco" && !request.clip {
            blockers.push(Blocker::AreaUnsupported {
                reason: "Enable Clip to area to request a native GEBCO window. Global archives are not downloaded.".into(),
            });
        }
        blockers.extend(provider.extra_blockers(descriptor, &area));
        if crate::is_usgs_window(&descriptor.id) && !request.clip {
            blockers.push(Blocker::AreaUnsupported {
                reason: "3DEP 1 m reads native windows only. Crop to the area or choose a coarser product.".into(),
            });
        }
        // Listed for discovery only (#835): no plan of it can be added.
        let opentopography = (descriptor.provider_id == crate::opentopography::PROVIDER)
            .then(|| crate::opentopography::OpenTopographyReview::new(&area));
        if let Some(review) = &opentopography {
            blockers.extend(review.blockers());
        } else if let Some(reason) = &descriptor.unavailable {
            blockers.push(Blocker::ProviderUnavailable {
                owner: reason.clone(),
            });
        }
        let layer_name = request
            .layer_name
            .clone()
            .unwrap_or_else(|| descriptor.title.clone());
        let zoom = descriptor
            .xyz
            .as_ref()
            .map(|t| request.zoom.unwrap_or(t.default_zoom));
        let requested_detail = match (&descriptor.xyz, zoom) {
            (Some(xyz), Some(z)) => {
                blockers.extend(xyz_blocker(&area, z));
                Some(xyz.detail_at(z, (area.bounds.south + area.bounds.north) / 2.0))
            }
            _ => descriptor.detail.clone(),
        };
        let mut plan = AcquisitionPlan {
            water: None,
            opentopography,
            transfer: Some(crate::TransferPlan::new(
                descriptor,
                &credential,
                zoom.map(|z| xyz_range(&area.bounds, z).count()),
            )),
            plan_id: plan_id_full(
                &descriptor.id,
                &descriptor.release.id,
                &area,
                request.clip,
                &layer_name,
                zoom,
                request.service_options.as_ref(),
            ),
            dataset_id: descriptor.id.clone(),
            title: descriptor.title.clone(),
            provider_id: descriptor.provider_id.clone(),
            release: descriptor.release.clone(),
            estimates: provider.estimate_at(descriptor, Some(&area), zoom),
            area,
            clip: request.clip,
            result: RESULT_CLIPPED_WORKING_COPY.into(),
            layer_name,
            destination: descriptor.network.clone(),
            credential,
            requested_detail,
            licence: descriptor.licence.clone(),
            rights: descriptor.edition_rights(),
            connection_scope,
            attribution: descriptor.licence.attribution.clone(),
            stages: provider.stages(descriptor),
            acquirable: blockers.is_empty(),
            blockers,
            cached_on: cached_on.into(),
            zoom,
            service_options: request.service_options.clone(),
            ogc_imagery: None,
            area_rule: if request.clip {
                request.area_rule
            } else {
                AreaRule::Intersect
            },
            area_outline: None,
        };
        if descriptor.provider_id == "osm" {
            // Result is a machine-readable working-copy kind. Keep the
            // area-specific warning with the cost of the full download.
            plan.estimates.download_bytes.reason = Some(format!(
                "The whole pinned PBF is downloaded before filtering. {}",
                crate::osm::coverage(plan.area.bounds)
            ));
            plan.estimates.requests.reason =
                Some("One HEAD and one range per 256 KiB, before any redirects or retries.".into());
        } else if descriptor.provider_id == crate::osm::LOCAL {
            plan.transfer = None;
            plan.estimates.download_bytes = Estimate::known_with(0, "Local files only");
            plan.estimates.requests = Estimate::known(0);
        }
        if plan.opentopography.is_some() {
            plan.transfer = None;
            plan.result = "eligibility_review".into();
        }
        if descriptor.provider_id == "gebco"
            && crate::gebco::Window::covering(plan.area.bounds)
                .is_some_and(crate::gebco::Window::cached)
        {
            plan.destination.sends =
                "Nothing. This extent uses the verified Solent extract bundled with the app."
                    .into();
            plan.destination.can_reveal_area = false;
        }
        // The area rule (#778) is part of the id only when it cuts.
        plan.plan_id = plan.expected_id();
        plan
    }
}

/// `v` degrees to four decimals, trailing zeros dropped: `-111.0017`, `43`.
fn degrees(v: f64) -> String {
    let text = format!("{v:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// [`Blocker::AreaUnsupported`] when the area needs more than
/// [`MAX_XYZ_TILES`] tiles at `zoom`, with the remedy.
fn xyz_blocker(area: &Area, zoom: u8) -> Option<Blocker> {
    let n = xyz_range(&area.bounds, zoom).count();
    (n > MAX_XYZ_TILES).then(|| Blocker::AreaUnsupported {
        reason: format!(
            "the area needs {n} tiles at z{zoom}; at most {MAX_XYZ_TILES} — choose a smaller \
             area or a lower zoom"
        ),
    })
}

/// How a bundled provider acquires, which fixes its stages and estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    /// GeoParquet on S3, read by footers and row groups (#340).
    Overture,
    /// A complete pinned file, with a format-specific verification step.
    PinnedVector,
    Firms,
    WorldCover,
    /// 1° Cloud Optimized GeoTIFF tiles (#353).
    Copernicus,
    Swiss,
    /// Registered numeric windows, with optional source types.
    Gebco,
    /// Terrarium PNG tiles by zoom (#352).
    AwsTerrain,
    Naip,
    OpenTopography,
}

impl Family {
    pub(crate) fn of(provider_id: &str) -> Option<Family> {
        match provider_id {
            "firms" => Some(Family::Firms),
            "overture" => Some(Family::Overture),
            "usgs-water"
            | "usgs-hydro"
            | "fws-nwi"
            | "natural-earth"
            | "gnis"
            | "gadm"
            | "gbopen"
            | "ffla"
            | "osm"
            | "osm-local"
            | "census"
            | crate::hydrosheds::PROVIDER => Some(Family::PinnedVector),
            "copernicus" => Some(Family::Copernicus),
            "swisstopo" => Some(Family::Swiss),
            "gebco" => Some(Family::Gebco),
            "aws" => Some(Family::AwsTerrain),
            "naip" => Some(Family::Naip),
            "worldcover" => Some(Family::WorldCover),
            crate::opentopography::PROVIDER => Some(Family::OpenTopography),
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

    fn index_for(&self, product: CopernicusProduct) -> &CopernicusTileIndex {
        self.tile_index
            .as_deref()
            .unwrap_or_else(|| product.index())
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
            Family::OpenTopography => vec![],
            Family::Overture => vec![
                ResolveRelease,
                ReadFooters,
                Download,
                Verify,
                ClipWrite,
                AddLayer,
            ],
            Family::PinnedVector | Family::Firms | Family::Gebco => {
                vec![ResolveRelease, Download, Verify, ClipWrite, AddLayer]
            }
            Family::Naip
            | Family::WorldCover
            | Family::Copernicus
            | Family::Swiss
            | Family::AwsTerrain => {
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
        if crate::water::product(&descriptor.id) {
            return Estimates::unknown(
                "Live observations and context. At most 64 pages, 25,000 features and 32 MiB per Add.",
            );
        }
        match self.family {
            Family::Naip => Estimates::unknown(
                "Compressed tile window bytes are measured only during a payer-approved Add.",
            ),
            Family::OpenTopography => crate::opentopography::estimates(),
            Family::Overture => {
                // Only the pinned parts' bboxes are known offline: they
                // bound which parts the job reads, not how much of them.
                let parts = descriptor.part_index.len();
                let meeting = descriptor
                    .part_index
                    .iter()
                    .filter(|a| a.bbox.is_none_or(|b| b.meets(&area.bounds)))
                    .count();
                let which = if parts == 0 {
                    "the release's parts are not pinned in this build".to_string()
                } else {
                    format!("{meeting} of the release's {parts} pinned parts meet the area")
                };
                Estimates {
                    download_bytes: Estimate::unknown(format!(
                        "{which}; the row groups to download are chosen from their footers \
                         during the job"
                    )),
                    requests: Estimate::unknown(format!(
                        "{which}; each is probed and its footer read, then one or more \
                         byte-range requests per row group that meets the area"
                    )),
                    ..Estimates::unknown(OVERTURE_UNKNOWN)
                }
            }
            Family::Firms => Estimates {
                requests: Estimate::known_with(1, crate::firms::RATE),
                ..Estimates::unknown("Detection count depends on overpasses and clouds")
            },
            Family::WorldCover => crate::land_cover::estimate(&area.bounds),
            Family::PinnedVector => {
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
                    (None, _) if descriptor.id == crate::natural_earth::RELIEF_ID => {
                        Estimate::unknown("shaded relief has raster cells, not features")
                    }
                    (None, _) => Estimate::unknown("the release's features were not counted"),
                };
                Estimates {
                    area_km2: None,
                    features,
                    download_bytes: match bytes {
                        Some(n) => Estimate::known_with(
                            n,
                            if descriptor.natural_earth.is_some() {
                                "the full pinned file on a cache miss. A verified local copy needs no transfer"
                            } else {
                                "the whole pinned file, measured; downloaded whatever the area"
                            },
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
            Family::Gebco => crate::gebco::estimate(descriptor, area.bounds),
            Family::Copernicus => {
                let Some(product) = CopernicusProduct::from_id(&descriptor.id) else {
                    return Estimates::unknown("unrecognised Copernicus product");
                };
                let (present, no_tile) = self.index_for(product).tiles_for(&area.bounds);
                let mut tiles_reason = if descriptor.release.pinned {
                    format!(
                        "1° tiles the {} release has in the area",
                        descriptor.release.id
                    )
                } else {
                    "1° tiles listed in the GLO-90 index".into()
                };
                if !present.is_empty() {
                    tiles_reason.push_str(&format!(
                        ", {} · DSM · EGM2008 metres",
                        product.spacing(&present)
                    ));
                }
                if !no_tile.is_empty() {
                    tiles_reason.push_str(&format!(
                        "; no tile for {} (open ocean or unpublished)",
                        cell_names(&no_tile)
                    ));
                }
                Estimates {
                    area_km2: None,
                    features: Estimate::unknown(
                        "a raster has cells, not features; see tiles for the tile count",
                    ),
                    // Only the job's HEADs measure the tiles; no size is
                    // guessed here.
                    download_bytes: Estimate::unknown(
                        "tile sizes vary with the terrain. Compressed blocks are measured during Add. The transfer stops at the reviewed cap",
                    ),
                    disk_bytes: Estimate::unknown(
                        "the managed copy holds each tile cropped to the area; its size is \
                         measured during the job",
                    ),
                    requests: Estimate::unknown(
                        "one HEAD per tile, then ranged GETs for the header and required native blocks",
                    ),
                    tiles: Some(Estimate::known_with(present.len() as u64, tiles_reason)),
                }
            }
            Family::Swiss => {
                Estimates::unknown("Review the chosen survey and spacing to count the tiles.")
            }
            Family::AwsTerrain => {
                let zoom = descriptor.xyz.as_ref().map(|t| t.default_zoom);
                self.estimate_at(descriptor, Some(area), zoom)
            }
        }
    }

    fn estimate_at(
        &self,
        descriptor: &DatasetDescriptor,
        area: Option<&Area>,
        zoom: Option<u8>,
    ) -> Estimates {
        if self.family != Family::AwsTerrain {
            return self.estimate(descriptor, area);
        }
        let Some(area) = area else {
            return Estimates::unknown(NO_AREA);
        };
        let (Some(xyz), Some(zoom)) = (&descriptor.xyz, zoom) else {
            return Estimates::unknown("the dataset declares no tiles to count");
        };
        let n = xyz_range(&area.bounds, zoom).count();
        let (w, h) = xyz_area_pixels(&area.bounds, zoom, xyz.tile_size);
        let disk = w.checked_mul(h).and_then(|c| c.checked_mul(4));
        Estimates {
            area_km2: None,
            features: Estimate::unknown(
                "a raster has cells, not features; see requests for the tile count",
            ),
            download_bytes: Estimate::known_with(
                n * XYZ_TILE_BYTE_LIMIT,
                format!(
                    "at most: {n} tiles × 256 KiB, the per-tile limit the job enforces; real \
                     tiles are usually smaller"
                ),
            ),
            disk_bytes: match disk {
                Some(bytes) => Estimate::known_with(
                    bytes,
                    format!("at most: uncompressed Float32 cells of the area at z{zoom}"),
                ),
                None => Estimate::unknown("the area's cells overflow a count"),
            },
            requests: Estimate::known_with(
                n,
                format!("one HTTPS GET per Terrarium tile at z{zoom}"),
            ),
            tiles: None,
        }
    }

    fn tile_index(&self, dataset_id: &str) -> Option<Arc<CopernicusTileIndex>> {
        let product = CopernicusProduct::from_id(dataset_id)?;
        Some(
            self.tile_index
                .clone()
                .unwrap_or_else(|| product.index().clone()),
        )
    }

    fn extra_blockers(&self, descriptor: &DatasetDescriptor, area: &Area) -> Vec<Blocker> {
        if let Some(source) = crate::census::archive(&descriptor.id)
            && !source.meets(&area.bounds)
        {
            return vec![Blocker::AreaUnsupported {
                reason: format!(
                    "This area is outside the indexed United States coverage. {}",
                    source.regions()
                ),
            }];
        }
        match self.family {
            Family::Copernicus => {
                let Some(product) = CopernicusProduct::from_id(&descriptor.id) else {
                    return vec![Blocker::AreaUnsupported {
                        reason: "unrecognised Copernicus product".into(),
                    }];
                };
                if !descriptor.elevation.as_ref().is_some_and(|e| {
                    e.vertical_reference == "EGM2008"
                        && e.vertical_unit == "metres"
                        && e.surface == crate::Surface::Dsm
                }) {
                    return vec![Blocker::AreaUnsupported {
                        reason: "Copernicus requires known EGM2008 surface heights in metres"
                            .into(),
                    }];
                }
                let (present, _) = self.index_for(product).tiles_for(&area.bounds);
                let n = present.len() as u64;
                if n == 0 {
                    vec![Blocker::AreaUnsupported {
                        reason: format!(
                            "no {} tile covers the area (open ocean or unpublished)",
                            descriptor.product.to_uppercase()
                        ),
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
            Family::Firms => crate::firms::check_area(area)
                .err()
                .map(|msg| Blocker::AreaUnsupported { reason: msg.into() })
                .into_iter()
                .collect(),
            Family::WorldCover => crate::land_cover::grid(&area.bounds)
                .err()
                .map(|why| Blocker::AreaUnsupported { reason: why.into() })
                .into_iter()
                .collect(),
            Family::Gebco => crate::gebco::blockers(descriptor, area.bounds),
            Family::Naip
            | Family::Overture
            | Family::PinnedVector
            | Family::AwsTerrain
            | Family::Swiss
            | Family::OpenTopography => Vec::new(),
        }
    }
}
