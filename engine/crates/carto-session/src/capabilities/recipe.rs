//! Suggested basemap for this map (#361): bundled basemap recipes, listed
//! and previewed offline as inspections, and run as one cancellable network
//! job that adds one layer group in one Undo step. The run is a `job` row
//! with the `download` effect and the `network` prerequisite, so the policy
//! asks first (`policy.download`). A recipe is a composition of
//! `catalog.acquisition.preview` plans; it adds no new mutation primitive.

use super::prelude::*;

const CHOICES: Parameter = opt(
    "choices",
    ValueType::Object {
        doc: "Map of role names to RecipeChoice (catalog.schema.json). Use {kind: omit}, {kind: existing, layer_id} or {kind: download, dataset_id}. Missing keys prefer compatible saved layers.",
    },
    Unit::None,
    "Explicit source choices to include in the reviewed plan.",
);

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
        id: "catalog.recipe.list",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "The basemap recipes bundled with the app, offline: each with its roles in drawing order (role, dataset, layer name), its coverage, and whether the area fits it (with the reason when it does not). Sends nothing; commits nothing.",
        arguments: &[
            opt(
                "area",
                ValueType::Enum {
                    values: AREA_VALUES,
                },
                Unit::None,
                "map_extent (default): the document's view extent; current_view: a snapshot of view_extent.",
            ),
            VIEW_EXTENT,
        ],
        result: ValueType::Array {
            of: &ValueType::Json {
                schema: "catalog.schema.json#/$defs/RecipeSummary",
            },
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#361",
        tests: &[
            "catalog_recipe_rows_match_session",
            "bundled_recipes_name_bundled_datasets",
            "tetons_recipe_preview_is_offline_with_plans_and_blockers",
            "tetons_recipe_does_not_fit_outside_its_coverage",
            "catalog_cli_recipe_add_runs_a_fixture_and_saves_once",
        ],
        bindings: Bindings {
            session: &["Session.catalog_recipes"],
            ffi: &["Engine.catalog_recipe_list"],
            cli: &["catalog recipe list"],
            native: &["CatalogRecipeModel"],
        },
    },
    Capability {
        id: "catalog.recipe.preview",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Plan a basemap recipe without acquiring, offline: one acquisition plan per role over one area frozen as EPSG:4326 lon/lat bounds at this revision (each with its release, destination, licence, blockers and estimates or unknown with a reason), the roles that cannot be acquired for the area and why, the job's stages (<role>/<stage>, then add_group), the total download (known only when every role's is), and whether it can run. Required gaps prevent Add. Optional gaps need explicit omission or keep_completed. Commits nothing; catalog.recipe.run runs the plan.",
        arguments: &[
            arg(
                "recipe_id",
                ValueType::String,
                Unit::None,
                "A recipe id, as catalog.recipe.list reports it (for example, hiking).",
            ),
            opt(
                "area",
                ValueType::Enum {
                    values: AREA_VALUES,
                },
                Unit::None,
                "map_extent (default): the document's view extent; current_view: a snapshot of view_extent, frozen now.",
            ),
            VIEW_EXTENT,
            CHOICES,
            opt(
                "keep_completed",
                ValueType::Boolean,
                Unit::None,
                "Publish the roles that complete when another fails or is missing, into a group named \"<group> (partial)\"; default false (all or nothing). Part of the plan's id.",
            ),
        ],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/RecipePlan",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#361",
        tests: &[
            "catalog_recipe_rows_match_session",
            "recipe_plan_id_is_stable_and_covers_keep_completed",
            "tetons_recipe_preview_is_offline_with_plans_and_blockers",
            "recipe_missing_role_requires_keep_completed",
            "catalog_cli_recipe_add_runs_a_fixture_and_saves_once",
        ],
        bindings: Bindings {
            session: &["Session.catalog_recipe_plan"],
            ffi: &["Engine.catalog_recipe_plan"],
            cli: &["catalog recipe preview"],
            native: &["CatalogRecipeModel", "CatalogRecipeCard"],
        },
    },
    Capability {
        id: "catalog.recipe.get",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Offline role-to-plan mapping for a bundled recipe, with required inputs, saved layers, gaps and download totals. With both job_id and recipe_plan_id, reconcile that job against its actual children before reporting completion or offline readiness. Never starts Add.",
        arguments: &[
            arg(
                "recipe_id",
                ValueType::String,
                Unit::None,
                "Bundled preset id such as hiking.",
            ),
            opt(
                "area",
                ValueType::Enum {
                    values: AREA_VALUES,
                },
                Unit::None,
                "Planning only. Defaults to map_extent.",
            ),
            VIEW_EXTENT,
            CHOICES,
            opt(
                "keep_completed",
                ValueType::Boolean,
                Unit::None,
                "Planning only. Request a partial group on failure.",
            ),
            opt(
                "job_id",
                ValueType::String,
                Unit::None,
                "The recipe job the user started in Catalog.",
            ),
            opt(
                "recipe_plan_id",
                ValueType::String,
                Unit::None,
                "The plan id the user reviewed for that job.",
            ),
        ],
        result: ValueType::Object {
            doc: "Planning gives recipe_id, recipe_plan_id, scale_denominator, roles, missing_roles, total_download_bytes and acquirable. Reconciliation gives state, job_id, group_id, role and layer ids, complete and offline_ready.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1157",
        tests: &["catalog_recipe_rows_match_session"],
        bindings: Bindings {
            session: &[
                "Session.catalog_recipe_plan",
                "Session.job_record",
                "Session.offline_readiness",
            ],
            ffi: &["Engine.invoke"],
            cli: &["capability invoke"],
            native: &["PhaseRouter"],
        },
    },
    Capability {
        id: "catalog.recipe.run",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Job,
        summary: "Add a suggested basemap: run a reviewed recipe plan as one cancellable network job (each role's stages in order as <role>/<stage>, then add_group), refused when the plan is stale, its id or roles do not match, the area is outside the recipe, or a role is missing without keep_completed. Publishes one layer group with each role's layer as a child, in role order and each with its own source snapshot, as one Undo step \"Add “<group>”\". Cancel publishes nothing; a failed role publishes nothing unless the plan keeps completed roles, then the rest is added as \"<group> (partial)\" and the failed roles are listed.",
        arguments: &[
            arg(
                "recipe_plan_id",
                ValueType::String,
                Unit::None,
                "The id of the recipe plan the caller reviewed; must equal plan.recipe_plan_id.",
            ),
            arg(
                "plan",
                ValueType::Json {
                    schema: "catalog.schema.json#/$defs/RecipePlan",
                },
                Unit::None,
                "The recipe plan exactly as catalog.recipe.preview returned it.",
            ),
        ],
        result: ValueType::Object {
            doc: "job_id, group_id, group_name, partial, roles[] ({role, status: added|failed|missing|omitted|not_run, layer_id, snapshot (catalog.schema.json#/$defs/SourceSnapshot), duplicate_ids, code, reason}) and warnings; a replayed idempotency key returns the recorded job and adds nothing.",
        },
        availability: Availability::Implemented,
        effect: Effect::Download,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
        cancellable: true,
        undoable: true,
        owner: "#361",
        tests: &[
            "catalog_recipe_rows_match_session",
            "catalog_recipe_run_is_a_download_job_the_policy_gates",
            "recipe_add_is_one_undo_step_with_group_and_children",
            "recipe_failure_in_a_later_role_publishes_nothing_by_default",
            "recipe_keep_completed_publishes_completed_roles_as_one_step",
            "recipe_cancel_at_each_role_stage_publishes_nothing",
            "recipe_stale_plan_is_refused_at_start_and_at_publish",
            "recipe_missing_role_requires_keep_completed",
            "recipe_progress_reports_role_prefixed_stages",
            "closing_the_document_cancels_a_recipe",
            "group_add_is_one_step_and_undo_removes_the_group_with_every_child",
            "catalog_ffi_runs_a_fixture_recipe_off_lock",
            "catalog_cli_recipe_add_runs_a_fixture_and_saves_once",
        ],
        bindings: Bindings {
            session: &[
                "Session.begin_recipe",
                "Session.commit_recipe",
                "Session.run_recipe",
                "Session.recipe_retry_request",
            ],
            ffi: &["Engine.catalog_recipe_run"],
            cli: &["catalog recipe add"],
            native: &["CatalogRecipeModel", "CatalogJobCard"],
        },
    },
];
