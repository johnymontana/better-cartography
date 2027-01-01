//! Service descriptors (#349): WFS 2.0.0 and OGC API Features endpoints a
//! user names by URL ("Connect a Service…").
//!
//! The fixed decisions, repeated here so they do not drift:
//!
//! - Bundled descriptors keep shipping with the app and search works
//!   offline. A service descriptor is the only network-derived descriptor:
//!   it is made only by an explicit describe call (carto-session's
//!   `describe_service`), cached in the session (never in the document or
//!   the bundle) and carries `cached_on` and `release.verified_on` set to
//!   the retrieval date.
//! - Licence `check` blocks Add. A service descriptor starts as `check`; it
//!   is `varies`, with the advertised AccessConstraints, Fees or licence
//!   link text in `note`, when the capabilities advertise terms. No generic
//!   acknowledgement clears either.
//! - The area is frozen at plan time as EPSG:4326 `lon_lat` (the existing
//!   [`Area`]); it is converted to the service's axis order only when the
//!   request is built.
//! - Requested and delivered detail stay distinct: a service descriptor has
//!   no `detail`, so `requested_detail` is `None`, and the job records no
//!   `delivered_detail`.
//! - An unknown estimate stays unknown with a reason.
//! - Credentials are opaque references; a user-entered service needs none
//!   in this build (`credential: none`).
//!
//! This module is pure data: nothing here reaches the network. The stages
//! are the pinned-file list, so `runner_for` dispatches by provider id.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CatalogError;
use crate::area::Area;
use crate::catalog::Catalog;
use crate::descriptor::{Coverage, DatasetDescriptor};
use crate::ogc_imagery::OgcImageryLayer;
use crate::plan::{AcquisitionPlan, Blocker, Estimate, Estimates, PlanRequest, Stage};
use crate::provider::{NO_AREA, Provider, shared_plan};
use crate::snapshot::ResolvedAsset;

/// The provider id of OGC API Features services.
pub const OGC_FEATURES_PROVIDER_ID: &str = "ogc-features";
/// The provider id of WFS 2.0.0 services.
pub const WFS_PROVIDER_ID: &str = "wfs";
/// The provider id of WMS 1.1.1 and 1.3.0 services (#348).
pub const WMS_PROVIDER_ID: &str = "wms";
/// The provider id of WMTS 1.0.0 services (#348).
pub const WMTS_PROVIDER_ID: &str = "wmts";

/// OGC API Features' default CRS, and a WFS output SRS requested when
/// advertised: longitude first.
pub const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";
/// EPSG:4326 as a WFS 2.0 urn: latitude first.
pub const EPSG_4326_URN: &str = "urn:ogc:def:crs:EPSG::4326";
/// GML 3.2, the output format every WFS 2.0.0 server offers.
pub const GML_32: &str = "application/gml+xml; version=3.2";

/// Which protocol a service speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    /// ID-batched queries of one verified FeatureServer or MapServer layer.
    Arcgis,
    /// OGC API - Features - Part 1: Core, with GeoJSON.
    OgcFeatures,
    /// WFS 2.0.0.
    Wfs,
    /// A STAC API (Item Search) or static catalog of imagery (#347).
    Stac,
    /// WMS 1.1.1 or 1.3.0 map imagery (#348).
    Wms,
    /// WMTS 1.0.0 map tiles (#348).
    Wmts,
}

impl ServiceKind {
    /// Every kind, one per line: what the session's service catalog is
    /// rebuilt over.
    #[rustfmt::skip]
    pub const ALL: &[ServiceKind] = &[
        ServiceKind::OgcFeatures,
        ServiceKind::Arcgis,
        ServiceKind::Wfs,
        ServiceKind::Stac,
        ServiceKind::Wms,
        ServiceKind::Wmts,
    ];

    /// The provider id of the kind's descriptors.
    pub fn provider_id(&self) -> &'static str {
        match self {
            ServiceKind::OgcFeatures => OGC_FEATURES_PROVIDER_ID,
            ServiceKind::Arcgis => "arcgis",
            ServiceKind::Wfs => WFS_PROVIDER_ID,
            ServiceKind::Stac => crate::stac::STAC_PROVIDER_ID,
            ServiceKind::Wms => WMS_PROVIDER_ID,
            ServiceKind::Wmts => WMTS_PROVIDER_ID,
        }
    }

    /// Whether the kind serves map imagery (a raster layer), not features.
    pub fn is_imagery(&self) -> bool {
        matches!(self, ServiceKind::Wms | ServiceKind::Wmts)
    }

    /// The kind as a person reads it: "OGC API Features", "WFS".
    pub fn title(&self) -> &'static str {
        match self {
            ServiceKind::OgcFeatures => "OGC API Features",
            ServiceKind::Arcgis => "ArcGIS REST",
            ServiceKind::Wfs => "WFS",
            ServiceKind::Stac => "STAC",
            ServiceKind::Wms => "WMS",
            ServiceKind::Wmts => "WMTS",
        }
    }

    /// The kind of a provider id.
    pub fn of_provider(provider_id: &str) -> Option<ServiceKind> {
        match provider_id {
            OGC_FEATURES_PROVIDER_ID => Some(ServiceKind::OgcFeatures),
            "arcgis" => Some(ServiceKind::Arcgis),
            WFS_PROVIDER_ID => Some(ServiceKind::Wfs),
            crate::stac::STAC_PROVIDER_ID => Some(ServiceKind::Stac),
            WMS_PROVIDER_ID => Some(ServiceKind::Wms),
            WMTS_PROVIDER_ID => Some(ServiceKind::Wmts),
            _ => None,
        }
    }
}

