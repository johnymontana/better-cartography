//! Refresh a catalog layer with a preview (#360, CAT-06, board 16): fetch
//! the current snapshot of the request the layer was added from, compare it
//! by the feature key, then apply it as one Undo step. Both reach the
//! network, so the policy asks first (`policy.download`).

use super::prelude::*;

const REFRESH_TESTS: &[&str] = &[
    "refresh_field_conflicts_bind_to_the_reviewed_values_and_survive_reopening",
    "refresh_without_a_baseline_requires_explicit_acknowledgement",
    "catalog_refresh_review_is_offline_and_excludes_local_values",
    "refresh_preview_reports_exact_counts_schema_and_edits",
    "refresh_apply_keeps_my_edits_and_undo_restores_the_old_snapshot",
    "refresh_apply_take_theirs_takes_the_new_values",
    "refresh_stale_preview_and_missing_columns_change_nothing",
    "refresh_cancel_at_each_stage_stages_nothing",
    "refresh_pinned_digest_with_changed_bytes_fails_verify",
    "refresh_refuses_a_layer_without_a_source_or_a_key",
    "refresh_preview_blocks_a_changed_geometry_column_and_discard_frees_it",
    "catalog_refresh_apply_retried_after_a_refusal_reports_the_refusal",
    "catalog_refresh_apply_retried_after_success_replays_the_outcome",
    "set_layer_source_applies_and_reverts_table_source_and_overrides",
    "set_layer_source_refuses_a_layer_without_a_table",
    "catalog_refresh_rows_are_download_jobs_the_policy_gates",
    "catalog_ffi_refresh_previews_off_lock_and_applies",
    "catalog_cli_refresh_prints_the_preview_and_applies_once",
    "refresh_holds_back_orphaned_and_ambiguous_feature_overrides_in_one_undo_step",
    "refresh_feature_override_conflicts_resolve_save_and_reopen",
    "refresh_carries_rowid_keyed_overrides_to_the_new_rows",
    "set_layer_source_swaps_and_reverts_feature_overrides",
    "catalog_cli_refresh_reports_feature_override_conflicts_and_resolves_them",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "catalog.refresh_review.get",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Inspect the saved source and a current staged three-way diff offline. Return the document revision, affected fields, conflicts and blockers without cell values, asset URLs or credentials. Only the user starts a comparison or applies reviewed decisions.",
        arguments: &[LAYER],
        result: ValueType::Object {
            doc: "RefreshInspection with layer_id, revision, dataset_id, saved_release, catalog_release, destination, terms_changed, saved_terms, catalog_terms, saved_area, catalog_coverage, raster, grid, versions of saved rasters, has_baseline, can_compare, advice and staged diff if current. The staged diff gives review_id, fields with local, upstream and conflict counts, counts, conflicts, warnings, split_count_listed, affected_references, blockers and requires_review.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1153",
        tests: REFRESH_TESTS,
        bindings: Bindings {
            session: &["Session.refresh_review", "Session.refresh_history"],
            ffi: &[
                "Engine.catalog_refresh_review",
                "Engine.catalog_refresh_history",
            ],
            cli: &["catalog refresh"],
            native: &["LayerRefreshSheet"],
        },
    },
    Capability {
        id: "catalog.refresh.preview",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Job,
        summary: "Preview refreshing a layer added from the catalog: fetch the current snapshot of the same request (dataset, frozen area, clip, connection) as one cancellable network job (the add's stages up to clip_write, then compare) and compare it with the layer by its feature key: added, removed, differing (attributes, geometry), identical, ambiguous and unkeyed counts, schema differences with a proposed column mapping, the style and label SQL a dropped column would break, and local and upstream field deltas against the retained provider baseline. Legacy edit history is uncertain. Commits nothing; the preview is staged for catalog.refresh.apply. A layer without a feature key is refused; inspect saved raster grids separately via catalog.refresh_review.get.",
        arguments: &[LAYER],
        result: ValueType::Object {
            doc: "RefreshPreview: refresh_id, job_id, layer_id, layer_name, revision, dataset_id, provider_id, from_release, to_release, same_release, plan_id, area, clip, destination, download_bytes, feature_key, counts {live_total, candidate_total, added, removed, changed, changed_attributes, changed_geometry, unchanged, ambiguous, unkeyed_live, unkeyed_candidate}, added[], removed[], ambiguous[] (keys, at most 50), changed[] ({key, geometry_changed, attributes[{column, live, candidate}]}), edits {detection: three_way|unknown, reason, candidates[], default: keep_mine}, analysis {review_id, has_baseline, fields[], conflicts[{key,column,base,live,candidate}], conflict_count, split_keys[], warnings[], from_licence, to_licence, from_area, to_area}, schema {geometry_column, crs_from, crs_to, mapping[{from, to, data_type_from, data_type_to, kind: same|renamed|type_changed|dropped, evidence}], added[{name, data_type}]}, references[{column, where: style|labels, expression}], label_overrides {kept, lost[]}, blockers[{code, reason}], applicable, overrides {kept[], orphaned[], ambiguous[], geometry_changed[], previously_held[]} (feature overrides, each {layer_id, scope: layer|frame:<id>, frame_id, key, new_key (when a rowid key changes), override}: kept stay active; orphaned (feature gone), ambiguous (key names several features), and changed source paths are held back, inactive, for feature.override_conflict.set_resolution).",
        },
        availability: Availability::Implemented,
        effect: Effect::Download,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::VectorLayer,
            Prerequisite::Network,
        ],
        cancellable: true,
        undoable: false,
        owner: "#360",
        tests: REFRESH_TESTS,
        bindings: Bindings {
            session: &[
                "Session.begin_refresh_preview",
                "Session.stage_refresh",
                "Session.staged_refresh_preview",
                "Session.run_refresh_preview",
                "Session.cancel_refresh_previews",
                "Session.discard_staged_refresh",
            ],
            ffi: &[
                "Engine.catalog_refresh_preview",
                "Engine.catalog_refresh_preview_staged",
                "Engine.catalog_refresh_discard",
            ],
            cli: &["catalog refresh"],
            native: &["LayerRefreshSheet"],
        },
    },
    Capability {
        id: "catalog.refresh.apply",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Job,
        summary: "Refresh a layer added from the catalog as one Undo step, Refresh “<name>”: apply the staged preview refresh_id (or, without one, preview and apply in one job), preserving independent local and provider changes. Conflicting fields and warnings require an explicit current review. Matching is by the feature key only; ambiguous and unkeyed features are replaced. Renamed columns keep the layer's column name, so style and label SQL is never rewritten; label overrides follow their features; feature overrides whose key names one feature before and after stay, the others are held back, inactive, for feature.override_conflict.set_resolution. Refused when the document moved on since the preview (stale), or a column the style or labels use would go missing (missing_columns).",
        arguments: &[
            LAYER,
            opt(
                "refresh_id",
                ValueType::String,
                Unit::None,
                "The staged preview of this layer to apply; omitted: preview and apply in one step.",
            ),
            opt(
                "edits",
                ValueType::Enum {
                    values: &["keep_mine", "take_theirs"],
                },
                Unit::None,
                "Legacy snapshots without a baseline only. Keep the working rows or replace them with the new release.",
            ),
            opt(
                "review",
                ValueType::Object {
                    doc: "{review_id from analysis, decisions:[{key, column, choice: keep_mine|take_theirs}]}",
                },
                Unit::None,
                "Confirm warnings and supply exactly one reviewed choice per conflicting field.",
            ),
            opt(
                "mapping",
                ValueType::Array {
                    of: &ValueType::Object {
                        doc: "{from: a column of the layer, to: a column of the new release of the same type}",
                    },
                },
                Unit::None,
                "Overrides of the preview's proposed column mapping.",
            ),
        ],
        result: ValueType::Object {
            doc: "RefreshOutcome: job_id, layer_id, table (the table the layer now reads), snapshot (catalog.schema.json#/$defs/SourceSnapshot, the new source record), previous_release, counts, kept[] (keys whose values were kept), label_overrides {kept, lost[]}, overrides {kept[], orphaned[], ambiguous[], geometry_changed[], previously_held[]} (the feature overrides as carried: missing or ambiguous matches and changed source paths are held back, listed by feature.override_conflict.list; Undo restores them all).",
        },
        availability: Availability::Implemented,
        effect: Effect::Download,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::VectorLayer,
            Prerequisite::Unlocked,
            Prerequisite::Network,
        ],
        cancellable: true,
        undoable: true,
        owner: "#360",
        tests: REFRESH_TESTS,
        bindings: Bindings {
            session: &["Session.apply_refresh", "Session.run_refresh"],
            ffi: &["Engine.catalog_refresh_apply"],
            cli: &["catalog refresh"],
            native: &["LayerRefreshSheet", "LayerSourceSection"],
        },
    },
];
