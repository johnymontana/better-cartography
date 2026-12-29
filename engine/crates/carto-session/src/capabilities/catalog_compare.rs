//! Compare up to three catalog datasets for one area (#779, CAT-01 /
//! CAT-01A): an offline inspection over the bundled descriptors and the
//! plan of each, all for one frozen area. It starts no fetch, sends
//! nothing, opens no job and commits nothing, so the policy allows it
//! without approval. Licence, credential and area blockers are the plans'
//! own; comparing clears none of them. The id ends in `get` because
//! `compare` is not one of ADR 0012's verbs.

use super::prelude::*;

/// The values of `catalog.acquisition.preview`'s `area`, with #778's typed
/// bounds, route corridor and selected polygon; the test
/// `catalog_comparison_area_values_match_preview` keeps the two equal.
pub(super) const AREA_VALUES: &[&str] = super::catalog::PLAN_AREA_VALUES;

pub(super) const ROWS: &[Capability] = &[Capability {
    id: "catalog.comparison.get",
    version: 1,
    domain: Domain::Catalog,
    kind: Kind::Inspect,
    summary: "Compare 2 to 3 catalog datasets side by side for one area, offline: for each, native resolution, requested detail, what the add keeps (delivered detail, or unknown with the reason when it is measured during the add), observation date (unknown with a reason unless the descriptor has one), release, licence status and name, credential by reference, estimates and blockers, every one planned for the same area frozen at this revision. Sends nothing, starts no job and commits nothing; a licence to check stays a blocker.",
    arguments: &[
        arg(
            "dataset_ids",
            ValueType::Array {
                of: &ValueType::String,
            },
            Unit::None,
            "2 to 3 distinct <provider>.<product> ids, as catalog.dataset.query reports them, in column order.",
        ),
        arg(
            "area",
            ValueType::Enum {
                values: AREA_VALUES,
            },
            Unit::None,
            "map_extent: the document's view extent; current_view: a snapshot of view_extent, frozen now; typed_bounds: bounds (lon/lat); route_corridor: the buffer of line or of a line feature by distance_m; selected_polygon: a polygon feature, bound to its layer's revision. Every dataset is planned for this one area, keeping intersecting features whole.",
        ),
        opt(
            "view_extent",
            ValueType::Json {
                schema: "project.schema.json#/$defs/Bbox",
            },
            Unit::MapUnits,
            "The current view's extent in map CRS units, as the app's host context reports it: required when area is current_view, refused otherwise.",
        ),
        super::catalog::AREA_BOUNDS,
        super::catalog::AREA_LINE,
        super::catalog::AREA_DISTANCE_M,
        super::catalog::AREA_FEATURE,
    ],
    result: ValueType::Json {
        schema: "catalog.schema.json#/$defs/Comparison",
    },
    availability: Availability::Implemented,
    effect: Effect::Inspect,
    prerequisites: &[],
    cancellable: false,
    undoable: false,
    owner: "#779",
    tests: &[
        "catalog_comparison_get_matches_session",
        "gbopen_comparison_matches_the_shared_fixture",
        "catalog_comparison_get_is_an_allowed_offline_inspection",
        "catalog_comparison_area_values_match_preview",
        "catalog_compare_glo30_and_terrain_tiles_sends_nothing",
        "catalog_compare_refuses_one_four_duplicate_and_unknown_ids",
        "comparison_of_three_large_entries_fits_the_result_limit",
        "comparison_entry_keeps_native_requested_and_unknowns_apart",
        "copernicus_planned_delivery_matches_the_snapshot",
        "terrain_tiles_planned_delivery_matches_the_snapshot",
        "catalog_ffi_compare_round_trips",
        "catalog_cli_compare_prints_side_by_side_rows",
    ],
    bindings: Bindings {
        session: &["Session.catalog_compare"],
        ffi: &["Engine.catalog_compare"],
        cli: &["catalog compare"],
        native: &["CatalogCompareModel", "CatalogCompareView"],
    },
}];