/// The axis order of a request's bounding box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAxisOrder {
    LonLat,
    LatLon,
}

/// User-confirmed facts from an ArcGIS Online search. Layer number is only
/// required when the item names a whole service. An empty field list asks
/// for all supported columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArcgisItemRequest {
    pub item_id: String,
    pub owner: String,
    pub modified: String,
    pub host: String,
    #[serde(default)]
    pub layer_id: Option<u32>,
    #[serde(default)]
    pub fields: Vec<String>,
}

/// Session-local evidence for an Assistant answer. The endpoint and bearer
/// never enter the model input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArcgisAccess {
    pub status: String,
    pub dataset_id: Option<String>,
    pub layer: Option<ArcgisLayer>,
    pub capabilities: Vec<String>,
    pub retrieved_on: Option<String>,
}

/// ArcGIS IDs and native coordinate system. Fields and raw coded values
/// are held in the descriptor columns. Never store tokenized URLs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArcgisLayer {
    pub layer_id: u32,
    pub server: String,
    pub object_id: String,
    pub global_id: Option<String>,
    pub wkid: u32,
    pub item_id: Option<String>,
    pub owner: Option<String>,
}

/// How a service's collection is requested: what the job reads, recorded
/// on a service descriptor as `service`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceEndpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arcgis: Option<ArcgisLayer>,
    pub kind: ServiceKind,
    /// Canonical: no query, fragment or user information.
    pub service_url: String,
    /// `1.0` (OGC API Features Core) or `2.0.0` (WFS).
    pub version: String,
    /// The OGC collection id, or the WFS typeName (prefixed).
    pub collection: String,
    /// `application/geo+json`, `application/json` or
    /// `application/gml+xml; version=3.2`.
    pub output_format: String,
    /// The WFS `SRSNAME` sent; `None` for OGC API (CRS84 by default).
    pub srs_name: Option<String>,
    /// The CRS of the request's bounding box: [`EPSG_4326_URN`] or
    /// [`CRS84`].
    pub bbox_crs: String,
    pub bbox_axis_order: ServiceAxisOrder,
    /// Next links (OGC API) or `ImplementsResultPaging` (WFS).
    pub paging: bool,
    /// Features asked for per page.
    pub page_size: u32,
    /// The OGC conformance classes, or the WFS constraints read.
    pub conformance: Vec<String>,
    /// Features in the whole collection when it was described; `None` when
    /// the service did not say.
    pub number_matched: Option<u64>,
    /// The capabilities (WFS) or landing (OGC API) document as read.
    pub capabilities: ResolvedAsset,
    /// How a STAC collection's true colour is read (#347).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stac: Option<crate::stac::StacCollection>,
    /// What a WMS or WMTS layer offers (#348); `None` for feature services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ogc_imagery: Option<OgcImageryLayer>,
}

/// A collection the service lists that this build cannot add, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnsupportedCollection {
    pub name: String,
    pub reason: String,
}

/// What describing a service found: one descriptor per collection or
/// feature type it can add.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceDescription {
    pub service_url: String,
    pub kind: ServiceKind,
    pub version: String,
    pub title: Option<String>,
    /// `YYYY-MM-DD`.
    pub retrieved_on: String,
    /// The terms the capabilities advertise (AccessConstraints, Fees, a
    /// licence link), as read; `None` when they advertise none.
    pub licence_text: Option<String>,
    pub output_formats: Vec<String>,
    pub datasets: Vec<DatasetDescriptor>,
    pub unsupported: Vec<UnsupportedCollection>,
}

/// The product id of a service's collection: `<slug>-<h8>`. `slug` is the
/// collection (or typeName) lowercased, every character outside
/// `[a-z0-9_-]` replaced by `_`, cut to 40 characters; `h8` is the first 8
/// hex characters of the SHA-256 of `"<canonical service url>\n<collection>"`.
/// `wfs.usa_states-1a2b3c4d` is a dataset id of one.
pub fn service_product_id(service_url: &str, collection: &str) -> String {
    let slug: String = collection
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let digest = Sha256::digest(format!("{service_url}\n{collection}").as_bytes());
    let h8: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{slug}-{h8}")
}

/// The descriptors one service gave, as one provider (`ogc-features` or
/// `wfs`). Stages are the pinned-file list; estimates are computed offline
/// from what describe counted.
pub struct ServiceProvider {
    kind: ServiceKind,
    descriptors: Vec<DatasetDescriptor>,
}

impl ServiceProvider {
    pub fn new(kind: ServiceKind, mut descriptors: Vec<DatasetDescriptor>) -> ServiceProvider {
        descriptors.sort_by(|a, b| a.id.cmp(&b.id));
        ServiceProvider { kind, descriptors }
    }

    pub fn kind(&self) -> ServiceKind {
        self.kind
    }
}

/// The reason every service estimate of bytes gives.
const SERVICE_BYTES_UNKNOWN: &str =
    "a service does not say how large its pages are; counted while the job pages through it";
const SERVICE_DISK_UNKNOWN: &str =
    "the working copy's size depends on what lies inside the area; measured during the job";

