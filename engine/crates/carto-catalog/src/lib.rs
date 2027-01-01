//! Dataset descriptors, acquisition plans, source snapshots and the
//! provider contract of M4's data catalog (#51, ADR 0014).
//!
//! The fixed decisions, recorded in ADR 0014:
//!
//! - Descriptors ship with the app as an embedded JSON file
//!   (`assets/descriptors.json`) with a `cached_on` date, refreshed on
//!   release. Search, describe and plan work entirely offline (CAT-01); this
//!   crate has no network client in its dependency tree.
//! - A licence of `check` makes a plan `acquirable: false` with a
//!   [`Blocker::LicenceToCheck`]; `varies` requires per-item evidence
//!   ([`Blocker::LicenceVaries`]) (CAT-03A).
//! - The area is frozen at plan time as lon/lat bounds with explicit
//!   `crs: "EPSG:4326"` and `axis_order: "lon_lat"`, the map CRS and extent
//!   it was read from and the document revision it was read at (CAT-02A).
//! - Requested and delivered detail and area are distinct fields; a plan
//!   fills only the requested ones, a [`SourceSnapshot`] the delivered ones.
//! - An estimate is `{value: null, reason}` when not known and is never
//!   derived from a fixture number.
//! - Credentials are opaque profile references
//!   ([`CredentialRef::Profile`]), never a URL or a secret.
//! - No document transaction spans network work. Making a plan commits
//!   nothing: plans are inspections. One Undo step per add is #336's
//!   contract, and [`Stage::as_str`] names are what its job reports.

pub mod acs;
mod area;
pub mod boundary;
mod catalog;
pub mod census;
mod compare;
mod connection;
mod copernicus;
mod descriptor;
pub mod directory;
pub mod firms;
pub mod gebco;
pub mod hydrosheds;
pub mod land_cover;
pub mod lookout;
pub mod naip;
pub mod natural_earth;
mod ogc_imagery;
pub mod opentopography;
pub mod osm;
pub mod outdoors;
mod overture;
pub mod places;
mod plan;
mod proposal;
mod provider;
mod recipe;
pub mod regional;
pub mod registry;
pub mod replay;
mod rights;
pub use rights::{EditionRights, PublicationReview, UseDecision};
mod s1m;
mod search;
mod service;
mod snapshot;
mod stac;
pub mod swiss;
mod terrain_options;
mod transfer;
mod usgs;
mod usgs_project;
pub mod water;
mod xyz;

use schemars::JsonSchema;

