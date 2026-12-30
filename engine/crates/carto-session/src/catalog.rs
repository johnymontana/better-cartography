//! The data catalog (#51, ADR 0014): search, describe and plan over the
//! bundled descriptors of `carto-catalog`.
//!
//! All three are inspections. They read the descriptors embedded in the
//! build and the document's view, contact no network (CAT-01) and commit
//! nothing: no document transaction spans network work, and a plan is not
//! an acquisition. #336 runs a plan as a job; its one Undo step per add is
//! that issue's contract.
//!
//! An area is frozen here: the map extent ([`Session::view_extent`]) or the
//! caller's current-view snapshot, in the map CRS, mapped to lon/lat and
//! stamped with the map CRS, the rectangle read and the document revision
//! (CAT-02A). The bounds are the rectangle the user saw, not a padded query
//! envelope ([`lonlat_footprint`]); `carto_data::window::layer_window`
//! decides whether it lies inside the map projection's valid region. A view
//! that holds the projection's whole world (an Equal Earth world map, whose
//! corners lie beyond its outline) is the whole world. An area that reaches
//! beyond the outline otherwise, or crosses the antimeridian, is not one
//! lon/lat rectangle: a view snapshot is refused at `/view_extent`, and the
//! map extent gives a plan blocked with `Blocker::AreaUnsupported` and the
//! remedy (plan each side of 180° separately).
//!
//! A place (#56) arrives already in lon/lat: the host looked it up (Apple
//! Maps, before the plan) or the user typed its bounds. Its bounds are kept
//! exactly; the map CRS and the place's envelope in it are recorded as the
//! source, and a place outside the map projection or across the
//! antimeridian is refused at `/area/bounds`, never widened.
//!
//! A route corridor, a selected polygon and typed bounds (#778) are frozen
//! by `catalog_area.rs`, with their exact shape when they have one.

use carto_catalog::{
    AREA_CRS, Area, AreaKind, CatalogError, CredentialRef, GeographicBounds, PLACE_PROVIDERS,
};

use crate::{
    AcquisitionPlan, Bbox, CatalogSearchPage, DatasetDescriptor, Estimates, PlanRequest, Session,
    SessionError, ValidationProblem,
};

pub use carto_catalog::SearchRequest as CatalogSearchRequest;

