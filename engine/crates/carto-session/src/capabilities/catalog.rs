//! The data catalog (#51, ADR 0014): search, describe and plan over the
//! descriptors bundled with the app. All three are inspections that work
//! offline (CAT-01) and commit nothing; the policy allows them without
//! approval. Acquiring is `catalog.acquisition.run` (#336): a `job` row with
//! the `download` effect and the `network` prerequisite, so the policy asks
//! first (`policy.download`); it runs the plan the caller reviewed as one
//! cancellable import job and one Undo step.
//!
//! Connections (#338): `catalog.connection.list` names the stored profiles;
//! setting and removing one is host-only (the app's Connect sheet and the
//! Keychain, or `carto catalog connect|disconnect`), with no key argument,
//! so the assistant sees that a key is needed but never handles one.
//!
//! The issue's working names map onto ADR 0012's `domain.object.verb` ids
//! and its fixed verb vocabulary: `catalog.search` is
//! `catalog.dataset.query`, `catalog.describe` is
//! `catalog.dataset.describe` and `catalog.plan` is
//! `catalog.acquisition.preview`. They replace `data.catalog.query`, which
//! was registered as unavailable until M4 and never implemented.

use super::prelude::*;

const AREA_VALUES: &[&str] = &["map_extent", "current_view"];

