//! Find elevation products for an area (#354): search The National Map for
//! the USGS 3DEP files that cover the area, choose the newest publication
//! of each 1° cell, and keep that selection as the dataset's release in
//! this session's catalog, so `catalog.acquisition.preview` plans exactly
//! those files and `catalog.acquisition.run` adds them as one Undo step.
//!
//! Searching contacts tnmaccess.nationalmap.gov, so the row has the
//! `network` prerequisite and the policy asks first (`policy.download`).
//! It is an inspection of the provider: nothing reaches the document and
//! nothing becomes undoable. Refreshing a pinned map is not this row's: a
//! newer product is added as a new layer and replaces an older DEM through
//! `terrain.source.set` with `from_layer_id`.

use super::prelude::*;

const AREA_VALUES: &[&str] = &["map_extent", "current_view"];

const ACCEPT_VALUES: &[&str] = &["metadata_missing", "vertical_reference_outside_conus"];

const VIEW_EXTENT: Parameter = opt(
    "view_extent",
    ValueType::Json {
        schema: "project.schema.json#/$defs/Bbox",
    },
    Unit::MapUnits,
    "The current view's extent in map CRS units, as the app's host context reports it: required when area is current_view, refused otherwise.",
);

pub(super) const ROWS: &[Capability] = &[Capability {
    id: "catalog.elevation_products.query",
    version: 3,
    domain: Domain::Catalog,
    kind: Kind::Inspect,
    summary: "Find USGS 3DEP products. Ask before sending an area to tnmaccess.nationalmap.gov and requesting 1 m tile metadata from prd-tnm.s3.amazonaws.com. For usgs.3dep-s1m also ask to read the projected tile index at index.nationalmap.gov, one-byte object probes and source footprints. Report seamless_evidence. A posting interval cannot establish accuracy. For usgs.3dep-1m show survey choices, reported date ranges, UTM zones, vertical reference and uncovered footprints. Ask the user to choose project_id and utm_zone, then search with that choice. Missing coverage and incompatible grids block selection. Actual pixel coverage is checked during Add. Offer usgs.3dep-13as separately. Arc-second products select the newest publication per cell and list conflicts. Preview is offline. Only the user starts Add.",
    arguments: &[
        arg(
            "dataset_id",
            ValueType::String,
            Unit::None,
            "usgs.3dep-1as, usgs.3dep-13as, usgs.3dep-1m or usgs.3dep-s1m, as catalog.dataset.query lists them.",
        ),
        arg(
            "area",
            ValueType::Enum {
                values: AREA_VALUES,
            },
            Unit::None,
            "map_extent: the document's view extent; current_view: a snapshot of view_extent, frozen now. Sent to The National Map as a lon/lat bounding box.",
        ),
        VIEW_EXTENT,
        opt(
            "project_id",
            ValueType::String,
            Unit::None,
            "For usgs.3dep-1m only. Use the exact survey ID chosen by the user. Omit to list choices.",
        ),
        opt(
            "utm_zone",
            ValueType::Integer,
            Unit::None,
            "NAD83 UTM zone of the chosen project (1 to 23). Required for multi-zone projects.",
        ),
        opt(
            "accept",
            ValueType::Array {
                of: &ValueType::Enum {
                    values: ACCEPT_VALUES,
                },
            },
            Unit::None,
            "Blocking conflicts the user accepts: metadata_missing (the release has no date), vertical_reference_outside_conus (recorded as unknown). mixed_projects cannot be accepted.",
        ),
    ],
    result: ValueType::Json {
        schema: "catalog.schema.json#/$defs/ElevationProductSearch",
    },
    availability: Availability::Implemented,
    effect: Effect::Inspect,
    prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
    cancellable: false,
    undoable: false,
    owner: "#354",
    tests: &[
        "s1m_footprints_require_approval_and_strip_urls",
        "s1m_footprints_and_native_seam_survive_offline_reopen",
        "s1m_missing_footprint_is_unknown_and_changed_validator_refuses_checkpoint",
        "s1m_listed_length_is_only_an_estimate_and_coverage_does_not_substitute_a_survey",
        "catalog_cli_s1m_seam_and_refusal",
        "catalog_ffi_s1m_plan_and_refusal",
        "boulder_choices_require_approval_and_hide_query_credentials",
        "boulder_requires_an_explicit_project_and_keeps_the_exact_choice",
        "boulder_interrupt_resumes_verified_blocks_with_identical_seam_and_halo",
        "boulder_refuses_vertical_conflicts_gaps_and_ignored_ranges",
        "catalog_cli_boulder_project_choice_and_refusal",
        "catalog_ffi_boulder_project_choice_and_refusal",
        "catalog_elevation_products_query_matches_session_after_approval",
        "catalog_elevation_products_query_unapproved_makes_no_request",
        "tnm_query_pages_until_total",
        "tnm_query_page_cap_refuses",
        "tnm_query_empty_coverage_is_valid_empty",
        "tnm_query_mixed_resolution_is_excluded_with_reason",
        "tnm_query_newest_version_per_cell_selected",
        "tnm_query_missing_metadata_needs_accept",
        "tnm_query_1m_mixed_projects_listed_not_addable",
        "tnm_query_error_array_and_malformed_fail",
        "tnm_query_foreign_download_host_excluded",
        "tnm_query_throttled_once_then_answers",
        "tnm_get_retry_waits_and_inline_cap",
        "usgs_add_is_one_undo_step_with_snapshot",
        "usgs_coverage_gap_is_partial_and_named",
        "usgs_newer_selection_replaces_dem_via_terrain_source_set",
        "usgs_tetons_benchmark_known_points_and_units",
        "three_dep_products_and_nad83_zones",
        "catalog_cli_3dep_query_and_add_on_loopback",
        "catalog_ffi_queries_elevation_products_off_lock",
    ],
    bindings: Bindings {
        session: &[
            "Session.catalog_query_elevation_products",
            "Session.prepare_elevation_query",
            "Session.catalog_add_elevation_products",
            "Session.set_catalog_usgs_base_url",
            "query_elevation_products",
            "tnm_products_url",
        ],
        ffi: &[
            "Engine.catalog_query_elevation_products",
            "Engine.catalog_query_elevation_products_cancellable",
            "Engine.set_catalog_usgs_base_url",
        ],
        cli: &["catalog 3dep query", "catalog 3dep add"],
        native: &["CatalogElevationProductsSection"],
    },
}];