pub use area::{
    AREA_AXIS_ORDER, AREA_CRS, Area, AreaFootprint, AreaKind, FeatureBinding, GeographicBounds,
    PLACE_PROVIDERS,
};
pub use catalog::{
    BUNDLED_DESCRIPTORS, Catalog, DEFAULT_SEARCH_LIMIT, DescriptorBundle, MAX_SEARCH_LIMIT,
    MatchReason, SearchHit, SearchPage, SearchRequest,
};
// Compare up to three sources (#779).
pub use compare::{
    COMPARE_MAX, COMPARE_MIN, CompareRequest, Comparison, ComparisonEntry,
    OBSERVED_COLLECTION_EXTENT, OBSERVED_NOT_IN_DESCRIPTOR, comparison_entry,
};
pub use connection::{
    CatalogConnections, ConnectionCost, ConnectionProfile, ConnectionScope, ConnectionUse,
    is_profile_id,
};
pub use copernicus::{
    COPERNICUS_GLO30_BASE, COPERNICUS_GLO90_BASE, COPERNICUS_INDEX_RELEASE, COPERNICUS_MAX_TILES,
    COPERNICUS_PROVIDER_ID, COPERNICUS_TILE_INDEX, CopernicusProduct, CopernicusTileIndex,
    TileCell, copernicus_rebased, copernicus_rebased_with_index, copernicus_tile_base,
    copernicus_tile_name, copernicus_tile_url,
};
pub use descriptor::{
    Column, Coverage, CredentialNeed, DATASET_ID_PATTERN, DatasetDescriptor, ElevationFacts,
    FeatureKey, Geometry, Licence, LicenceStatus, NetworkDisclosure, PartIndexSummary, Release,
    Surface,
};
pub use natural_earth::{
    NATURAL_EARTH_PROVIDER_ID, NATURAL_EARTH_RAW_BASE, NATURAL_EARTH_REV, natural_earth_rebased,
};
pub use overture::{
    BUNDLED_OVERTURE_PARTS, OVERTURE_HTTPS_BASE, OVERTURE_PROVIDER_ID, OVERTURE_RELEASE,
    OvertureOptions, OvertureReleaseReview, OvertureSubset, RETIRED_OVERTURE_RELEASE,
    overture_bundled_parts, overture_fixture_key, overture_fixture_parts, overture_part_url,
    overture_rebased,
};
pub use plan::{
    AcquisitionPlan, AreaOutline, AreaRule, Blocker, CredentialRef, DOWNLOAD_CHUNK_BYTES, Estimate,
    Estimates, PlanRequest, RESULT_CLIPPED_WORKING_COPY, SCENES_NOT_CHOSEN, Stage,
    UNTIL_SCENES_CHOSEN, plan_id, plan_id_full, plan_id_with, plan_id_with_extras,
};
pub use search::{CoverageMatch, ListingStatus, SearchError, SearchFilters, SearchRole};
// The assistant's catalog plan proposal (#362, CAT-07).
pub use proposal::{
    CatalogProposal, PROPOSAL_MAX_CANDIDATES, PROPOSAL_MAX_TEXT, PROPOSAL_MAX_WORDS,
    PROPOSAL_STOP_WORDS, ProposalCandidate, ProposalRequest, choose_candidates, proposal_id,
    proposal_words, uncovered_words, unmatched_words, unsearched_words, wants_editable_features,
};
pub use provider::{BundledProvider, NO_AREA, Provider};
pub use recipe::{
    BUNDLED_RECIPES, BasemapRecipe, FIXTURE_RECIPE_ID, MissingRole, RECIPE_BUNDLE_SCHEMA_VERSION,
    RecipeBundle, RecipeChoice, RecipePlan, RecipePlanRole, RecipeRole, RecipeSummary,
    ReusableLayer, TETONS_RECIPE_ID, fixture_recipe, recipe_plan_id,
};
pub use snapshot::{
    AssetItem, CUT_TO_AREA, Completeness, KEPT_INTERSECTING_AREA, PinnedCopy, ResolvedAsset,
    SourceSnapshot,
};
pub use terrain_options::*;
pub use transfer::*;
pub use xyz::*;
// USGS 3DEP through The National Map (#354).
pub use s1m::*;
pub use usgs::*;
pub use usgs_project::*;
// WFS 2.0.0 and OGC API Features service descriptors (#349).
pub use service::*;
// STAC collections and the imagery a plan asks of them (#347).
pub use stac::*;
// WMS and WMTS map imagery (#348).
pub use ogc_imagery::*;
// A provider of the loopback fixture pack, for running #336's job in tests.
mod fixture;
pub mod library;
pub use fixture::{
    FIXTURE_ASSET_BYTES, FIXTURE_ASSET_PATH, FIXTURE_ASSET_SHA256, FIXTURE_DATASET_ID,
    FIXTURE_FEATURE_COUNT, FIXTURE_KEYED_ASSET_PATH, FIXTURE_KEYED_DATASET_ID, FIXTURE_PROVIDER_ID,
    FIXTURE_PROVIDER_PROFILE, FixtureProvider,
};

/// The version of `assets/descriptors.json`'s shape.
pub const BUNDLE_SCHEMA_VERSION: u32 = 1;

/// What the catalog refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error("no catalog dataset {0}")]
    UnknownDataset(String),
    #[error("{0}")]
    InvalidRequest(String),
}