impl Provider for ServiceProvider {
    fn id(&self) -> &str {
        self.kind.provider_id()
    }

    fn descriptors(&self) -> &[DatasetDescriptor] {
        &self.descriptors
    }

    fn stages(&self, _descriptor: &DatasetDescriptor) -> Vec<Stage> {
        use Stage::*;
        match self.kind {
            ServiceKind::Wmts => vec![
                ResolveRelease,
                ListTiles,
                Download,
                Verify,
                ClipWrite,
                AddLayer,
            ],
            _ => vec![ResolveRelease, Download, Verify, ClipWrite, AddLayer],
        }
    }

    fn estimate(&self, descriptor: &DatasetDescriptor, area: Option<&Area>) -> Estimates {
        // Listed for discovery only (#835): nothing it would cost is
        // counted, and the reason says why.
        if let Some(reason) = &descriptor.unavailable {
            return Estimates::unknown(&format!("not addable in this build: {reason}"));
        }
        // A scene-only STAC dataset (#835): nothing is counted before
        // scenes are chosen, whatever the area; `plan` estimates a plan
        // that names scenes.
        if scenes_required(descriptor).is_some() {
            return Estimates::unknown(crate::plan::UNTIL_SCENES_CHOSEN);
        }
        let Some(area) = area else {
            return Estimates::unknown(NO_AREA);
        };
        if self.kind.is_imagery() {
            // The plan's refinement (carto-session) replaces these once the
            // resolution is chosen.
            let until = "unknown until the plan's resolution is chosen";
            return Estimates {
                area_km2: None,
                features: Estimate::unknown(IMAGERY_NO_FEATURES),
                download_bytes: Estimate::unknown(IMAGERY_BYTES_UNKNOWN),
                disk_bytes: Estimate::unknown(until),
                requests: Estimate::unknown(until),
                tiles: (self.kind == ServiceKind::Wmts).then(|| Estimate::unknown(until)),
            };
        }
        let endpoint = descriptor.service.as_ref();
        if let Some(stac) = endpoint.and_then(|e| e.stac.as_ref()) {
            return stac_estimates(stac, area);
        }
        let matched = endpoint.and_then(|e| e.number_matched);
        let counted_on = descriptor
            .release
            .date
            .as_deref()
            .unwrap_or("when described");
        let covers = match &descriptor.coverage {
            Coverage::Bounds(extent) => area.bounds.contains(extent),
            Coverage::Global => {
                area.bounds.west <= -180.0
                    && area.bounds.east >= 180.0
                    && area.bounds.south <= -90.0
                    && area.bounds.north >= 90.0
            }
            Coverage::Described(_) => false,
        };
        let features = match (matched, covers) {
            (Some(n), true) => Estimate::known(n),
            (Some(n), false) => Estimate::unknown(format!(
                "the collection has {n} features (counted {counted_on}); how many lie in the \
                 area is counted by the job"
            )),
            (None, _) => Estimate::unknown("the service did not count the collection's features"),
        };
        let requests = match endpoint {
            Some(e) => service_requests(descriptor, e, if covers { matched } else { None }),
            None => Estimate::unknown("not a service dataset"),
        };
        Estimates {
            area_km2: None,
            features,
            download_bytes: Estimate::unknown(SERVICE_BYTES_UNKNOWN),
            disk_bytes: Estimate::unknown(SERVICE_DISK_UNKNOWN),
            requests,
            tiles: None,
        }
    }

    /// The shared plan, with `cached_on` the date the service was read
    /// (the descriptor's release date), not the bundle's.
    fn plan(
        &self,
        descriptor: &DatasetDescriptor,
        area: Area,
        request: &PlanRequest,
        cached_on: &str,
    ) -> AcquisitionPlan {
        let retrieved_on = descriptor.release.date.as_deref().unwrap_or(cached_on);
        let mut plan = shared_plan(self, descriptor, area, request, retrieved_on);
        // A scene-only STAC dataset (#835) is blocked until the plan names
        // scenes; then it has the composite's estimates.
        if let Some(stac) = scenes_required(descriptor).filter(|_| descriptor.unavailable.is_none())
        {
            let chosen = request
                .service_options
                .as_ref()
                .and_then(|o| o.imagery.as_ref())
                .is_some_and(|i| !i.scenes.is_empty());
            if chosen {
                plan.estimates = stac_estimates(stac, &plan.area);
            } else {
                plan.blockers.push(Blocker::ScenesNotChosen);
                plan.acquirable = false;
            }
        }
        plan
    }

    /// A STAC composite larger than [`MAX_COMPOSITE_PIXELS`](crate::MAX_COMPOSITE_PIXELS)
    /// at its native resolution is refused at plan time, with the remedy.
    fn extra_blockers(&self, descriptor: &DatasetDescriptor, area: &Area) -> Vec<Blocker> {
        let Some(stac) = descriptor.service.as_ref().and_then(|e| e.stac.as_ref()) else {
            return Vec::new();
        };
        stac_pixel_blocker(stac, area).into_iter().collect()
    }
}

/// The STAC collection of `descriptor` when it composites only explicit
/// scenes (`StacCollection::scenes_required`, the bundled Earth Search
/// datasets).
fn scenes_required(descriptor: &DatasetDescriptor) -> Option<&crate::stac::StacCollection> {
    descriptor
        .service
        .as_ref()
        .and_then(|e| e.stac.as_ref())
        .filter(|s| s.scenes_required)
}

