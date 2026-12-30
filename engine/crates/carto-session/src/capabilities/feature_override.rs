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

const BASE_HASH: Parameter = arg(
    "base_hash",
    ValueType::String,
    Unit::None,
    "SHA-256 of the source WKB returned by geometry.get.",
);
const REVISION: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Document revision at inspection.",
);
const DOCUMENT_ID: Parameter = arg(
    "document_id",
    ValueType::String,
    Unit::None,
    "Stable ID of the inspected document.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "feature.anchor.get",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Inspect,
        summary: "Locate a drawn feature and inspect its source and representation anchors.",
        arguments: &[arg(
            "request",
            ValueType::Json {
                schema: "representation.schema.json#/$defs/AnchorQuery",
            },
            Unit::None,
            "Surface and target in map view points or frame trim-page points. See the typed request for the coordinate and revision guards.",
        )],
        result: ValueType::Json {
            schema: "representation.schema.json#/$defs/AnchorSelection",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Database],
        cancellable: false,
        undoable: false,
        owner: "#904",
        tests: &["anchors_pick_and_move_the_drawn_road_without_changing_source"],
        bindings: Bindings {
            session: &["Session.feature_anchor_inspect"],
            ffi: &["Engine.feature_anchor_inspect"],
            cli: &["feature anchor inspect"],
            native: &["RepresentationAnchorEditor"],
        },
    },
    Capability {
        id: "feature.anchor.set",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Action,
        summary: "Move a representation anchor or restore its source path.",
        arguments: &[
            LAYER,
            KEY,
            DOCUMENT_ID,
            REVISION,
            BASE_HASH,
            opt(
                "drawing_token",
                ValueType::String,
                Unit::None,
                "For a named map scale, echo drawing.token from feature.anchor.get. Required for the exact reviewed generation and key.",
            ),
            arg(
                "surface",
                ValueType::Json {
                    schema: "representation.schema.json#/$defs/AnchorSurface",
                },
                Unit::None,
                "Map viewport in view points or layout frame in trim-page points.",
            ),
            arg(
                "action",
                ValueType::Json {
                    schema: "representation.schema.json#/$defs/AnchorAction",
                },
                Unit::None,
                "Move one displayed anchor with optional snapping, or reset this representation to its source.",
            ),
        ],
        result: ValueType::Json {
            schema: "representation.schema.json#/$defs/FeatureOverrideEdit",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::Database,
            Prerequisite::Unlocked,
        ],
        cancellable: false,
        undoable: true,
        owner: "#904",
        tests: &["anchors_pick_and_move_the_drawn_road_without_changing_source"],
        bindings: Bindings {
            session: &["Session.feature_anchor_edit"],
            ffi: &["Engine.feature_anchor_edit"],
            cli: &["feature anchor edit"],
            native: &["RepresentationAnchorEditor"],
        },
    },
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
    Capability {
        id: "feature.override_geometry.get",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Inspect,
        summary: "Inspect original source nodes, effective edited path and held geometry, with their CRS, key, source hash and revision.",
        arguments: &[LAYER, KEY, FRAME],
        result: ValueType::Json {
            schema: "representation.schema.json#/$defs/FeatureGeometryInspection",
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
        owner: "#902",
        tests: &[
            "controlled_geometry_inspect_edit_reset_and_stale_guard",
            "representation_geometry_is_source_linked_reversible_and_scoped",
            "native_geometry_transport_refuses_retired_admission_and_reopens_source_nodes",
            "cli_moves_road_representation_without_writing_the_source_geometry",
            "changed_source_geometry_is_held_and_reedited_atomically",
        ],
        bindings: Bindings {
            session: &[
                "Session.feature_geometry_get",
                "Session.feature_geometry_inspect_row",
            ],
            ffi: &[
                "Engine.feature_geometry_get",
                "Engine.feature_geometry_inspect_row",
            ],
            cli: &["feature override geometry get"],
            native: &["RepresentationGeometrySheet"],
        },
    },
    Capability {
        id: "feature.override_geometry.set",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Action,
        summary: "Replace the representation nodes of one feature in source coordinates. An accepted re-edit reconciles a changed-source conflict. Preserves the source row. Inspect first.",
        arguments: &[
            LAYER,
            KEY,
            FRAME,
            BASE_HASH,
            REVISION,
            DOCUMENT_ID,
            arg(
                "path",
                ValueType::Json {
                    schema: "representation.schema.json#/$defs/SourcePath",
                },
                Unit::None,
                "Planar, source-CRS GeoJSON geometry matching the source type.",
            ),
        ],
        result: ValueType::Json {
            schema: "representation.schema.json#/$defs/FeatureOverrideEdit",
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
        owner: "#902",
        tests: &[
            "controlled_geometry_inspect_edit_reset_and_stale_guard",
            "representation_geometry_is_source_linked_reversible_and_scoped",
            "native_geometry_transport_refuses_retired_admission_and_reopens_source_nodes",
            "cli_moves_road_representation_without_writing_the_source_geometry",
            "changed_source_geometry_is_held_and_reedited_atomically",
        ],
        bindings: Bindings {
            session: &["Session.feature_geometry_edit"],
            ffi: &["Engine.feature_geometry_edit"],
            cli: &["feature override geometry set"],
            native: &["RepresentationGeometrySheet"],
        },
    },
    Capability {
        id: "feature.override_geometry.remove",
        version: 1,
        domain: Domain::Feature,
        kind: Kind::Action,
        summary: "Reset only the representation nodes in this scope, preserving any appearance overrides. Inspect first.",
        arguments: &[LAYER, KEY, FRAME, BASE_HASH, REVISION, DOCUMENT_ID],
        result: ValueType::Json {
            schema: "representation.schema.json#/$defs/FeatureOverrideEdit",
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
        owner: "#902",
        tests: &[
            "controlled_geometry_inspect_edit_reset_and_stale_guard",
            "representation_geometry_is_source_linked_reversible_and_scoped",
            "native_geometry_transport_refuses_retired_admission_and_reopens_source_nodes",
            "cli_moves_road_representation_without_writing_the_source_geometry",
            "changed_source_geometry_is_held_and_reedited_atomically",
        ],
        bindings: Bindings {
            session: &["Session.feature_geometry_edit"],
            ffi: &["Engine.feature_geometry_edit"],
            cli: &["feature override geometry reset"],
            native: &["RepresentationGeometrySheet"],
        },
    },
];