pub(crate) fn invalid(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// Isolated QA search index. No attached credentials, document access,
/// service endpoints, mutation methods or acquisition launcher.
pub struct CatalogReplay {
    session: Session,
    rejected: u64,
}

impl CatalogReplay {
    pub const QUESTIONS: &'static str = carto_catalog::replay::QUESTIONS;

    pub fn new(rows: u32) -> Result<Self, SessionError> {
        let index = carto_catalog::replay::index(rows)
            .map_err(|e| invalid("/rows", "range", e.to_string()))?;
        let mut session = Session::new("Catalog replay");
        session.set_acquisition_catalog(std::sync::Arc::new(index));
        Ok(Self {
            session,
            rejected: 0,
        })
    }

    pub fn search(
        &mut self,
        request: CatalogSearchRequest,
    ) -> Result<CatalogSearchPage, SessionError> {
        use carto_data::http::NetworkDenied;
        let _guard = NetworkDenied::enter();
        let before = NetworkDenied::rejected_requests();
        let result = self.session.catalog_search(request);
        self.rejected = self
            .rejected
            .saturating_add(NetworkDenied::rejected_requests().saturating_sub(before));
        result
    }

    pub fn rejected_requests(&self) -> u64 {
        self.rejected
    }
}

impl Session {
    /// Inspect one permitted UTC date window or the exact stored layer, offline.
    pub fn catalog_firms(
        &self,
        dataset: &str,
        layer: Option<&str>,
    ) -> Result<carto_catalog::firms::FirmsReport, SessionError> {
        self.firms_at(dataset, layer, carto_catalog::firms::now())
    }

    pub(crate) fn firms_at(
        &self,
        dataset: &str,
        layer: Option<&str>,
        at: i64,
    ) -> Result<carto_catalog::firms::FirmsReport, SessionError> {
        let _offline = carto_data::http::NetworkDenied::enter();
        let snapshot = layer
            .map(|id| {
                self.layer_source(id).map_err(|_| {
                    invalid("/layer_id", "missing_target", "Choose a saved FIRMS layer.")
                })
            })
            .transpose()?
            .flatten();
        let delivery = if layer.is_some() {
            Some(
                snapshot
                    .as_ref()
                    .filter(|r| r.snapshot.dataset_id == dataset)
                    .and_then(|r| r.snapshot.firms.as_ref())
                    .ok_or_else(|| {
                        invalid(
                            "/layer_id",
                            "mismatch",
                            "Choose the layer for this exact FIRMS window.",
                        )
                    })?,
            )
        } else {
            None
        };
        #[cfg(feature = "mac-smoke")]
        let at = snapshot
            .as_ref()
            .map_or(at, |r| Self::firms_smoke_time(&r.snapshot, at));
        carto_catalog::firms::report(dataset, delivery, at)
            .map_err(|e| invalid("/dataset_id", "range", e))
    }

    /// Compare boundary editions and a proposed statistics key without any I/O.
    pub fn catalog_census_review(
        &self,
        request: carto_catalog::census::CensusRequest,
    ) -> Result<carto_catalog::census::CensusReview, SessionError> {
        let _offline = carto_data::http::NetworkDenied::enter();
        let review = carto_catalog::census::review(&request)
            .map_err(|error| invalid("/request", "incompatible", error.to_string()))?;
        if self.catalog().describe(&review.selected_id).is_none() {
            return Err(invalid(
                "/request",
                "missing_target",
                "Census edition unavailable in this catalog.",
            ));
        }
        Ok(review)
    }

    /// Inspect the frozen statewide source, or reparse the exact extract retained by an acquired layer.
    pub fn catalog_lookout_inventory(
        &self,
        layer_id: Option<&str>,
    ) -> Result<carto_catalog::lookout::LookoutInventory, SessionError> {
        if let Some(layer_id) = layer_id {
            let report = self
                .layer_source(layer_id)?
                .ok_or_else(|| SessionError::Other("This layer has no catalog source".into()))?;
            let snapshot = report.snapshot;
            if snapshot.dataset_id != carto_catalog::lookout::DATASET
                || snapshot.provider_id != "gnis"
            {
                return Err(SessionError::Other(
                    "This layer is not a GNIS Montana lookout candidate acquisition".into(),
                ));
            }
            return snapshot
                .lookout
                .ok_or_else(|| {
                    SessionError::Other("The retained GNIS source extract is missing".into())
                })?
                .inventory()
                .map_err(SessionError::Other);
        }
        carto_catalog::lookout::bundled_extract()
            .verified_inventory()
            .map_err(SessionError::Other)
    }

    /// Search the bundled catalog: hits that explain why they matched, with
    /// estimates for `request.area` when one is given. A map extent that is
    /// not one lon/lat rectangle gives every estimate unknown with the
    /// reason. Offline; commits nothing.
    pub fn catalog_search(
        &self,
        request: CatalogSearchRequest,
    ) -> Result<CatalogSearchPage, SessionError> {
        // CAT-01 (#835): a search reads the bundled descriptors only; with
        // networking denied on this thread, anything that tried to send
        // would fail instead of reaching a provider.
        let _offline = carto_data::http::NetworkDenied::enter();
        crate::catalog_service::check_firms_input("/text", &request.text)?;
        let max = carto_catalog::MAX_SEARCH_LIMIT;
        if !(1..=max).contains(&request.limit) {
            return Err(invalid(
                "/limit",
                "range",
                format!("limit must be between 1 and {max}"),
            ));
        }
        let frozen = request
            .area
            .clone()
            .map(|kind| self.freeze_area(kind))
            .transpose()?;
        let area = match &frozen {
            Some(Frozen::Area(area)) => Some(area),
            _ => None,
        };
        let mut page = self.catalog().search(&request, area).map_err(|reason| {
            let path = match reason {
                carto_catalog::SearchError::Cursor => "/cursor",
                carto_catalog::SearchError::Text => "/text",
                carto_catalog::SearchError::Filters(_) => "/filters",
            };
            invalid(path, "range", reason.to_string())
        })?;
        if let Some(Frozen::Unsupported { reason, .. }) = &frozen {
            let unknown = Estimates::unknown(&format!("area unsupported: {reason}"));
            for hit in &mut page.hits {
                hit.estimates = unknown.clone();
            }
        }
        Ok(page)
    }

    /// Offline edition and class review. Unknown product IDs are never echoed.
    pub fn catalog_land_cover(
        &self,
        id: &str,
        other: Option<&str>,
    ) -> Result<carto_catalog::land_cover::CoverReview, SessionError> {
        carto_catalog::land_cover::review(id, other)
            .map_err(|reason| invalid("/dataset_id", "missing_target", reason))
    }

    /// One bundled descriptor; `no catalog dataset <id>` for an unknown id.
    pub fn catalog_describe(&self, dataset_id: &str) -> Result<DatasetDescriptor, SessionError> {
        crate::catalog_service::check_firms_input("/dataset_id", dataset_id)?;
        self.catalog_for_dataset(dataset_id)
            .describe(dataset_id)
            .cloned()
            .ok_or_else(|| SessionError::Other(format!("no catalog dataset {dataset_id}")))
    }

    /// Resolve a bounded regional product offline. No path or URL is an argument.
    pub fn catalog_region(
        &self,
        terms: &str,
    ) -> Result<&'static carto_catalog::regional::RegionalSource, SessionError> {
        carto_catalog::regional::lookup(terms)
            .map_err(|reason| invalid("/terms", "missing_target", reason))
    }

    /// Inspect one verified aerial survey without resolving credentials.
    pub fn catalog_naip(
        &self,
        dataset_id: &str,
        rendered: bool,
        nir: bool,
    ) -> Result<carto_catalog::naip::NaipSurvey, SessionError> {
        use carto_catalog::naip::{self, NaipProduct};
        let product = if rendered {
            NaipProduct::RenderedRgb
        } else {
            NaipProduct::Analytic
        };
        naip::review(dataset_id, product, nir)
            .map_err(|reason| invalid("/dataset_id", "missing_target", reason))
    }

    /// The acquisition plan for `request`, its area frozen now. Licence,
    /// credential, coverage and area problems are blockers on the plan
    /// (`acquirable: false`), not errors: a map extent that is not one
    /// lon/lat rectangle is [`Blocker::AreaUnsupported`](crate::Blocker)
    /// with the remedy. An unknown dataset, an empty layer name or a view
    /// snapshot that is not one lon/lat rectangle (`/view_extent`, `range`)
    /// is refused. Offline; commits nothing.
    pub fn catalog_plan(&self, request: PlanRequest) -> Result<AcquisitionPlan, SessionError> {
        crate::catalog_service::check_firms_input("/dataset_id", &request.dataset_id)?;
        if let Some(name) = &request.layer_name {
            crate::catalog_service::check_firms_input("/layer_name", name)?;
        }
        if let CredentialRef::Profile { profile_id } = &request.credential
            && !carto_catalog::is_profile_id(profile_id)
        {
            return Err(invalid(
                "/credential",
                "format",
                "Choose a valid account in Catalog > Connections.",
            ));
        }
        if request
            .layer_name
            .as_deref()
            .is_some_and(|n| n.trim().is_empty())
        {
            return Err(invalid(
                "/layer_name",
                "range",
                "the layer name must not be empty",
            ));
        }
        let (area, unsupported) = match self.freeze_area(request.area.clone())? {
            Frozen::Area(area) => (area, None),
            Frozen::Unsupported { envelope, reason } => (envelope, Some(reason)),
        };
        let mut request = self.with_connected_profile(request);
        if request.dataset_id == carto_catalog::swiss::ID {
            crate::acquisition::swiss::offline_options(&mut request, &area)?;
        }
        // Explicit STAC scenes pin the identity the latest search reported
        // (#347): the job refuses an item that no longer matches it.
        if let Some(imagery) = request
            .service_options
            .as_mut()
            .and_then(|o| o.imagery.as_mut())
            && !imagery.scenes.is_empty()
            && imagery.selection.is_none()
        {
            imagery.selection = self.scene_selection(&request.dataset_id, &imagery.scenes, &area);
        }
        let plan = self
            .catalog_for_dataset(&request.dataset_id)
            .plan(&request, area)
            .map_err(|e| match e {
                CatalogError::UnknownDataset(id) => {
                    SessionError::Other(format!("no catalog dataset {id}"))
                }
                CatalogError::InvalidRequest(message) => SessionError::Other(message),
            })?;
        // A WMS/WMTS plan's style, CRS, dimensions and size (#348).
        let mut plan = self.refine_imagery_plan(&request, plan)?;
        if plan.provider_id == "naip" {
            crate::acquisition::naip::qualify(&mut plan);
        }
        self.review_water(&mut plan)?;
        self.check_scene_previews(&plan)?;
        if let Some(review) = &mut plan.opentopography {
            // Profile names are the only local evidence. Never retrieve a
            // key or infer entitlement from a name or a previous connection.
            review.profile_present = Some(
                self.connected_profile_for(carto_catalog::opentopography::PROVIDER)
                    .is_some(),
            );
        }
        if let Some(reason) = self.registry_blocker(&plan.dataset_id) {
            plan.acquirable = false;
            plan.blockers
                .push(carto_catalog::Blocker::ProviderUnavailable {
                    owner: reason.into(),
                });
        }
        // A corridor or polygon, drawn in the map CRS for the preview (#778).
        plan.area_outline = self.area_outline(&plan.area)?;
        Ok(match unsupported {
            Some(reason) => plan.with_area_unsupported(reason),
            None => plan,
        })
    }

    /// `bounds` (lon/lat) as a rectangle in the map CRS: the envelope of
    /// the bounds mapped into it (`layer_window`'s, padded by 1/32 per
    /// side, so the place sits just inside the frame), `None` when they reach beyond the map
    /// projection's valid region or are not a valid rectangle. What the app
    /// frames when it goes to a place (#56). An inspection: no network, no
    /// commit.
    pub fn map_extent_of_lonlat(
        &self,
        bounds: GeographicBounds,
    ) -> Result<Option<Bbox>, SessionError> {
        if !bounds.is_valid() {
            return Err(invalid("/bounds", "range", NOT_A_RECTANGLE));
        }
        self.lonlat_envelope(bounds, &self.crs())
    }

    /// `bounds` mapped into `crs` by `layer_window`, and kept only when the
    /// envelope lies inside what the projection can show
    /// (`Database::world_extent`), allowing for `layer_window`'s padding:
    /// Web Mercator maps a latitude near the pole to a finite but
    /// meaningless northing, which is not a place on the map.
    pub(crate) fn lonlat_envelope(
        &self,
        bounds: GeographicBounds,
        crs: &str,
    ) -> Result<Option<Bbox>, SessionError> {
        let Some(extent) = carto_data::window::layer_window(bounds.to_bbox(), crs, AREA_CRS) else {
            return Ok(None);
        };
        if crs == AREA_CRS {
            return Ok(Some(extent));
        }
        let Some(world) = self.with_area_db(|db| db.world_extent(crs))? else {
            return Ok(None);
        };
        let (pad_x, pad_y) = (extent.width() / 32.0, extent.height() / 32.0);
        let inside = extent.min_x >= world.min_x - pad_x
            && extent.max_x <= world.max_x + pad_x
            && extent.min_y >= world.min_y - pad_y
            && extent.max_y <= world.max_y + pad_y;
        Ok(inside.then_some(extent))
    }

    /// A place, frozen: its bounds exactly, read in the map CRS as their
    /// envelope there. Refused, never blocked: the caller passed it.
    fn freeze_place(
        &self,
        kind: AreaKind,
        name: &str,
        provider: &str,
        bounds: GeographicBounds,
    ) -> Result<Frozen, SessionError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_PLACE_NAME {
            return Err(invalid(
                "/area/name",
                "range",
                format!("the place name must be 1 to {MAX_PLACE_NAME} characters"),
            ));
        }
        if !PLACE_PROVIDERS.contains(&provider) {
            return Err(invalid(
                "/area/provider",
                "enum",
                format!(
                    "the place provider must be one of {}",
                    PLACE_PROVIDERS.join(", ")
                ),
            ));
        }
        if !bounds.is_valid() {
            return Err(invalid("/area/bounds", "range", NOT_A_RECTANGLE));
        }
        let crs = self.crs();
        let Some(extent) = self.lonlat_envelope(bounds, &crs)? else {
            return Err(invalid("/area/bounds", "range", OUTSIDE));
        };
        Area::freeze(kind, bounds, &crs, extent, self.revision())
            .map(Frozen::Area)
            .ok_or_else(|| invalid("/area/bounds", "range", NOT_A_RECTANGLE))
    }

    /// `request` with the connected profile for its dataset (#338): when it
    /// offers no credential and the dataset needs provider profile P, the
    /// profile the store lists for P (the one named P first). Only names
    /// are read: planning stays offline and never resolves a secret. An
    /// explicit profile is kept as given; with none connected the plan
    /// reports `required` and `CredentialMissing`, as before.
    fn with_connected_profile(&self, mut request: PlanRequest) -> PlanRequest {
        if request.credential != CredentialRef::None {
            return request;
        }
        let profile = self
            .catalog()
            .describe(&request.dataset_id)
            .and_then(crate::credentials::needed_profile)
            .and_then(|needed| self.connected_profile_for(needed));
        if let Some(profile_id) = profile {
            request.credential = CredentialRef::Profile { profile_id };
        }
        request
    }

    /// `kind` read in the map CRS now and frozen in lon/lat; see
    /// [`Frozen`]. A view snapshot that cannot be frozen is refused at
    /// `/view_extent` (`range`), with the remedy; the map extent, which the
    /// caller did not pass, becomes a blocked plan instead.
    pub(crate) fn freeze_area(&self, kind: AreaKind) -> Result<Frozen, SessionError> {
        let extent = match &kind {
            AreaKind::MapExtent => self.view_extent(),
            AreaKind::CurrentView { extent } => *extent,
            AreaKind::Place {
                name,
                provider,
                bounds,
            } => return self.freeze_place(kind.clone(), name, provider, *bounds),
            // #778: shaped and typed areas.
            AreaKind::RouteCorridor { .. }
            | AreaKind::SelectedPolygon { .. }
            | AreaKind::TypedBounds { .. } => return self.freeze_shape_area(kind),
        };
        let crs = self.crs();
        let freeze = |bounds: GeographicBounds| {
            Area::freeze(kind.clone(), bounds, &crs, extent, self.revision())
        };
        let mut footprint = lonlat_footprint(extent, &crs);
        if footprint == Footprint::Outside && self.view_holds_the_world(extent, &crs)? {
            footprint = Footprint::Bounds(WORLD);
        }
        let (envelope, reason) = match footprint {
            Footprint::Bounds(bounds) => match freeze(bounds) {
                Some(area) => return Ok(Frozen::Area(area)),
                None => (WORLD, OUTSIDE),
            },
            Footprint::CrossesAntimeridian { south, north } => (
                GeographicBounds {
                    west: -180.0,
                    south,
                    east: 180.0,
                    north,
                },
                CROSSES_ANTIMERIDIAN,
            ),
            Footprint::Outside => (WORLD, OUTSIDE),
        };
        if matches!(kind, AreaKind::CurrentView { .. }) {
            return Err(invalid("/view_extent", "range", reason));
        }
        let envelope = freeze(envelope)
            .or_else(|| freeze(WORLD))
            .expect("the world is a valid area");
        Ok(Frozen::Unsupported {
            envelope,
            reason: reason.to_string(),
        })
    }

    /// Whether `extent`, in `crs`, holds everything the map projection can
    /// show (`Database::world_extent`): such a view is the whole world,
    /// though its corners lie beyond the projection's outline (an Equal
    /// Earth world map). Asked only of a view that reaches beyond the
    /// outline.
    fn view_holds_the_world(&self, extent: Bbox, crs: &str) -> Result<bool, SessionError> {
        let Some(world) = self.with_area_db(|db| db.world_extent(crs))? else {
            return Ok(false);
        };
        let tolerance = world.width().max(world.height()) * 1e-6;
        Ok(extent.min_x <= world.min_x + tolerance
            && extent.min_y <= world.min_y + tolerance
            && extent.max_x >= world.max_x - tolerance
            && extent.max_y >= world.max_y - tolerance)
    }
}