/// [`Blocker::AreaUnsupported`] when the composite of `area` at the
/// collection's resolution passes [`MAX_COMPOSITE_PIXELS`](crate::MAX_COMPOSITE_PIXELS).
fn stac_pixel_blocker(stac: &crate::stac::StacCollection, area: &Area) -> Option<Blocker> {
    let cap = crate::stac::MAX_COMPOSITE_PIXELS;
    let pixels = crate::stac::composite_pixels(&area.bounds, stac.resolution_m)?;
    (pixels > cap).then(|| Blocker::AreaUnsupported {
        reason: format!(
            "the composite would be {:.1} megapixels at {} m; at most {} — choose a smaller area",
            pixels as f64 / 1e6,
            stac.resolution_m,
            cap / 1_000_000
        ),
    })
}

/// A STAC composite's estimates: cells, not features; band windows whose
/// byte count only the job measures; at most an uncompressed RGBA grid.
fn stac_estimates(stac: &crate::stac::StacCollection, area: &Area) -> Estimates {
    let pixels = crate::stac::composite_pixels(&area.bounds, stac.resolution_m);
    let requests = match stac.mode {
        crate::stac::StacMode::Api => "at least: one search page (or one item per chosen scene)",
        crate::stac::StacMode::Static => "at least: the collection and its item documents",
    };
    Estimates {
        area_km2: None,
        features: Estimate::unknown(
            "imagery has cells, not features; see disk for the composite's size",
        ),
        download_bytes: Estimate::unknown(
            "only the area's window of each band is read (byte ranges of cloud-optimized \
             GeoTIFFs); how many bytes that is depends on each file's tiling and is counted by \
             the job",
        ),
        disk_bytes: match pixels {
            Some(p) => Estimate::known_with(
                p.saturating_mul(4),
                format!(
                    "at most: about {p} pixels at {} m, 8-bit RGBA before compression; while it \
                     runs, the job also stages each scene's band windows (compressed Float32, \
                     three per scene) in temporary space, at most {} MiB",
                    stac.resolution_m,
                    crate::stac::MAX_STAGED_WINDOW_BYTES / (1024 * 1024)
                ),
            ),
            None => Estimate::unknown("the area's pixels could not be counted"),
        },
        requests: Estimate::known_with(
            2,
            format!(
                "{requests}, then a probe and byte ranges per band asset (three per scene); \
                 more for a larger area"
            ),
        ),
        tiles: None,
    }
}

/// Why an imagery plan's feature estimate is unknown (#348).
pub const IMAGERY_NO_FEATURES: &str = "imagery has no features";
/// Why an imagery plan's download estimate is unknown (#348).
pub const IMAGERY_BYTES_UNKNOWN: &str = "depends on the service's compression";

/// The data type of a service column read from a sample feature rather
/// than a schema (queryables, DescribeFeatureType).
pub const SERVICE_SAMPLE_TYPE: &str = "unknown (from a sample)";

/// The requests the job's `resolve_release` makes before the first page,
/// when every service answer is JSON on the first try: WFS reads
/// GetCapabilities and DescribeFeatureType; OGC API reads the landing
/// page, `/conformance` and the collection, then `/queryables` unless the
/// columns came from a sample.
pub fn service_resolve_requests(descriptor: &DatasetDescriptor, endpoint: &ServiceEndpoint) -> u64 {
    match endpoint.kind {
        ServiceKind::Wfs => 2,
        ServiceKind::Arcgis => 6,
        // GetCapabilities read again (#348).
        ServiceKind::Wms | ServiceKind::Wmts => 1,
        ServiceKind::OgcFeatures => {
            let typed = !descriptor.columns.is_empty()
                && descriptor
                    .columns
                    .iter()
                    .all(|c| c.data_type != SERVICE_SAMPLE_TYPE);
            3 + u64::from(typed)
        }
        // The first search page (API) or the collection (static).
        ServiceKind::Stac => 1,
    }
}

/// A service dataset's request estimate. Nothing offline bounds it from
/// above: a service may return fewer features per page than asked for (an
/// OGC API `limit` it caps, a WFS server-side maximum), and an OGC API
/// server answering HTML is asked once more with `f=json`. So the value is
/// a lower bound, and says so.
fn service_requests(
    descriptor: &DatasetDescriptor,
    endpoint: &ServiceEndpoint,
    in_area: Option<u64>,
) -> Estimate<u64> {
    let resolve = service_resolve_requests(descriptor, endpoint);
    let page_size = u64::from(endpoint.page_size.max(1));
    let what = match endpoint.kind {
        ServiceKind::Wfs => "GetCapabilities and DescribeFeatureType read again",
        ServiceKind::Arcgis => {
            "layer metadata, count and object IDs checked before the batches and again after transfer"
        }
        ServiceKind::OgcFeatures if resolve == 4 => {
            "the landing page, conformance, collection and queryables read again"
        }
        ServiceKind::OgcFeatures => "the landing page, conformance and collection read again",
        ServiceKind::Stac => "the scene search or items read",
        ServiceKind::Wms | ServiceKind::Wmts => "GetCapabilities read again",
    };
    let fewer = format!("more when the service returns fewer than {page_size} features per page");
    match in_area {
        Some(n) => Estimate::known_with(
            resolve + n.div_ceil(page_size).max(1),
            format!(
                "at least: {what}, then one request per {page_size} of the {n} features; {fewer}"
            ),
        ),
        None => Estimate::known_with(
            resolve + 1,
            format!(
                "at least: {what}, then one or more pages; how many lie in the area is counted \
                 by the job, and {fewer}"
            ),
        ),
    }
}