/// Whether `id` matches [`DATASET_ID_PATTERN`]
/// (`^[a-z0-9-]+\.[a-z0-9_-]+$`), checked without a regex engine.
pub fn is_dataset_id(id: &str) -> bool {
    let Some((provider, product)) = id.split_once('.') else {
        return false;
    };
    let ok = |s: &str, underscore: bool| {
        !s.is_empty()
            && s.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || (underscore && c == '_')
            })
    };
    ok(provider, false) && ok(product, true)
}

/// The definitions of `schemas/catalog.schema.json`.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct CatalogSchemas {
    bundle: DescriptorBundle,
    registry_record: registry::Record,
    registry_review: registry::Review,
    descriptor: DatasetDescriptor,
    natural_earth_request: natural_earth::NaturalEarthRequest,
    natural_earth_comparison: natural_earth::NaturalEarthComparison,
    area: Area,
    area_kind: AreaKind,
    plan_request: PlanRequest,
    plan: AcquisitionPlan,
    transfer_status: TransferStatus,
    gebco_evidence: gebco::GebcoEvidence,
    snapshot: SourceSnapshot,
    firms_report: firms::FirmsReport,
    lookout_inventory: lookout::LookoutInventory,
    osm_request: osm::OsmRequest,
    osm_review: osm::OsmReview,
    acs_request: acs::AcsRequest,
    acs_status: acs::AcsStatus,
    census_request: census::CensusRequest,
    census_review: census::CensusReview,
    search_request: SearchRequest,
    search_page: SearchPage,
    place_extract: places::PlaceExtract,
    place_query: places::PlaceQuery,
    place_page: places::PlacePage,
    place_candidates: places::PlaceCandidates,
    estimates: Estimates,
    stage: Stage,
    blocker: Blocker,
    credential: CredentialRef,
    licence: Licence,
    connections: CatalogConnections,
    xyz: XyzTiles,
    recipe_bundle: RecipeBundle,
    recipe: BasemapRecipe,
    recipe_summary: RecipeSummary,
    recipe_plan: RecipePlan,
    arcgis_item_request: ArcgisItemRequest,
    arcgis_access: ArcgisAccess,
    outdoor_comparison: outdoors::OutdoorComparison,
    service_description: ServiceDescription,
    service_inspection: ServiceInspection,
    directory_query: directory::DirectoryQuery,
    directory_page: directory::DirectoryPage,
    regional_source: regional::RegionalSource,
    stac_collection: StacCollection,
    service_options: ServiceOptions,
    scene_search: SceneSearch,
    cover_review: land_cover::CoverReview,
    scene_evidence_page: SceneEvidencePage,
    naip_survey: naip::NaipSurvey,
    scene_read_request: SceneReadRequest,
    scene_read_result: SceneReadResult,
    scene_search_request: SceneSearchRequest,
    imagery_delivered: ImageryDelivered,
    elevation_product_search: ElevationProductSearch,
    ogc_imagery_request: OgcImageryRequest,
    feature_binding: FeatureBinding,
    area_footprint: AreaFootprint,
    area_rule: AreaRule,
    area_outline: AreaOutline,
    terrain_options_request: TerrainOptionsRequest,
    terrain_options: TerrainOptions,
    compare_request: CompareRequest,
    comparison: Comparison,
    library_page: library::LibraryPage,
    library_edit: library::LibraryEdit,
    proposal_request: ProposalRequest,
    proposal: CatalogProposal,
}

/// `schemas/catalog.schema.json`: the draft 2020-12 JSON Schema whose
/// `$defs` hold the catalog's types (`DatasetDescriptor`, `Area`,
/// `AreaKind`, `PlanRequest`, `AcquisitionPlan`, `SourceSnapshot`,
/// `SearchRequest`, `SearchPage`, `Estimates`, `Stage`, `Blocker`,
/// `CredentialRef`, `Licence`, `CatalogConnections` (#338), the basemap
/// recipe types `RecipeBundle`, `BasemapRecipe`, `RecipeSummary` and
/// `RecipePlan` (#361) and their parts). The capability rows'
/// results refer into it; Swift (#52) decodes against it.
pub fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<CatalogSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests;