/// What [`Session::freeze_area`] made of an area.
pub(crate) enum Frozen {
    /// Frozen: one lon/lat rectangle.
    Area(Area),
    /// Not one lon/lat rectangle in this slice: the plan carries
    /// `Blocker::AreaUnsupported` with `reason`, and `envelope` (every
    /// longitude, the latitudes known to hold the area) only so that the
    /// plan has an area at all; it is never acquired.
    Unsupported { envelope: Area, reason: String },
}

/// Every longitude and latitude.
const WORLD: GeographicBounds = GeographicBounds {
    west: -180.0,
    south: -90.0,
    east: 180.0,
    north: 90.0,
};

pub(crate) const OUTSIDE: &str = "the area reaches beyond the edge of the map projection, where its \
     coordinates have no place on the globe; zoom in so the view lies inside the map's \
     outline, or show the whole world";
const NOT_A_RECTANGLE: &str = "the place crosses the antimeridian or is not a lon/lat \
     rectangle; plan each side of 180° separately, as typed bounds";
/// The longest place name a plan records, in characters.
const MAX_PLACE_NAME: usize = 200;
const CROSSES_ANTIMERIDIAN: &str = "the area crosses the antimeridian (180°), which one \
     lon/lat rectangle cannot hold; plan each side of 180° separately";