const VIEW_EXTENT: Parameter = opt(
    "view_extent",
    ValueType::Json {
        schema: "project.schema.json#/$defs/Bbox",
    },
    Unit::MapUnits,
    "The current view's extent in map CRS units, as the app's host context reports it: required when area is current_view, refused otherwise.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "catalog.dataset.query",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Search the dataset descriptors bundled with the app, offline: each hit gives provider, geometry, licence status, credential need, release, estimates (unknown with a reason unless an area is given) and which fields matched which words.",
        arguments: &[
            arg(
                "text",
                ValueType::String,
                Unit::None,
                "Search words, matched case-insensitively against title, product, provider, keywords, column names and geometry; empty lists every dataset.",
            ),
            opt(
                "area",
                ValueType::Enum {
                    values: AREA_VALUES,
                },
                Unit::None,
                "The area estimates are for: the map extent, or the current view (with view_extent). Without it every estimate is unknown with the reason \"no area\".",
            ),
            VIEW_EXTENT,
            opt(
                "limit",
                ValueType::Integer,
                Unit::None,
                "Hits per page, 1 to 50; default 20.",
            )
            .integer_range(1, 50),
            opt(
                "offset",
                ValueType::Integer,
                Unit::None,
                "Hits to skip; default 0.",
            )
            .integer_range(0, u32::MAX as u64),
        ],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/SearchPage",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[],
        cancellable: false,
        undoable: false,
        owner: "#51",
        tests: &[
            "catalog_dataset_query_matches_session",
            "catalog_rows_are_inspections_the_policy_allows_without_network",
            "search_explains_matches_and_lists_all_on_empty_text",
            "catalog_cli_parses_and_prints_plan_fields",
            "catalog_ffi_round_trips_engine_json",
            "copernicus_tile_names_at_the_edges",
        ],
        bindings: Bindings {
            session: &["Session.catalog_search"],
            ffi: &["Engine.catalog_search"],
            cli: &["catalog search"],
            native: &["CatalogSearchModel", "CatalogWorkspaceView"],
        },
    },
    Capability {
        id: "catalog.dataset.describe",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "One bundled dataset descriptor, offline: provider, product, release, geometry, coverage, licence and attribution, columns, sample rows, elevation facts, source location and the network disclosure of acquiring it.",
        arguments: &[arg(
            "dataset_id",
            ValueType::String,
            Unit::None,
            "<provider>.<product>, as catalog.dataset.query reports it (overture.buildings).",
        )],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/DatasetDescriptor",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[],
        cancellable: false,
        undoable: false,
        owner: "#51",
        tests: &[
            "catalog_dataset_describe_matches_session_and_refuses_unknown_ids",
            "catalog_rows_are_inspections_the_policy_allows_without_network",
            "bundled_descriptors_parse_and_have_unique_ids",
            "catalog_ffi_round_trips_engine_json",
        ],
        bindings: Bindings {
            session: &["Session.catalog_describe"],
            ffi: &["Engine.catalog_describe"],
            cli: &["catalog describe"],
            native: &["CatalogSearchModel", "CatalogDetailView"],
        },
    },
    Capability {
        id: "catalog.acquisition.preview",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Prepare an acquisition plan without acquiring, offline: the area frozen as EPSG:4326 lon/lat bounds at this revision, release, destination and what is sent, credential by reference, estimates or unknown with a reason, licence and attribution, job stages, and whether it can be acquired (a licence to check blocks it, with the reason). Commits nothing; catalog.acquisition.run runs a plan.",
        arguments: &[
            arg(
                "dataset_id",
                ValueType::String,
                Unit::None,
                "<provider>.<product>, as catalog.dataset.query reports it.",
            ),
            arg(
                "area",
                ValueType::Enum {
                    values: AREA_VALUES,
                },
                Unit::None,
                "map_extent: the document's view extent; current_view: a snapshot of view_extent, frozen now so later panning does not change the plan.",
            ),
            VIEW_EXTENT,
            opt(
                "clip",
                ValueType::Boolean,
                Unit::None,
                "Clip the working copy to the area; default true.",
            ),
            opt(
                "layer_name",
                ValueType::String,
                Unit::None,
                "The new layer's name; default the dataset's title.",
            ),
            opt(
                "zoom",
                ValueType::Integer,
                Unit::None,
                "Tile zoom of a tiled dataset (aws.terrain-tiles 0–15, default 13); refused for others.",
            ),
        ],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/AcquisitionPlan",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#51",
        tests: &[
            "catalog_acquisition_preview_matches_session_and_freezes_the_view",
            "catalog_rows_are_inspections_the_policy_allows_without_network",
            "check_licence_plan_is_not_acquirable_with_reason",
            "varies_licence_plan_needs_evidence",
            "unknown_estimates_carry_reasons",
            "area_is_frozen_with_crs_and_axis_order",
            "catalog_cli_parses_and_prints_plan_fields",
            "catalog_ffi_round_trips_engine_json",
            "copernicus_plan_lists_tiles_offline",
            "copernicus_all_ocean_area_is_blocked",
            "copernicus_tile_cap_is_a_blocker",
            "copernicus_index_lists_the_release",
            "terrain_tile_levels_match_web_mercator",
            "aws_terrain_tiles_card_says_no_fixed_release",
            "xyz_range_counts_tiles_and_clamps_latitude",
            "zoom_outside_range_or_on_untiled_dataset_is_invalid",
            "plan_id_is_unchanged_without_zoom_and_changes_with_it",
            "aws_plan_at_z13_counts_requests_and_bounds_bytes",
            "too_many_tiles_blocks_with_remedy",
            "catalog_acquisition_preview_passes_the_zoom",
        ],
        bindings: Bindings {
            session: &["Session.catalog_plan"],
            ffi: &["Engine.catalog_plan"],
            cli: &["catalog plan"],
            native: &["CatalogSearchModel", "CatalogPlanInspector"],
        },
    },
    Capability {
        id: "catalog.acquisition.run",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Job,
        summary: "Add to Map: run a reviewed acquisition plan as one cancellable network job (stages resolve_release … add_layer with byte counts), refused when the plan is blocked, inconsistent or stale (the document changed since it was frozen). Publishes the working copy (with clip, only the features intersecting the area) as one Undo step and returns the source snapshot; Cancel or failure at any stage adds nothing. Elevation datasets publish one terrain layer (managed copy of the area's tiles).",
        arguments: &[
            arg(
                "plan_id",
                ValueType::String,
                Unit::None,
                "The id of the plan the caller reviewed; must equal plan.plan_id.",
            ),
            arg(
                "plan",
                ValueType::Json {
                    schema: "catalog.schema.json#/$defs/AcquisitionPlan",
                },
                Unit::None,
                "The plan exactly as catalog.acquisition.preview returned it.",
            ),
        ],
        result: ValueType::Object {
            doc: "job_id, layer_id, snapshot (catalog.schema.json#/$defs/SourceSnapshot), duplicate_ids (feature-key values found more than once) and warnings; a replayed idempotency key returns the recorded job and adds nothing.",
        },
        availability: Availability::Implemented,
        effect: Effect::Download,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
        cancellable: true,
        undoable: true,
        owner: "#336",
        tests: &[
            "catalog_acquisition_run_matches_session",
            "catalog_acquisition_run_is_a_download_job_the_policy_gates",
            "fixture_acquisition_conforms_to_the_harness",
            "cancel_at_each_stage_commits_nothing",
            "stale_plan_is_refused_at_start_and_at_publish",
            "completed_add_is_one_undo_step_with_snapshot",
            "size_cap_timeout_and_changed_etag_fail_without_publishing",
            "catalog_ffi_runs_a_fixture_acquisition_off_lock",
            "catalog_cli_add_runs_a_fixture_and_saves_once",
            "an_area_without_features_adds_nothing",
            "closing_the_document_cancels_its_acquisition",
            "natural_earth_add_is_one_undo_step_with_snapshot",
            "natural_earth_current_view_keeps_the_intersecting_countries",
            "natural_earth_cancel_at_each_stage_commits_nothing",
            "natural_earth_changed_bytes_fail_verify",
            "natural_earth_base_url_override_is_explicit_and_reversible",
            "catalog_cli_add_runs_natural_earth_on_loopback",
            "copernicus_add_is_one_undo_step_with_snapshot",
            "copernicus_cancel_at_each_stage_commits_nothing",
            "copernicus_indexed_tile_404_fails_without_publishing",
            "copernicus_ocean_cell_is_named_and_never_requested",
            "copernicus_tile_outside_its_cell_fails_verify",
            "copernicus_head_sizes_over_cap_fail_before_download",
            "copernicus_stale_plan_is_refused",
            "copernicus_without_clip_keeps_the_whole_tile",
            "copernicus_base_url_override_is_explicit_and_reversible",
            "copernicus_crop_keeps_whole_source_pixels_and_their_values",
            "catalog_cli_add_runs_copernicus_on_loopback",
            "copernicus_fixture_tile_add_undo_redo_and_reopen",
            "copernicus_fixture_tile_cancel_at_each_stage_commits_nothing",
            "copernicus_full_size_tiles_prepare_within_the_terrain_budget",
            "terrain_processing_crs_is_wgs84_utm_or_polar",
            "terrain_tiles_add_is_one_undo_step_with_snapshot",
            "terrain_tiles_corrupt_tile_fails_verify_and_adds_nothing",
            "terrain_tiles_cancel_at_each_stage_commits_nothing",
            "terrain_tiles_missing_tile_and_size_cap_fail_without_publishing",
            "terrain_tiles_z1_tiles_mosaic_across_the_seam",
            "catalog_cli_add_runs_terrain_tiles_on_loopback",
        ],
        bindings: Bindings {
            session: &[
                "Session.acquisition_retry_request",
                "Session.cancel_acquisitions",
                "Session.begin_acquisition",
                "Session.commit_acquisition",
                "Session.run_acquisition",
                "Session.set_acquisition_catalog",
                "Session.set_catalog_fixture_base_url",
                "Session.set_catalog_natural_earth_base_url",
                "Session.set_catalog_copernicus_base_url",
                "Session.set_catalog_terrain_tiles_base_url",
            ],
            ffi: &[
                "Engine.catalog_acquisition_run",
                "Engine.set_catalog_fixture_base_url",
            ],
            cli: &["catalog add"],
            native: &["CatalogJobModel", "CatalogJobCard"],
        },
    },
    Capability {
        id: "catalog.connection.list",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "The provider connections stored on this Mac, by name only: each profile id and the provider profile it serves. Never a key: a plan names the profile it will use, and a dataset that needs a key no profile provides is blocked with credential_missing until the user connects one in the app or the CLI.",
        arguments: &[],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/CatalogConnections",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[],
        cancellable: false,
        undoable: false,
        owner: "#338",
        tests: &[
            "catalog_connection_list_matches_session_without_secrets",
            "memory_store_lists_names_only",
            "secret_absent_everywhere",
            "catalog_ffi_connections_round_trip_without_secret",
            "catalog_cli_connect_reads_env_and_plans_with_profile",
        ],
        bindings: Bindings {
            session: &["Session.catalog_connections"],
            ffi: &["Engine.catalog_connections"],
            cli: &["catalog connections"],
            native: &["CatalogConnections"],
        },
    },
    Capability {
        id: "catalog.connection.set",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Action,
        summary: "Connect a provider that needs an API key: the user enters the key in the app's Connect sheet (saved in the Keychain) or gives it to `carto catalog connect` through the environment or standard input. There is no key argument: the assistant can see that a key is needed and ask the user to connect, but never sets, reads or receives a key.",
        arguments: &[
            arg(
                "profile_id",
                ValueType::String,
                Unit::None,
                "The profile's id, ^[a-z0-9][a-z0-9_-]{0,63}$; by default the provider profile's name.",
            ),
            arg(
                "provider_profile",
                ValueType::String,
                Unit::None,
                "The provider profile the dataset's credential need names (credential_missing.provider_profile).",
            ),
        ],
        result: ValueType::Object {
            doc: "Nothing; the profile is listed by catalog.connection.list and later plans name it.",
        },
        availability: Availability::HostOnly,
        effect: Effect::HostMediated,
        prerequisites: &[Prerequisite::UserConsent],
        cancellable: false,
        undoable: false,
        owner: "#338",
        tests: &[
            "debug_is_redacted",
            "secret_rejects_header_injection",
            "file_store_writes_0600_atomically",
            "file_store_refuses_group_readable_file",
            "connected_plan_names_the_profile",
            "bearer_reaches_only_the_declared_host",
            "expired_key_is_sign_in_not_quota",
            "catalog_ffi_connections_round_trip_without_secret",
            "catalog_cli_connect_reads_env_and_plans_with_profile",
        ],
        bindings: Bindings {
            session: &["Session.set_credential_store"],
            ffi: &["Engine.set_catalog_credential"],
            cli: &["catalog connect"],
            native: &["CatalogConnectSheet", "CatalogKeychain"],
        },
    },
    Capability {
        id: "catalog.connection.remove",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Action,
        summary: "Disconnect a provider: forget the profile's key (the app also deletes its Keychain item). Layers already added stay as they are; a later plan that needs the profile is blocked with credential_missing again.",
        arguments: &[arg(
            "profile_id",
            ValueType::String,
            Unit::None,
            "The profile to forget, as catalog.connection.list names it.",
        )],
        result: ValueType::Object {
            doc: "Whether a profile of that id was stored.",
        },
        availability: Availability::HostOnly,
        effect: Effect::HostMediated,
        prerequisites: &[Prerequisite::UserConsent],
        cancellable: false,
        undoable: false,
        owner: "#338",
        tests: &[
            "unconnected_profile_is_refused_before_any_request",
            "catalog_ffi_connections_round_trip_without_secret",
            "catalog_cli_connect_reads_env_and_plans_with_profile",
        ],
        bindings: Bindings {
            session: &[],
            ffi: &["Engine.remove_catalog_credential"],
            cli: &["catalog disconnect"],
            native: &["CatalogConnections"],
        },
    },
];