/// A base provider reached through an `Arc<Catalog>`: how
/// [`Catalog::with_service_providers`] keeps the bundled providers without
/// rebuilding them.
struct Forwarding {
    base: Arc<Catalog>,
    id: String,
}

impl Forwarding {
    fn inner(&self) -> &dyn Provider {
        self.base
            .provider(&self.id)
            .expect("a forwarded provider is in its base catalog")
    }
}

impl Provider for Forwarding {
    fn id(&self) -> &str {
        &self.id
    }
    fn descriptors(&self) -> &[DatasetDescriptor] {
        self.inner().descriptors()
    }
    fn stages(&self, descriptor: &DatasetDescriptor) -> Vec<Stage> {
        self.inner().stages(descriptor)
    }
    fn estimate(&self, descriptor: &DatasetDescriptor, area: Option<&Area>) -> Estimates {
        self.inner().estimate(descriptor, area)
    }
    fn tile_index(&self, dataset_id: &str) -> Option<Arc<crate::CopernicusTileIndex>> {
        self.inner().tile_index(dataset_id)
    }
    fn forwarded_from(&self) -> Option<&Arc<Catalog>> {
        Some(&self.base)
    }
    fn as_usgs(&self) -> Option<&crate::usgs::UsgsProvider> {
        self.inner().as_usgs()
    }
    fn extra_blockers(
        &self,
        descriptor: &DatasetDescriptor,
        area: &Area,
    ) -> Vec<crate::plan::Blocker> {
        self.inner().extra_blockers(descriptor, area)
    }
    fn estimate_at(
        &self,
        descriptor: &DatasetDescriptor,
        area: Option<&Area>,
        zoom: Option<u8>,
    ) -> Estimates {
        self.inner().estimate_at(descriptor, area, zoom)
    }
    fn plan(
        &self,
        descriptor: &DatasetDescriptor,
        area: Area,
        request: &crate::plan::PlanRequest,
        cached_on: &str,
    ) -> crate::plan::AcquisitionPlan {
        self.inner().plan(descriptor, area, request, cached_on)
    }
}

impl Catalog {
    /// `base`'s providers, each [`ServiceProvider`] replacing the base's
    /// provider of the same id; every other base provider is forwarded
    /// unchanged. The bundle date stays the base's: a service descriptor
    /// carries its own `cached_on` (the retrieval date) in its release.
    pub fn with_service_providers(
        base: &Arc<Catalog>,
        services: Vec<ServiceProvider>,
    ) -> Result<Catalog, CatalogError> {
        let mut providers: Vec<Box<dyn Provider>> = Vec::new();
        for p in base.providers() {
            if services.iter().any(|s| s.id() == p.id()) {
                continue;
            }
            // A provider the base itself forwards is forwarded from where
            // it lives, so rebuilding a catalog from the previous one (each
            // describe, each licence edit) never chains or keeps the
            // previous catalogs alive.
            let base = p.forwarded_from().unwrap_or(base).clone();
            providers.push(Box::new(Forwarding {
                base,
                id: p.id().to_string(),
            }));
        }
        for s in services {
            providers.push(Box::new(s));
        }
        Catalog::from_providers(providers, base.cached_on())
    }
}

impl Catalog {
    /// `base`'s providers with `provider` in place of the one of its id
    /// (added when `base` has none); every other base provider is
    /// forwarded unchanged, as [`with_service_providers`](Self::with_service_providers)
    /// does (#354: a USGS provider with a search's selection).
    pub fn with_replaced_provider(
        base: &Arc<Catalog>,
        provider: Box<dyn Provider>,
    ) -> Result<Catalog, CatalogError> {
        let mut providers: Vec<Box<dyn Provider>> = Vec::new();
        for p in base.providers().filter(|p| p.id() != provider.id()) {
            let base = p.forwarded_from().unwrap_or(base).clone();
            providers.push(Box::new(Forwarding {
                base,
                id: p.id().to_string(),
            }));
        }
        providers.push(provider);
        Catalog::from_providers(providers, base.cached_on())
    }
}

#[cfg(test)]
mod tests {
    use carto_core::Bbox;

    use super::*;
    use crate::{
        AreaKind, Blocker, Column, CredentialNeed, CredentialRef, GeographicBounds, Geometry,
        Licence, LicenceStatus, NetworkDisclosure, PlanRequest, Release, is_dataset_id,
    };

    const URL: &str = "https://example.org/geoserver/wfs";

    fn area(west: f64, south: f64, east: f64, north: f64) -> Area {
        Area::freeze(
            AreaKind::MapExtent,
            GeographicBounds {
                west,
                south,
                east,
                north,
            },
            "EPSG:4326",
            Bbox::new(west, south, east, north),
            1,
        )
        .unwrap()
    }

