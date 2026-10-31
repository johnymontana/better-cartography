//! Per-feature overrides (#876): one feature of a vector layer recoloured,
//! hidden or its symbol moved by a distance in points, layer-wide or in one
//! map frame, without changing its geometry. Keys are the layer's catalog
//! feature key (NE_ID for Natural Earth) or, without one, its rowid. ADR
//! 0012's verbs have no `reset`: removing an override is
//! `feature.override.remove`.

use super::prelude::*;

const KEY: Parameter = arg(
    "key",
    ValueType::String,
    Unit::None,
    "The feature's key: the value, as text, of the layer's feature key column (feature.override.get reports it as key_column), or its rowid when the layer has none.",
);

const FRAME: Parameter = opt(
    "frame_id",
    ValueType::String,
    Unit::None,
    "A map frame's artwork id (a UUID): the override applies in that frame only, over the layer-wide one. Layer-wide when omitted.",
);

const TESTS: &[&str] = &[
    "feature_override_adapters_match_session_and_one_history_step",
    "feature_override_rows_report_missing_targets_locks_and_bad_keys",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "feature.override.get",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Inspect,
        summary: "One feature's effective fill, stroke, hidden and offset_pt, each with its origin (frame, layer or rule), in the layer-wide scope or in one map frame; with its key column, rowid, the rule that draws it and the scale that rule was resolved at, and warnings (a rowid key, a key that names no feature now).",
        arguments: &[LAYER, KEY, FRAME],
        result: ValueType::Object {
            doc: "FeatureOverrideReport: layer_id, key, key_column, scope (layer or frame:<id>), rowid, rule, scale_denominator, fields {fill, stroke, hidden, offset_pt: {value, origin}}, warnings.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::Database,
            Prerequisite::VectorLayer,
        ],
        cancellable: false,
        undoable: false,
        owner: "#876",
        tests: &["feature_override_get_matches_session"],
        bindings: Bindings {
            session: &["Session.feature_override_get"],
            ffi: &["Engine.feature_override_get"],
            cli: &["feature override get"],
            native: &[],
        },
    },
    Capability {
        id: "feature.override.list",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Inspect,
        summary: "A vector layer's stored feature overrides, layer-wide first and then each map frame's, in key order, with the key column they are keyed by.",
        arguments: &[LAYER],
        result: ValueType::Object {
            doc: "FeatureOverrideList: layer_id, key_column, overrides [{scope, key, override}].",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#876",
        tests: &["feature_override_list_matches_session"],
        bindings: Bindings {
            session: &["Session.feature_override_list"],
            ffi: &["Engine.feature_override_list"],
            cli: &["feature override list"],
            native: &[],
        },
    },
    Capability {
        id: "feature.override.set",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Action,
        summary: "Recolour one feature, hide it or move its symbol (not its label) by offset_pt, layer-wide or in one map frame, as one undo step, after its rule is resolved; its source row and geometry are unchanged. Given fields are set, those in clear go back to the rule's, the rest are kept. The key must name exactly one feature; tile layers have no keys; a layer holds at most 10000 overrides over every scope; a locked layer or frame refuses. Unchanged when nothing changes.",
        arguments: &[
            LAYER,
            KEY,
            FRAME,
            opt(
                "fill",
                ValueType::Color,
                Unit::None,
                "The colour of the feature's fills, hatches and marker fills.",
            ),
            opt(
                "stroke",
                ValueType::Color,
                Unit::None,
                "The colour of its strokes and marker outlines.",
            ),
            opt(
                "hidden",
                ValueType::Boolean,
                Unit::None,
                "Draw neither its symbol nor its label.",
            ),
            opt(
                "offset_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[dx, dy]: move its symbol by dx points right and dy points down, each at most 14400 in magnitude.",
            ),
            opt(
                "clear",
                ValueType::Array {
                    of: &ValueType::Enum {
                        values: &["fill", "stroke", "hidden", "offset_pt"],
                    },
                },
                Unit::None,
                "Fields to put back to the rule's value.",
            ),
        ],
        result: ValueType::Object {
            doc: "FeatureOverrideEdit: changed, layer_id, key, key_column, scope, override (null when none), warnings.",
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
        owner: "#876",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.feature_override_set"],
            ffi: &["Engine.feature_override_set"],
            cli: &["feature override set"],
            native: &[],
        },
    },
    Capability {
        id: "feature.override.remove",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Action,
        summary: "Remove one feature's override in the layer-wide scope or one map frame, as one undo step: it draws with its rule's colours again (in a frame, under the layer-wide override). A stored override can be removed after its frame is deleted or its key column has left the table. A locked layer or frame refuses. Unchanged when it has none.",
        arguments: &[LAYER, KEY, FRAME],
        result: ValueType::Object {
            doc: "FeatureOverrideEdit: changed, layer_id, key, key_column, scope, override (null), warnings.",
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
        owner: "#876",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.feature_override_remove"],
            ffi: &["Engine.feature_override_remove"],
            cli: &["feature override remove"],
            native: &[],
        },
    },
];
