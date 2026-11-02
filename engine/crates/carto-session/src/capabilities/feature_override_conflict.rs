//! Feature overrides a source refresh held back (#883): a refresh keeps an
//! override whose key names one feature before and after, and holds back,
//! inactive, one whose feature is gone (orphaned) or whose key names
//! several features (ambiguous). These rows list them and resolve each:
//! keep, relink or reset (board 16's vocabulary).

use super::prelude::*;

const TESTS: &[&str] = &[
    "feature_override_conflict_adapters_match_session_and_one_history_step",
    "feature_override_conflict_rows_report_missing_conflicts_locks_and_bad_keys",
    "refresh_holds_back_orphaned_and_ambiguous_feature_overrides_in_one_undo_step",
    "refresh_feature_override_conflicts_resolve_save_and_reopen",
    "keep_relink_and_reset_undo_and_redo_exactly",
    "feature_override_conflict_ffi_round_trips_engine_json",
    "catalog_cli_refresh_reports_feature_override_conflicts_and_resolves_them",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "feature.override_conflict.list",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Inspect,
        summary: "A vector layer's feature overrides a source refresh held back, in the order they arose: each with its scope (layer or frame:<id>), key, reason (orphaned: its feature is gone; ambiguous: its key names several features), the release it was made against, the override and whether it was kept. Held-back overrides draw nothing until relinked.",
        arguments: &[LAYER],
        result: ValueType::Object {
            doc: "FeatureOverrideConflictList: layer_id, key_column, conflicts [{scope, frame_id, key, reason: orphaned|ambiguous, from_release, override, kept}].",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#883",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.feature_override_conflicts"],
            ffi: &["Engine.feature_override_conflicts"],
            cli: &["feature override conflicts"],
            native: &[],
        },
    },
    Capability {
        id: "feature.override_conflict.set_resolution",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Action,
        summary: "Resolve one feature override a refresh held back, in the layer-wide scope or one map frame, as one undo step: keep it (left inactive, the decision recorded; unchanged when already kept), relink it to key `to` in the same scope, where it draws again (`to` must name exactly one feature and have no override there yet), or reset it (delete it). A held path requires feature.override_geometry.set against current source nodes. A locked layer or frame refuses.",
        arguments: &[
            LAYER,
            arg(
                "key",
                ValueType::String,
                Unit::None,
                "The held-back override's key, as feature.override_conflict.list lists it.",
            ),
            opt(
                "frame_id",
                ValueType::String,
                Unit::None,
                "The map frame's artwork id of a frame-local override; layer-wide when omitted.",
            ),
            arg(
                "action",
                ValueType::Enum {
                    values: &["keep", "relink", "reset"],
                },
                Unit::None,
                "keep, relink or reset.",
            ),
            opt(
                "to",
                ValueType::String,
                Unit::None,
                "For relink: the key of the feature the override applies to now.",
            ),
        ],
        result: ValueType::Object {
            doc: "FeatureOverrideResolveEdit: changed, layer_id, scope, key, action, conflict (the kept conflict; null once relinked or reset), relinked_to, override (now active under relinked_to), warnings.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::Database,
            Prerequisite::VectorLayer,
            Prerequisite::Unlocked,
        ],
        cancellable: false,
        undoable: true,
        owner: "#883",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.feature_override_resolve"],
            ffi: &["Engine.feature_override_resolve"],
            cli: &["feature override resolve"],
            native: &[],
        },
    },
];