    fn descriptor(
        licence: LicenceStatus,
        note: Option<&str>,
        matched: Option<u64>,
    ) -> DatasetDescriptor {
        let product = service_product_id(URL, "usa:states");
        DatasetDescriptor {
            natural_earth: None,
            boundary: None,
            id: format!("wfs.{product}"),
            provider_id: "wfs".into(),
            provider_name: "example.org".into(),
            product,
            title: "States".into(),
            summary: "US states".into(),
            geometry: Geometry::Polygons,
            coverage: Coverage::Bounds(GeographicBounds {
                west: -125.0,
                south: 24.0,
                east: -66.0,
                north: 50.0,
            }),
            release: Release {
                id: "capabilities-0123456789abcdef".into(),
                date: Some("2026-10-21".into()),
                pinned: false,
                verified_on: Some("2026-10-21".into()),
                note: Some("a live service has no release".into()),
            },
            licence: Licence {
                publication: None,
                status: licence,
                name: None,
                url: None,
                attribution: None,
                checked_on: None,
                restrictions: Vec::new(),
                note: note.map(str::to_owned),
            },
            attribution_required: false,
            columns: vec![Column {
                name: "STATE_NAME".into(),
                data_type: "xsd:string".into(),
                doc: None,
            }],
            sample_rows: Vec::new(),
            elevation: None,
            detail: None,
            source_location: URL.into(),
            network: NetworkDisclosure {
                destination_host: "example.org".into(),
                sends: "HTTPS GET requests with the area's bounding box".into(),
                can_reveal_area: true,
            },
            credential: CredentialNeed::None,
            feature_key: None,
            keywords: vec!["wfs".into()],
            estimate_basis: "numberMatched".into(),
            pinned_assets: Vec::new(),
            feature_count: None,
            xyz: None,
            parts: None,
            part_index: Vec::new(),
            service: Some(ServiceEndpoint {
                arcgis: None,
                kind: ServiceKind::Wfs,
                service_url: URL.into(),
                version: "2.0.0".into(),
                collection: "usa:states".into(),
                output_format: "application/json".into(),
                srs_name: Some(EPSG_4326_URN.into()),
                bbox_crs: EPSG_4326_URN.into(),
                bbox_axis_order: ServiceAxisOrder::LatLon,
                paging: true,
                page_size: 1000,
                conformance: vec!["ImplementsResultPaging".into()],
                number_matched: matched,
                capabilities: ResolvedAsset {
                    location: URL.into(),
                    bytes: Some(10),
                    sha256: Some("00".into()),
                    etag: None,
                    last_modified: None,
                    bbox: None,
                    pinned: None,
                    published_checksum: None,
                    item: None,
                },
                stac: None,
                ogc_imagery: None,
            }),
            unavailable: None,
        }
    }

    fn catalog(d: DatasetDescriptor) -> Catalog {
        let base = Arc::new(Catalog::from_json(crate::BUNDLED_DESCRIPTORS).unwrap());
        Catalog::with_service_providers(
            &base,
            vec![ServiceProvider::new(ServiceKind::Wfs, vec![d])],
        )
        .unwrap()
    }

    #[test]
    fn printing_requires_a_fresh_review_of_the_same_service_and_terms() {
        use crate::{PublicationReview, SourceSnapshot, UseDecision::*};
        let mut d = descriptor(LicenceStatus::Known, None, None);
        let digest = "0123456789abcdef".repeat(4);
        d.service.as_mut().unwrap().capabilities.sha256 = Some(digest);
        d.release.id.push_str("-fedcba9876543210");
        d.attribution_required = true;
        d.licence.attribution = Some("Survey team".into());
        d.licence.name = Some("Test terms".into());
        d.licence.publication = Some(PublicationReview {
            release_id: d.release.id.clone(),
            printing: Some(true),
            embedding: Some(true),
            redistribution: Some(true),
        });
        let inspect = |d: &mut DatasetDescriptor, day: &str| {
            d.release.date = Some(day.into());
            d.release.verified_on = Some(day.into());
            d.release.note = Some(format!(
                "a live service has no release: the capabilities read on {day} (ETag none, Last-Modified none)"
            ));
        };
        let review = |d: &mut DatasetDescriptor, day: &str| {
            d.licence.checked_on = Some(day.into());
            d.licence.note = Some(format!("Paper only; entered by the user on {day}"));
        };
        inspect(&mut d, "2026-12-29");
        review(&mut d, "2026-12-30");
        let saved: SourceSnapshot = serde_json::from_value(serde_json::json!({
            "dataset_id": d.id, "provider_id": d.provider_id, "release": d.release,
            "plan_id": "example", "requested_area": area(-80.0,32.0,-79.0,33.0),
            "completeness": {"kind": "complete"}, "transformations": [],
            "resolved_assets": [d.service.as_ref().unwrap().capabilities],
            "licence": d.licence, "attribution": d.licence.attribution,
            "retrieved_on": "2026-12-31", "credential": CredentialRef::None
        }))
        .unwrap();
        assert_eq!(saved.edition_rights(Catalog::bundled()).printing, Unknown);
        assert_eq!(
            saved.edition_rights(&catalog(d.clone())).printing,
            Conditional
        );
        review(&mut d, "2027-01-01");
        assert_eq!(
            saved.edition_rights(&catalog(d.clone())).printing,
            Conditional
        );
        inspect(&mut d, "2027-01-01");
        let installed = catalog(d.clone());
        let rights = saved.edition_rights(&installed);
        assert_eq!(rights.printing, Conditional);
        assert_eq!(rights.embedding, Unknown);
        assert_eq!(rights.redistribution, Unknown);
        assert_eq!(rights.caching, Unknown);

        let refused = |alter: fn(&mut SourceSnapshot)| {
            let mut edited = saved.clone();
            alter(&mut edited);
            assert_eq!(edited.edition_rights(&installed).printing, Unknown);
        };
        refused(|s| s.resolved_assets.clear());
        refused(|s| {
            s.resolved_assets[0]
                .sha256
                .as_mut()
                .unwrap()
                .replace_range(63.., "0")
        });
        refused(|s| s.resolved_assets[0].location.push_str("/other"));
        refused(|s| s.attribution = None);
        refused(|s| s.release.note = None);
        refused(|s| s.licence.note = Some("Other; entered by the user on 2026-12-30".into()));
        refused(|s| s.licence.restrictions.push("No print".into()));
        refused(|s| s.licence.publication.as_mut().unwrap().embedding = Some(false));
        refused(|s| s.retrieved_on = "2026-12-29".into());

        let declined = |alter: fn(&mut DatasetDescriptor)| {
            let mut host = d.clone();
            alter(&mut host);
            assert_eq!(saved.edition_rights(&catalog(host)).printing, Unknown);
        };
        declined(|h| h.licence.publication = None);
        declined(|h| h.licence.publication.as_mut().unwrap().printing = Some(false));
        declined(|h| {
            h.release.id = "capabilities-0123456789abcdef-0123456789abcdef".into();
            h.licence.publication.as_mut().unwrap().release_id = h.release.id.clone();
        });
        review(&mut d, "2027-02-29");
        assert_eq!(saved.edition_rights(&catalog(d.clone())).printing, Unknown);
        review(&mut d, "2026-12-31");
        assert_eq!(saved.edition_rights(&catalog(d)).printing, Unknown);
    }

