//! The assistant's catalog plan proposal (#362, CAT-07): one inspection
//! that searches the bundled descriptors with a request's words, describes
//! the datasets that cover them and plans each for one area frozen at this
//! revision. It sends nothing, starts no job and commits nothing, so the
//! policy allows it without approval and it needs no network: Add stays
//! `catalog.acquisition.run`, which the user starts in the catalog. The id
//! ends in `get` because `propose` is not one of ADR 0012's verbs.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[Capability {
    id: "catalog.proposal.get",
    version: 1,
    domain: Domain::Catalog,
    kind: Kind::Inspect,
    summary: "Propose catalog data for a request such as \"Get trails and huts for this valley\", offline: the request's content words (and those no bundled dataset matched, those no proposed dataset covers, and those past the eight-word cap), up to three datasets that between them match the most words, each with what it is, why it matched, its licence, attribution, credential by reference, destination, estimates (unknown with a reason) and blockers, all planned for one area frozen at this revision, and the exact plan request each was planned with (catalog.acquisition.preview gives the same plan id). An editable request excludes rasters and reports pending completeness for features. Sends nothing, starts no job and commits nothing: the user reviews the proposal in the catalog and starts Add there.",
    arguments: &[
        arg(
            "text",
            ValueType::String,
            Unit::None,
            "The user's request, verbatim, 1 to 500 characters. For building outlines in a district, use selected_polygon with the single current host feature.",
        ),
        arg(
            "area",
            ValueType::Enum {
                values: super::catalog::PLAN_AREA_VALUES,
            },
            Unit::None,
            "map_extent: the document's view extent (\"this valley\", \"this map\"); current_view: a snapshot of view_extent; typed_bounds: bounds (lon/lat); route_corridor: the buffer of line or of a line feature by distance_m; selected_polygon: a polygon feature, bound to its layer's revision. Every dataset is planned for this one area, keeping intersecting features whole.",
        ),
        opt(
            "view_extent",
            ValueType::Json {
                schema: "project.schema.json#/$defs/Bbox",
            },
            Unit::MapUnits,
            "The current view's extent in map CRS units, as the app's host context reports it: required when area is current_view, refused otherwise.",
        ),
        super::catalog::SEARCH_FILTERS,
        super::catalog::AREA_BOUNDS,
        super::catalog::AREA_LINE,
        super::catalog::AREA_DISTANCE_M,
        super::catalog::AREA_FEATURE,
        opt(
            "dataset_ids",
            ValueType::Array {
                of: &ValueType::String,
            },
            Unit::None,
            "Up to 3 distinct <provider>.<product> ids to plan instead of the ones the words match, as catalog.dataset.query reports them.",
        ),
    ],
    result: ValueType::Json {
        schema: "catalog.schema.json#/$defs/CatalogProposal",
    },
    availability: Availability::Implemented,
    effect: Effect::Inspect,
    prerequisites: &[],
    cancellable: false,
    undoable: false,
    owner: "#362",
    tests: &[
        "hydrosheds_proposal_is_offline_bounded_and_reports_unknown_links",
        "hydrosheds_ffi_replans_and_refuses_uncovered_archives",
        "hydrosheds_cli_proposal_preserves_credit_and_regional_refusal",
        "catalog_proposal_get_matches_session",
        "gbopen_commercial_and_restricted_goals_are_offline_and_redacted",
        "opentopography_proposal_discloses_blockers_without_substitution",
        "map_service_get_editable_trails_excludes_raster_even_by_id",
        "catalog_proposal_get_reviews_retired_buildings_without_a_download",
        "catalog_proposal_get_is_an_allowed_offline_inspection",
        "trails_and_huts_proposal_plans_places_and_transportation_and_sends_nothing",
        "each_candidate_replans_to_its_plan_id",
        "proposal_refuses_bad_text_ids_and_areas_and_keeps_blockers",
        "proposal_words_drop_stop_words_and_keep_the_rest_in_order",
        "candidates_cover_the_words_without_repeating_one",
        "words_the_chosen_candidates_do_not_cover_are_reported",
        "words_past_the_caps_are_reported_not_dropped",
        "catalog_ffi_propose_round_trips_and_replans",
        "catalog_cli_propose_equals_the_session_and_its_plans",
    ],
    bindings: Bindings {
        session: &["Session.catalog_propose"],
        ffi: &["Engine.catalog_propose"],
        cli: &["catalog propose"],
        native: &["CatalogPlanProposal", "CatalogProposalCard"],
    },
}];
