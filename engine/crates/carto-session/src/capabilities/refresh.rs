//! Refresh a catalog layer with a preview (#360, CAT-06, board 16): fetch
//! the current snapshot of the request the layer was added from, compare it
//! by the feature key, then apply it as one Undo step. Both reach the
//! network, so the policy asks first (`policy.download`).

use super::prelude::*;

const REFRESH_TESTS: &[&str] = &[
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
        id: "catalog.refresh.preview",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Job,
        summary: "Preview refreshing a layer added from the catalog: fetch the current snapshot of the same request (dataset, frozen area, clip, connection) as one cancellable network job (the add's stages up to clip_write, then compare) and compare it with the layer by its feature key: added, removed, differing (attributes, geometry), identical, ambiguous and unkeyed counts, schema differences with a proposed column mapping, the style and label SQL a dropped column would break, and the differing features (hand edits cannot be told from provider updates in this build: every differing feature is listed). Commits nothing; the preview is staged for catalog.refresh.apply. A layer without a feature key is refused; terrain and raster layers are M3.5 #318.",
        arguments: &[LAYER],
        result: ValueType::Object {
            doc: "RefreshPreview: refresh_id, job_id, layer_id, layer_name, revision, dataset_id, provider_id, from_release, to_release, same_release, plan_id, area, clip, destination, download_bytes, feature_key, counts {live_total, candidate_total, added, removed, changed, changed_attributes, changed_geometry, unchanged, ambiguous, unkeyed_live, unkeyed_candidate}, added[], removed[], ambiguous[] (keys, at most 50), changed[] ({key, geometry_changed, attributes[{column, live, candidate}]}), edits {detection: unknown, reason, candidates[], default: keep_mine}, schema {geometry_column, crs_from, crs_to, mapping[{from, to, data_type_from, data_type_to, kind: same|renamed|type_changed|dropped, evidence}], added[{name, data_type}]}, references[{column, where: style|labels, expression}], label_overrides {kept, lost[]}, blockers[{code, reason}], applicable, overrides {kept[], orphaned[], ambiguous[], geometry_changed[], previously_held[]} (feature overrides, each {layer_id, scope: layer|frame:<id>, frame_id, key, new_key (when a rowid key changes), override}: kept stay active; orphaned (feature gone), ambiguous (key names several features), and changed source paths are held back, inactive, for feature.override_conflict.set_resolution).",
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
        summary: "Refresh a layer added from the catalog as one Undo step, Refresh “<name>”: apply the staged preview refresh_id (or, without one, preview and apply in one job), keeping your values for differing features (keep_mine, the default) or taking the new release's (take_theirs). Matching is by the feature key only; ambiguous and unkeyed features are replaced. Renamed columns keep the layer's column name, so style and label SQL is never rewritten; label overrides follow their features; feature overrides whose key names one feature before and after stay, the others are held back, inactive, for feature.override_conflict.set_resolution. Refused when the document moved on since the preview (stale), or a column the style or labels use would go missing (missing_columns).",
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
                "What differing features get: your values (keep_mine, the default) or the new release's.",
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