    fn request(id: &str) -> PlanRequest {
        PlanRequest {
            area_rule: Default::default(),
            dataset_id: id.into(),
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        }
    }

    #[test]
    fn service_product_ids_are_valid_and_stable() {
        let a = service_product_id(URL, "usa:states");
        assert_eq!(a, service_product_id(URL, "usa:states"));
        assert!(a.starts_with("usa_states-"), "{a}");
        assert_eq!(a.len(), "usa_states-".len() + 8);
        assert!(is_dataset_id(&format!("wfs.{a}")));
        assert!(is_dataset_id(&format!("ogc-features.{a}")));
        // Another service or another collection gives another id.
        assert_ne!(a, service_product_id("https://other.org/wfs", "usa:states"));
        assert_ne!(a, service_product_id(URL, "usa:counties"));
        // Odd characters become `_`, and the slug is cut at 40.
        let long = service_product_id(URL, &"Ä b.C/".repeat(20));
        let (slug, hash) = long.rsplit_once('-').unwrap();
        assert_eq!(slug.chars().count(), 40);
        assert!(slug.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()) && hash.len() == 8);
        assert!(is_dataset_id(&format!("wfs.{long}")));
        // Frozen literally: the hash is of "<url>\n<collection>".
        let digest = Sha256::digest(format!("{URL}\nusa:states").as_bytes());
        assert_eq!(
            &a[11..],
            &format!(
                "{:02x}{:02x}{:02x}{:02x}",
                digest[0], digest[1], digest[2], digest[3]
            )
        );
    }

    #[test]
    fn service_check_or_varies_blocks_the_plan_with_the_reason() {
        let mut read_today = descriptor(LicenceStatus::Check, None, Some(49));
        read_today.release.date = Some("2026-11-02".into());
        let check = catalog(read_today);
        let id = check
            .descriptors()
            .find(|d| d.provider_id == "wfs")
            .unwrap()
            .id
            .clone();
        let plan = check
            .plan(&request(&id), area(-130.0, 20.0, -60.0, 55.0))
            .unwrap();
        assert!(!plan.acquirable);
        assert!(matches!(
            &plan.blockers[..],
            [Blocker::LicenceToCheck { .. }]
        ));
        assert_eq!(plan.requested_detail, None);
        assert_eq!(plan.provider_id, "wfs");
        // The plan says when the service was read, not the bundle's date.
        assert_eq!(plan.cached_on, "2026-11-02");
        assert_ne!(check.cached_on(), "2026-11-02");
        assert!(plan.is_consistent());
        let stages: Vec<&str> = plan.stages.iter().map(Stage::as_str).collect();
        assert_eq!(
            stages,
            [
                "resolve_release",
                "download",
                "verify",
                "clip_write",
                "add_layer"
            ]
        );

        let varies = catalog(descriptor(
            LicenceStatus::Varies,
            Some("AccessConstraints: internal use only"),
            Some(49),
        ));
        let plan = varies
            .plan(&request(&id), area(-130.0, 20.0, -60.0, 55.0))
            .unwrap();
        assert!(!plan.acquirable);
        assert_eq!(
            plan.blockers[0].reason(),
            "licence varies: AccessConstraints: internal use only"
        );
    }

    #[test]
    fn service_estimates_are_explained() {
        let c = catalog(descriptor(LicenceStatus::Check, None, Some(49)));
        let d = c
            .descriptors()
            .find(|d| d.provider_id == "wfs")
            .unwrap()
            .clone();
        let provider = c.provider("wfs").unwrap();
        // The area holds the whole collection: its count is the estimate.
        let all = provider.estimate(&d, Some(&area(-130.0, 20.0, -60.0, 55.0)));
        assert!(all.all_explained());
        assert_eq!(all.features.value, Some(49));
        // A lower bound: GetCapabilities and DescribeFeatureType, then one
        // page of 1000; a service may return fewer per page.
        assert_eq!(all.requests.value, Some(3));
        let reason = all.requests.reason.as_deref().unwrap();
        assert!(reason.starts_with("at least"), "{reason}");
        assert!(
            reason.contains("fewer than 1000 features per page"),
            "{reason}"
        );
        assert_eq!(all.download_bytes.value, None);
        assert_eq!(all.disk_bytes.value, None);
        // A part of it: unknown, with the collection's count and its date.
        let part = provider.estimate(&d, Some(&area(-100.0, 30.0, -90.0, 40.0)));
        assert!(part.all_explained());
        assert_eq!(part.features.value, None);
        assert_eq!(
            part.features.reason.as_deref(),
            Some(
                "the collection has 49 features (counted 2026-10-21); how many lie in the area \
                 is counted by the job"
            )
        );
        // A part of it: the resolve requests and one page, at least.
        assert_eq!(part.requests.value, Some(3));
        assert!(
            part.requests
                .reason
                .as_deref()
                .unwrap()
                .starts_with("at least")
        );
        // Not counted: still a lower bound, explained.
        let uncounted = catalog(descriptor(LicenceStatus::Check, None, None));
        let d = uncounted
            .descriptors()
            .find(|d| d.provider_id == "wfs")
            .unwrap()
            .clone();
        let e = uncounted
            .provider("wfs")
            .unwrap()
            .estimate(&d, Some(&area(-100.0, 30.0, -90.0, 40.0)));
        assert!(e.all_explained());
        assert_eq!(e.requests.value, Some(3));
        // OGC API with typed columns reads four documents before paging.
        let mut ogc = d.clone();
        let endpoint = ogc.service.as_mut().unwrap();
        endpoint.kind = ServiceKind::OgcFeatures;
        assert_eq!(
            service_resolve_requests(&ogc, ogc.service.as_ref().unwrap()),
            4
        );
        ogc.columns[0].data_type = SERVICE_SAMPLE_TYPE.into();
        assert_eq!(
            service_resolve_requests(&ogc, ogc.service.as_ref().unwrap()),
            3
        );
        assert_eq!(provider.estimate(&d, None), Estimates::unknown(NO_AREA));
    }

    #[test]
    fn service_providers_replace_their_kind_and_forward_the_rest() {
        let base = Arc::new(Catalog::from_json(crate::BUNDLED_DESCRIPTORS).unwrap());
        let first = Catalog::with_service_providers(
            &base,
            vec![ServiceProvider::new(
                ServiceKind::Wfs,
                vec![descriptor(LicenceStatus::Check, None, None)],
            )],
        )
        .unwrap();
        let bundled = base.descriptors().count();
        assert_eq!(first.descriptors().count(), bundled + 1);
        assert_eq!(first.cached_on(), base.cached_on());
        // Bundled plans are unchanged through the forwarding provider.
        let ne = "natural-earth.ne_110m_admin_0_countries";
        let a = area(-10.0, 40.0, 20.0, 55.0);
        assert_eq!(
            first.plan(&request(ne), a.clone()).unwrap(),
            base.plan(&request(ne), a).unwrap()
        );
        // A second WFS provider replaces the first.
        let second = Catalog::with_service_providers(
            &base,
            vec![ServiceProvider::new(ServiceKind::Wfs, Vec::new())],
        )
        .unwrap();
        assert_eq!(second.descriptors().count(), bundled);
        let ids: Vec<&str> = first.providers().map(|p| p.id()).collect();
        assert!(ids.contains(&"wfs") && ids.contains(&"overture"), "{ids:?}");
        // Rebuilding from the previous result never chains: every forwarded
        // provider still forwards to the base, and the earlier catalogs are
        // released.
        let mut current = Arc::new(first);
        for _ in 0..5 {
            let next = Catalog::with_service_providers(
                &current,
                vec![ServiceProvider::new(
                    ServiceKind::Wfs,
                    vec![descriptor(LicenceStatus::Check, None, None)],
                )],
            )
            .unwrap();
            let previous = std::mem::replace(&mut current, Arc::new(next));
            assert_eq!(Arc::strong_count(&previous), 1);
        }
        for p in current.providers().filter(|p| p.id() != "wfs") {
            assert!(
                Arc::ptr_eq(p.forwarded_from().unwrap(), &base),
                "{}",
                p.id()
            );
        }
        assert_eq!(
            current
                .plan(&request(ne), area(-10.0, 40.0, 20.0, 55.0))
                .unwrap(),
            base.plan(&request(ne), area(-10.0, 40.0, 20.0, 55.0))
                .unwrap()
        );
    }
}

/// A provider's listing, before asking for a schema or sampling a feature.
/// Neither field is an instruction, an address, or evidence of compatibility.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListedCollection {
    pub name: String,
    pub title: Option<String>,
}

/// A single read-only Add Source response. Only inspected descriptors can
/// be selected for registration. A partial list is never interpreted as a
/// replacement for a previously saved source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceInspection {
    pub description: ServiceDescription,
    pub uninspected: Vec<ListedCollection>,
    pub incomplete: Vec<String>,
}
