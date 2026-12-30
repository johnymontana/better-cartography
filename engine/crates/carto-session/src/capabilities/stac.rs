//! STAC scene search (#347): the scenes a described STAC imagery dataset
//! has over an area, with date, cloud cover, coverage and CRS, for the plan
//! to name. Searching contacts the STAC API, so the row has the `network`
//! prerequisite and the policy asks first (`policy.download`); it is an
//! inspection that keeps the result in the session (never the document;
//! nothing becomes undoable). A composite is added with
//! `catalog.acquisition.run` and a plan whose `service_options.imagery`
//! names the scenes or filters.

use super::prelude::*;

/// As the other catalog rows: a place is searched from the CLI or the app
/// (`Session::catalog_stac_search`), which resolve its bounds; the agent
/// has no place lookup, so the row offers no value that could not succeed.
const AREA_VALUES: &[&str] = &["map_extent", "current_view"];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "catalog.aerial.get",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Review a verified USDA NAIP survey offline. Report each tile, date, native spacing, footprint, bands, seam order, host and payer requirement. Check the plan for exact area coverage. No paid reads.",
        arguments: &[
            arg(
                "dataset_id",
                ValueType::String,
                Unit::None,
                "Use naip.co-2023-30cm or naip.co-2021-60cm for the Boulder sample.",
            ),
            opt(
                "rendered",
                ValueType::Boolean,
                Unit::None,
                "Inspect display RGB only.",
            ),
            opt(
                "nir",
                ValueType::Boolean,
                Unit::None,
                "Require the near infrared data band.",
            ),
        ],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/NaipSurvey",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1156",
        tests: &[
            "naip_offline_inspection_matches_host",
            "naip_retains_distinct_ids_dates_native_size_and_nir",
        ],
        bindings: Bindings {
            session: &["Session.catalog_naip"],
            ffi: &["Engine.catalog_naip"],
            cli: &["catalog aerial"],
            native: &["CatalogAerialReview"],
        },
    },
    Capability {
        id: "catalog.legend.get",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Inspect raw codes, published colours and methods offline. Compare land cover or water editions without asserting a change or starting Add. Defaults to WorldCover 2021.",
        arguments: &[
            opt(
                "dataset_id",
                ValueType::String,
                Unit::None,
                "One edition ID such as worldcover.map-2021-v200.",
            ),
            opt(
                "compare_with",
                ValueType::String,
                Unit::None,
                "Other edition ID such as worldcover.map-2020-v100.",
            ),
        ],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/CoverReview",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1160",
        tests: &[
            "catalog_legend_checks_methods_offline",
            "land_cover_profiles_preserve_domain_and_method",
        ],
        bindings: Bindings {
            session: &["Session.catalog_land_cover"],
            ffi: &["Engine.catalog_land_cover"],
            cli: &["catalog legend"],
            native: &["CatalogLandCoverLegend"],
        },
    },
    Capability {
        id: "catalog.source.import_cover",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Action,
        summary: "Add one local GeoTIFF as a managed land cover or water layer. The user declares the edition and chooses the file. The import validates the grid and raw values.",
        arguments: &[
            arg(
                "dataset_id",
                ValueType::String,
                Unit::None,
                "The edition selected from the land cover or water legends.",
            ),
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "The local single-band GeoTIFF chosen by the user.",
            ),
        ],
        result: OBJECT_SUMMARY,
        availability: Availability::HostOnly,
        effect: Effect::ReversibleEdit,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::FileRead,
            Prerequisite::UserConsent,
        ],
        cancellable: false,
        undoable: true,
        owner: "#1160",
        tests: &[
            "land_cover_local_chip_pins_raw_values_and_declared_edition_without_path",
            "land_cover_annual_water_keeps_zero_unobserved_dry_water_and_nodata_distinct",
        ],
        bindings: Bindings {
            session: &["Session.add_local_cover"],
            ffi: &[
                "Engine.prepare_cover_chip",
                "Engine.commit_cover_chip_native",
            ],
            cli: &["catalog import-cover"],
            native: &["CatalogLocalCoverSheet"],
        },
    },
    Capability {
        id: "catalog.scene.get",
        version: 2,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Inspect up to eight Sentinel-2 Collection 1 or Landsat scenes from the latest reviewed search, with dates, scene cloud cover and measured local coverage when available. Match the footprint and date interval before recommending an image. No network access.",
        arguments: &[
            opt(
                "landsat",
                ValueType::Boolean,
                Unit::None,
                "Set true for Landsat. Report the host and AWS approval blocker. No payment or pixel reads.",
            ),
            opt(
                "offset",
                ValueType::Integer,
                Unit::None,
                "Use the returned next offset.",
            )
            .integer_range(0, 1000),
        ],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/SceneEvidencePage",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1152",
        tests: &[
            "catalog_scene_cached_evidence_is_offline_and_pixel_reads_are_host_only",
            "clear_mask_counts_the_site_and_rejects_interpolated_classes",
        ],
        bindings: Bindings {
            session: &[
                "Session.catalog_scene_evidence",
                "Session.catalog_scene_evidence_for",
            ],
            ffi: &[
                "Engine.catalog_scene_evidence",
                "Engine.catalog_landsat_evidence",
            ],
            cli: &["catalog stac search"],
            native: &["CatalogSceneActions"],
        },
    },
    Capability {
        id: "catalog.acquisition.run_paid",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Job,
        summary: "Host only. The user names the AWS profile after reviewing the service, footprint and S3 billing for this one Add. A saved plan cannot authorize charges.",
        arguments: &[
            arg(
                "aws_payer",
                ValueType::String,
                Unit::None,
                "Approved AWS profile name. Never a secret.",
            ),
            arg(
                "plan",
                ValueType::Json {
                    schema: "catalog.schema.json#/$defs/AcquisitionPlan",
                },
                Unit::None,
                "The reviewed plan.",
            ),
        ],
        result: ValueType::Object {
            doc: "One acquisition job ID. No reusable billing grant.",
        },
        availability: Availability::HostOnly,
        effect: Effect::Download,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::Network,
            Prerequisite::UserConsent,
        ],
        cancellable: true,
        undoable: true,
        owner: "#834",
        tests: &[
            "landsat_approval_precedes_any_read_and_expired_access_stops_at_head",
            "landsat_boulder_calibration_quality_and_lineage",
        ],
        bindings: Bindings {
            session: &["Session.begin_acquisition"],
            ffi: &["Engine.catalog_acquisition_run_with_approval"],
            cli: &["catalog add"],
            native: &["CatalogSearchModel"],
        },
    },
    Capability {
        id: "catalog.scene.preview",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Read one user-approved classification mask or RGB preview from a reviewed Collection 1 scene. Asset locations are never supplied by the caller.",
        arguments: &[arg(
            "request",
            ValueType::Json {
                schema: "catalog.schema.json#/$defs/SceneReadRequest",
            },
            Unit::None,
            "One returned item ID, its search ID, area and read purpose.",
        )],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/SceneReadResult",
        },
        availability: Availability::HostOnly,
        effect: Effect::Inspect,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::Network,
            Prerequisite::UserConsent,
        ],
        cancellable: false,
        undoable: false,
        owner: "#1152",
        tests: &[
            "catalog_scene_cached_evidence_is_offline_and_pixel_reads_are_host_only",
            "sentinel_c1_preview_uses_export_scaling_before_stretch",
        ],
        bindings: Bindings {
            session: &["Session.prepare_scene_read", "Session.finish_scene_read"],
            ffi: &["Engine.catalog_scene_read"],
            cli: &["catalog stac search"],
            native: &["CatalogSceneActions"],
        },
    },
    Capability {
        id: "catalog.stac.query",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Search a STAC imagery dataset's scenes over an area (STAC API Item Search with GET, or a static catalog's items, bounded; nothing is sent until asked): each candidate gives its item id, date, eo:cloud_cover, whether it covers the whole area, its CRS, the band assets it would read (hrefs without query) and why it cannot be composited, if so. A datetime (RFC 3339 instant or interval) and a cloud cap filter it; a truncated search says why. Contacts the API, so it asks first. The result stays in this session; a plan naming its scenes pins their identity from it.",
        arguments: &[
            arg(
                "dataset_id",
                ValueType::String,
                Unit::None,
                "A STAC dataset, as catalog.service_url.describe lists it (stac.<product>).",
            ),
            arg(
                "area",
                ValueType::Enum {
                    values: AREA_VALUES,
                },
                Unit::None,
                "map_extent: the document's view extent; current_view: a snapshot of view_extent.",
            ),
            opt(
                "view_extent",
                ValueType::Json {
                    schema: "project.schema.json#/$defs/Bbox",
                },
                Unit::MapUnits,
                "The current view's extent in map CRS units: required when area is current_view, refused otherwise.",
            ),
            opt(
                "datetime",
                ValueType::String,
                Unit::None,
                "An RFC 3339 date-time or interval (2026-07-01T00:00:00Z/.. with .. for an open end); checked before anything is sent.",
            ),
            opt(
                "max_cloud",
                ValueType::Number,
                Unit::None,
                "Most eo:cloud_cover, percent (0–100): scenes above it are left out.",
            ),
            opt(
                "limit",
                ValueType::Integer,
                Unit::None,
                "Items per search page, 1 to 100; default 100.",
            )
            .integer_range(1, 100),
        ],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/SceneSearch",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
        cancellable: false,
        undoable: false,
        owner: "#347",
        tests: &[
            "catalog_stac_query_matches_session_after_approval",
            "catalog_stac_query_unapproved_makes_no_request",
            "stac_search_pages_follow_get_next_links",
            "stac_malformed_or_post_next_link_is_truncated",
            "stac_datetime_is_validated_before_sending",
            "stac_candidates_strip_signed_queries",
            "stac_static_catalog_walks_children_within_bounds",
            "stac_session_search_is_kept_and_pins_scenes_for_the_plan",
            "catalog_ffi_stac_search_off_lock",
            "catalog_cli_stac_search_plan_and_add_on_loopback",
        ],
        bindings: Bindings {
            session: &[
                "Session.catalog_stac_search",
                "Session.prepare_scene_search",
                "Session.catalog_add_scene_search",
                "stac_search",
                "scene_candidate",
            ],
            ffi: &[
                "Engine.catalog_stac_search",
                "Engine.catalog_stac_search_cancellable",
            ],
            cli: &["catalog stac search"],
            native: &["CatalogStacScenePicker"],
        },
    },
    Capability {
        id: "catalog.swiss.preview",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Build a swissALTI3D recipe from a selected area and survey or reopen a saved layer's choices for independent review. Planning is offline. Existing layers remain unchanged.",
        arguments: &[
            opt(
                "area",
                ValueType::Json {
                    schema: "catalog.schema.json#/$defs/AreaKind",
                },
                Unit::None,
                "Selected review area. The CLI defaults to the Matterhorn sample.",
            ),
            opt(
                "choice",
                ValueType::Json {
                    schema: "catalog.schema.json#/$defs/Choice",
                },
                Unit::None,
                "Requested year, spacing and optional fallback year.",
            ),
            opt(
                "layer_id",
                ValueType::LayerId,
                Unit::None,
                "Reuse a saved layer's area and choices instead of supplying new ones.",
            ),
        ],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/PlanRequest",
        },
        availability: Availability::HostOnly,
        effect: Effect::Inspect,
        prerequisites: &[],
        cancellable: false,
        undoable: false,
        owner: "#355",
        tests: &[
            "catalog_cli_swiss_matterhorn_recipe_matches_engine_and_refuses_unavailable_spacing",
            "catalog_ffi_swiss_review_and_preflight_are_offline",
            "swiss_pages_verified_cogs_one_layer_offline_and_refresh_keeps_edits",
            "swiss_proposal_is_offline_and_does_not_echo_pasted_keys",
        ],
        bindings: Bindings {
            session: &["Session.swiss_recipe", "Session.swiss_refresh_request"],
            ffi: &["Engine.catalog_swiss_refresh"],
            cli: &["catalog swiss"],
            native: &["CatalogSwissReview", "CatalogSearchModel.reopenSurvey"],
        },
    },
    Capability {
        id: "catalog.swiss.query",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Find swissALTI3D surveys at data.geo.admin.ch only after the user approves sending the selected area and a two-cell halo. Review coverage and gaps before starting Add separately.",
        arguments: &[arg(
            "request",
            ValueType::Json {
                schema: "catalog.schema.json#/$defs/PlanRequest",
            },
            Unit::None,
            "Reviewed swissALTI3D recipe, including the year and spacing.",
        )],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/AcquisitionPlan",
        },
        availability: Availability::HostOnly,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::Network, Prerequisite::UserConsent],
        cancellable: false,
        undoable: false,
        owner: "#355",
        tests: &[
            "catalog_ffi_swiss_review_and_preflight_are_offline",
            "swiss_pages_verified_cogs_one_layer_offline_and_refresh_keeps_edits",
            "swiss_proposal_is_offline_and_does_not_echo_pasted_keys",
        ],
        bindings: Bindings {
            session: &[
                "Session.prepare_swiss_search",
                "Session.finish_swiss_search",
            ],
            ffi: &["Engine.catalog_swiss_find", "ServiceDescribeControl.cancel"],
            cli: &["catalog swiss"],
            native: &["CatalogSwissReview", "CatalogSearchModel.findSurveys"],
        },
    },
];