/// A rectangle in the map CRS as lon/lat.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Footprint {
    /// One lon/lat rectangle; every longitude when a pole is inside or the
    /// edge runs around the globe.
    Bounds(GeographicBounds),
    /// The rectangle crosses ±180°; `south`/`north` are its latitudes.
    CrossesAntimeridian { south: f64, north: f64 },
    /// It reaches beyond the projection's valid region, or the CRS cannot
    /// be used.
    Outside,
}

/// Samples per side of the rectangle [`lonlat_footprint`] maps.
const EDGE_SAMPLES: usize = 64;

/// Longitudes within this of ±180° are on it, not across it.
const LON_EPSILON: f64 = 1e-6;

/// `rect` (in `crs`, the map CRS) in lon/lat, unpadded.
///
/// Validity is `carto_data::window::layer_window`'s: every sample of its
/// grid must map to the globe and back, else [`Footprint::Outside`]. The
/// bounds are those of the rectangle's edge, sampled [`EDGE_SAMPLES`] times
/// per side: where the projection is smooth a coordinate's extremes over a
/// rectangle lie on its edge, unless a pole is inside, which is tested
/// apart. So they are the rectangle the user saw, not `layer_window`'s
/// query envelope padded by 1/32 per side; between samples the true edge
/// may bow out by a small part of the sample spacing. The longitudes are
/// unwrapped along the edge, so an edge that passes ±180° is reported as
/// crossing the antimeridian rather than folded into every longitude.
fn lonlat_footprint(rect: Bbox, crs: &str) -> Footprint {
    let area_crs = carto_catalog::AREA_CRS;
    if !rect.is_valid() {
        return Footprint::Outside;
    }
    let every_longitude = |south: f64, north: f64| {
        Footprint::Bounds(GeographicBounds {
            west: -180.0,
            south: south.max(-90.0),
            east: 180.0,
            north: north.min(90.0),
        })
    };
    if crs == area_crs {
        // A map in lon/lat: the rectangle itself, latitudes clamped.
        let (south, north) = (rect.min_y.max(-90.0), rect.max_y.min(90.0));
        if rect.width() >= 360.0 {
            return every_longitude(south, north);
        }
        if rect.min_x < -180.0 || rect.max_x > 180.0 {
            return Footprint::CrossesAntimeridian { south, north };
        }
        return Footprint::Bounds(GeographicBounds {
            west: rect.min_x,
            south,
            east: rect.max_x,
            north,
        });
    }
    if carto_data::window::layer_window(rect, area_crs, crs).is_none() {
        return Footprint::Outside;
    }
    // The edge, counter-clockwise from the south-west corner.
    let n = EDGE_SAMPLES;
    let (dx, dy) = (rect.width() / n as f64, rect.height() / n as f64);
    let mut edge = Vec::with_capacity(4 * n + 1);
    edge.extend((0..n).map(|i| [rect.min_x + i as f64 * dx, rect.min_y]));
    edge.extend((0..n).map(|i| [rect.max_x, rect.min_y + i as f64 * dy]));
    edge.extend((0..n).map(|i| [rect.max_x - i as f64 * dx, rect.max_y]));
    edge.extend((0..n).map(|i| [rect.min_x, rect.max_y - i as f64 * dy]));
    edge.push([rect.min_x, rect.min_y]);
    let Some(lonlat) = carto_data::window::transform_points(&edge, crs, area_crs)
        .into_iter()
        .collect::<Option<Vec<[f64; 2]>>>()
    else {
        return Footprint::Outside;
    };
    let (mut south, mut north) = lonlat
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
    // A pole inside the rectangle: every longitude, up to the pole. Mapping
    // it fails where the projection cannot show it (Mercator).
    let poles = carto_data::window::transform_points(&[[0.0, 90.0], [0.0, -90.0]], area_crs, crs);
    let mut pole_inside = false;
    for (pole, lat) in poles.into_iter().zip([90.0, -90.0]) {
        if let Some([x, y]) = pole
            && (rect.min_x..=rect.max_x).contains(&x)
            && (rect.min_y..=rect.max_y).contains(&y)
        {
            pole_inside = true;
            (south, north) = (south.min(lat), north.max(lat));
        }
    }
    if pole_inside {
        return every_longitude(south, north);
    }
    // Unwrap the longitudes along the closed edge, each step the short way
    // round, so an edge that passes 180° runs on past it.
    let short = |d: f64| d - 360.0 * (d / 360.0).round();
    let mut lon = lonlat[0][0];
    let (mut west, mut east) = (lon, lon);
    for pair in lonlat.windows(2) {
        lon += short(pair[1][0] - pair[0][0]);
        (west, east) = (west.min(lon), east.max(lon));
    }
    if east - west >= 360.0 - LON_EPSILON {
        return every_longitude(south, north);
    }
    // Move the span so that it starts at or east of -180°.
    let shift = 360.0 * ((west + LON_EPSILON + 180.0) / 360.0).floor();
    let (west, east) = (west - shift, east - shift);
    if east > 180.0 + LON_EPSILON {
        return Footprint::CrossesAntimeridian { south, north };
    }
    Footprint::Bounds(GeographicBounds {
        west: west.max(-180.0),
        south,
        east: east.min(180.0),
        north,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blocker, Session};

    /// Web Mercator coordinates of a longitude and latitude, about
    /// `lon_0`.
    fn mercator(lon: f64, lat: f64, lon_0: f64) -> [f64; 2] {
        const R: f64 = 6_378_137.0;
        let y = (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0)
            .tan()
            .ln();
        [(lon - lon_0).to_radians() * R, y * R]
    }

    fn view(sw: [f64; 2], ne: [f64; 2]) -> Bbox {
        Bbox::new(sw[0], sw[1], ne[0], ne[1])
    }

    fn plan(s: &Session, id: &str, area: AreaKind) -> Result<AcquisitionPlan, SessionError> {
        s.catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: id.into(),
            area,
            clip: true,
            layer_name: None,
            credential: Default::default(),
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
    }

    fn range_at_view_extent(result: Result<AcquisitionPlan, SessionError>) -> String {
        match result {
            Err(SessionError::Validation(problems)) => {
                assert_eq!(problems[0].path, "/view_extent");
                assert_eq!(problems[0].code, "range");
                problems[0].message.clone()
            }
            other => panic!("expected a /view_extent range error: {other:?}"),
        }
    }

    #[test]
    fn opentopography_never_resolves_personal_or_expired_keys_or_starts_a_job() {
        use crate::{ConnectionProfile, CredentialError, CredentialStore, Secret};
        use carto_catalog::opentopography::{DATASET, PROVIDER};
        struct Expired;
        impl CredentialStore for Expired {
            fn profiles(&self) -> Vec<ConnectionProfile> {
                vec![ConnectionProfile {
                    profile_id: "private-expired".into(),
                    provider_profile: PROVIDER.into(),
                }]
            }
            fn resolve(&self, _: &str) -> Result<Secret, CredentialError> {
                panic!("unexpected key lookup")
            }
            fn resolve_for(
                &self,
                _: &ConnectionProfile,
                _: &str,
            ) -> Result<Secret, CredentialError> {
                panic!("unexpected credential dispatch")
            }
        }
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Eligibility");
        let area = AreaKind::TypedBounds {
            bounds: carto_catalog::GeographicBounds {
                west: -105.27,
                south: 40.,
                east: -105.26,
                north: 40.01,
            },
        };
        let before = s.revision();
        let initial = plan(&s, DATASET, area.clone()).unwrap();
        assert_eq!(initial.opentopography.unwrap().profile_present, Some(false));
        s.set_credential_store(Some(std::sync::Arc::new(Expired)));
        let mut p = plan(&s, DATASET, area).unwrap();
        let review = p.opentopography.as_ref().unwrap();
        assert_eq!(review.profile_present, Some(true));
        assert_eq!(review.within_limit, Some(true));
        assert!(!p.acquirable && !review.eligible);
        assert!(
            !serde_json::to_string(&p)
                .unwrap()
                .contains("private-expired")
        );
        assert!(
            s.run_acquisition(p.clone(), Default::default(), Default::default())
                .is_err()
        );
        p.blockers.clear();
        p.acquirable = true;
        p.opentopography.as_mut().unwrap().eligible = true;
        assert!(
            s.run_acquisition(p, Default::default(), Default::default())
                .is_err()
        );
        assert_eq!(s.revision(), before);
        assert!(s.job_list().is_empty() && s.list_layers().is_empty());
    }

    /// The frozen area is the rectangle the user saw, not a padded query
    /// envelope: Web Mercator 7..8° E, 46..47° N comes back to within the
    /// sampling, on a projected map as on a geographic one.
    #[test]
    fn a_frozen_area_is_the_view_unpadded() {
        let s = Session::new("Catalog");
        let extent = view(mercator(7.0, 46.0, 0.0), mercator(8.0, 47.0, 0.0));
        let a = plan(&s, "overture.places", AreaKind::CurrentView { extent })
            .unwrap()
            .area
            .bounds;
        for (got, want) in [
            (a.west, 7.0),
            (a.south, 46.0),
            (a.east, 8.0),
            (a.north, 47.0),
        ] {
            assert!((got - want).abs() < 1e-6, "{a:?}");
        }
        let mut s = Session::new("Catalog");
        s.set_crs("EPSG:4326").unwrap();
        let extent = Bbox::new(7.0, 46.0, 8.0, 47.0);
        let a = plan(&s, "overture.places", AreaKind::CurrentView { extent })
            .unwrap()
            .area
            .bounds;
        assert_eq!(a, GeographicBounds::from_bbox(extent));
    }

    /// The CI smoke project: Natural Earth 110m in Equal Earth, its view the
    /// data padded by 5 %, whose corners lie beyond the projection's
    /// outline. Its map extent is the whole world, so a world plan and
    /// map-extent estimates work.
    #[test]
    fn an_equal_earth_world_map_plans_the_whole_world() {
        let mut s = Session::new("World");
        s.set_crs("EPSG:8857").unwrap();
        let world = world_extent("EPSG:8857");
        s.set_view_extent(world.padded(0.05)).unwrap();
        assert_eq!(
            carto_data::window::layer_window(s.view_extent(), "EPSG:4326", "EPSG:8857"),
            None,
            "the corners lie beyond the outline"
        );
        let p = plan(
            &s,
            "natural-earth.ne_110m_admin_0_countries",
            AreaKind::MapExtent,
        )
        .unwrap();
        assert!(p.acquirable, "{:?}", p.blockers);
        assert_eq!(p.area.bounds, WORLD);
        assert_eq!(p.area.source_crs, "EPSG:8857");
        assert_eq!(p.estimates.features.value, Some(177));
        let page = s
            .catalog_search(CatalogSearchRequest {
                filters: Default::default(),
                cursor: None,
                text: "countries".into(),
                area: Some(AreaKind::MapExtent),
                limit: 20,
                offset: 0,
            })
            .unwrap();
        assert!(
            page.hits
                .iter()
                .any(|h| h.estimates.features.value == Some(177))
        );
        // A view snapshot reaching beyond the outline but not holding the
        // world is refused with the remedy; as the map extent, it gives a
        // blocked plan and unknown estimates instead.
        let edge = Bbox::new(
            world.max_x * 0.9,
            world.max_y * 0.9,
            world.max_x * 1.2,
            world.max_y * 1.2,
        );
        let message = range_at_view_extent(plan(
            &s,
            "overture.places",
            AreaKind::CurrentView { extent: edge },
        ));
        assert!(message.contains("zoom in"), "{message}");
        s.set_view_extent(edge).unwrap();
        let request = carto_catalog::ProposalRequest {
            text: "Get places here".into(),
            filters: carto_catalog::SearchFilters {
                intersects_area: true,
                ..Default::default()
            },
            area: AreaKind::MapExtent,
            dataset_ids: vec![],
        };
        let Err(SessionError::Validation(errors)) = s.catalog_propose(request) else {
            panic!("a placeholder envelope cannot prove footprint overlap");
        };
        assert_eq!(errors[0].path, "/filters");
        let p = plan(&s, "overture.places", AreaKind::MapExtent).unwrap();
        assert!(!p.acquirable);
        assert!(p.is_consistent());
        assert!(matches!(
            &p.blockers[..],
            [Blocker::AreaUnsupported { reason }] if reason.contains("edge of the map projection")
        ));
        assert!(p.estimates.features.value.is_none());
        let page = s
            .catalog_search(CatalogSearchRequest {
                filters: Default::default(),
                cursor: None,
                text: "countries".into(),
                area: Some(AreaKind::MapExtent),
                limit: 20,
                offset: 0,
            })
            .unwrap();
        assert!(page.hits.iter().all(|h| {
            h.estimates
                .features
                .reason
                .as_deref()
                .is_some_and(|r| r.starts_with("area unsupported: "))
        }));
    }

    /// A Pacific-centred Mercator (EPSG:3832, lon_0 150°) view from 170° E
    /// to 170° W crosses the antimeridian: refused as a view snapshot,
    /// blocked as the map extent, never widened to every longitude. One on
    /// either side of 180° is its own rectangle.
    #[test]
    fn an_area_across_the_antimeridian_is_unsupported() {
        let mut s = Session::new("Pacific");
        s.set_crs("EPSG:3832").unwrap();
        let fiji = view(mercator(170.0, -25.0, 150.0), mercator(190.0, -10.0, 150.0));
        let message = range_at_view_extent(plan(
            &s,
            "overture.places",
            AreaKind::CurrentView { extent: fiji },
        ));
        assert!(message.contains("antimeridian"), "{message}");
        s.set_view_extent(fiji).unwrap();
        let p = plan(&s, "copernicus.glo-30", AreaKind::MapExtent).unwrap();
        assert!(!p.acquirable);
        assert!(matches!(
            &p.blockers[..],
            [Blocker::AreaUnsupported { reason }] if reason.contains("plan each side of 180°")
        ));
        // Every longitude stands in, at the view's latitudes (EPSG:3832 is
        // on the ellipsoid; the helper is spherical).
        let b = p.area.bounds;
        assert_eq!((b.west, b.east), (-180.0, 180.0));
        assert!(
            (b.south + 25.0).abs() < 0.3 && (b.north + 10.0).abs() < 0.3,
            "{b:?}"
        );
        assert!(p.estimates.requests.value.is_none());
        for (west, east) in [(160.0, 179.0), (181.0, 200.0)] {
            let side = view(mercator(west, -25.0, 150.0), mercator(east, -10.0, 150.0));
            let b = plan(
                &s,
                "overture.places",
                AreaKind::CurrentView { extent: side },
            )
            .unwrap()
            .area
            .bounds;
            let unwrap = |lon: f64| if lon < 0.0 { lon + 360.0 } else { lon };
            assert!((unwrap(b.west) - west).abs() < 1e-6, "{b:?}");
            assert!((unwrap(b.east) - east).abs() < 1e-6, "{b:?}");
        }
        // A geographic map: a rectangle past 180° crosses it too.
        let mut s = Session::new("Lon/lat");
        s.set_crs("EPSG:4326").unwrap();
        range_at_view_extent(plan(
            &s,
            "overture.places",
            AreaKind::CurrentView {
                extent: Bbox::new(170.0, -25.0, 190.0, -10.0),
            },
        ));
    }

    /// A polar view holds a pole: every longitude, up to the pole.
    #[test]
    fn a_pole_in_view_takes_every_longitude() {
        let mut s = Session::new("Arctic");
        s.set_crs("EPSG:3413").unwrap();
        let polar = Bbox::new(-2.9e6, -3.1e6, 3.3e6, 2.7e6);
        let b = plan(
            &s,
            "overture.places",
            AreaKind::CurrentView { extent: polar },
        )
        .unwrap()
        .area
        .bounds;
        assert_eq!((b.west, b.east, b.north), (-180.0, 180.0, 90.0), "{b:?}");
        assert!(b.south > 40.0 && b.south < 70.0, "{b:?}");
    }

    fn jackson(name: &str, provider: &str, bounds: GeographicBounds) -> AreaKind {
        AreaKind::Place {
            name: name.into(),
            provider: provider.into(),
            bounds,
        }
    }

    const JACKSON_WY: GeographicBounds = GeographicBounds {
        west: -110.80,
        south: 43.45,
        east: -110.72,
        north: 43.51,
    };

    /// Isolate DuckDB's extension directory without changing HOME for
    /// other tests. INSTALL would create .duckdb even if its request failed.
    #[test]
    fn catalog_planning_never_installs_spatial() {
        const CHILD: &str = "CARTO_CATALOG_FRESH_HOME";
        let thread = std::thread::current();
        let name = thread.name().unwrap();
        if std::env::var(CHILD).as_deref() != Ok(name) {
            let home = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name])
                .env(CHILD, name)
                .env("HOME", home.path())
                .env("CARTO_CONFIG_DIR", home.path())
                .env("PROJ_NETWORK", "OFF")
                .env("http_proxy", "http://127.0.0.1:1")
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(!home.path().join(".duckdb").exists());
            return;
        }

        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Offline Catalog");
        let missing = |s: &Session, area| {
            let error = plan(s, "overture.places", area).unwrap_err().to_string();
            assert!(error.contains("DuckDB spatial extension"), "{error}");
            assert!(!error.contains(".duckdb") && error.len() < 160, "{error}");
        };
        let place = jackson("Jackson", "gnis", JACKSON_WY);
        missing(&s, place.clone());
        missing(&s, AreaKind::TypedBounds { bounds: JACKSON_WY });
        missing(
            &s,
            AreaKind::RouteCorridor {
                line: vec![[-110.75, 43.4], [-110.70, 43.5]],
                distance_m: 500.0,
                feature: None,
            },
        );
        // Set up the view directly so changing CRS does not open a database.
        s.project.crs = carto_core::Crs::Epsg { code: 8857 };
        s.project.view.extent = Bbox::new(-20e6, -11e6, 20e6, 11e6);
        missing(&s, AreaKind::MapExtent);

        // An unprojected place needs no spatial extension.
        s.project.crs = carto_core::Crs::WGS84;
        let p = plan(&s, "overture.places", place).unwrap();
        assert_eq!(p.area.bounds, JACKSON_WY);
    }

    fn refused_at(result: Result<AcquisitionPlan, SessionError>) -> (String, String) {
        match result {
            Err(SessionError::Validation(problems)) => {
                (problems[0].path.clone(), problems[0].code.clone())
            }
            other => panic!("expected a validation error: {other:?}"),
        }
    }

    /// A place keeps its lon/lat bounds exactly, is read in the map CRS as
    /// its envelope there, and is frozen at the current revision without
    /// moving it (#56).
    #[test]
    fn a_place_is_frozen_with_its_bounds() {
        let mut s = Session::new("Teton");
        s.set_crs("EPSG:3857").unwrap();
        let revision = s.revision();
        let p = plan(
            &s,
            "overture.places",
            jackson("Jackson, WY", "apple_maps", JACKSON_WY),
        )
        .unwrap();
        assert_eq!(s.revision(), revision, "planning commits nothing");
        assert!(p.is_consistent());
        assert_eq!(p.area.bounds, JACKSON_WY);
        assert_eq!(p.area.crs, "EPSG:4326");
        assert_eq!(p.area.axis_order, "lon_lat");
        assert_eq!(p.area.source_crs, "EPSG:3857");
        assert_eq!(p.area.frozen_at_revision, revision);
        assert!(
            !p.blockers
                .iter()
                .any(|b| matches!(b, Blocker::AreaUnsupported { .. }))
        );
        let sw = mercator(-110.80, 43.45, 0.0);
        let ne = mercator(-110.72, 43.51, 0.0);
        let e = p.area.source_extent;
        assert!(e.min_x <= sw[0] && e.max_x >= ne[0], "{e:?}");
        assert!(e.min_y <= sw[1] + 1.0 && e.max_y >= ne[1] - 1.0, "{e:?}");
        assert_eq!(
            s.map_extent_of_lonlat(JACKSON_WY).unwrap(),
            Some(e),
            "the same envelope the app frames"
        );
        let json = serde_json::to_value(&p.area.kind).unwrap();
        assert_eq!(json["kind"], "place");
        assert_eq!(json["name"], "Jackson, WY");
        // Another name, another plan.
        let ms = plan(
            &s,
            "overture.places",
            jackson("Jackson, MS", "apple_maps", JACKSON_WY),
        )
        .unwrap();
        assert_ne!(ms.plan_id, p.plan_id);
        // A place on a lon/lat map: the source extent is the bounds.
        let mut geo = Session::new("Lon/lat");
        geo.set_crs("EPSG:4326").unwrap();
        let p = plan(
            &geo,
            "overture.places",
            jackson("Jackson", "manual", JACKSON_WY),
        )
        .unwrap();
        assert_eq!(p.area.source_extent, JACKSON_WY.to_bbox());
    }

    /// Names, providers and bounds that cannot be a place are refused at
    /// their path; a place is never a blocked plan.
    #[test]
    fn a_bad_place_is_refused() {
        let mut s = Session::new("Teton");
        s.set_crs("EPSG:3857").unwrap();
        let try_plan = |kind| refused_at(plan(&s, "overture.places", kind));
        for name in ["", "   ", &"x".repeat(201)] {
            assert_eq!(
                try_plan(jackson(name, "apple_maps", JACKSON_WY)),
                ("/area/name".to_string(), "range".to_string())
            );
        }
        assert!(
            plan(
                &s,
                "overture.places",
                jackson(&"x".repeat(200), "manual", JACKSON_WY)
            )
            .is_ok()
        );
        assert_eq!(
            try_plan(jackson("Jackson", "nominatim", JACKSON_WY)),
            ("/area/provider".to_string(), "enum".to_string())
        );
        let inverted = GeographicBounds {
            west: -110.72,
            east: -110.80,
            ..JACKSON_WY
        };
        let antimeridian = GeographicBounds {
            west: 179.0,
            south: -18.0,
            east: -179.0,
            north: -16.0,
        };
        // Web Mercator cannot show the pole.
        let polar = GeographicBounds {
            west: -10.0,
            south: 80.0,
            east: 10.0,
            north: 90.0,
        };
        for bounds in [inverted, antimeridian, polar] {
            assert_eq!(
                try_plan(jackson("Somewhere", "manual", bounds)),
                ("/area/bounds".to_string(), "range".to_string()),
                "{bounds:?}"
            );
        }
        assert!(matches!(
            s.map_extent_of_lonlat(inverted),
            Err(SessionError::Validation(_))
        ));
        assert_eq!(s.map_extent_of_lonlat(polar).unwrap(), None);
    }

    fn world_extent(crs: &str) -> Bbox {
        carto_data::Database::open_in_memory()
            .unwrap()
            .world_extent(crs)
            .unwrap()
            .unwrap()
    }
}
