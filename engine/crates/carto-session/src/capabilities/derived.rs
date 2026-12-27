//! Finite vector extracts share the document's revision and history (#432).
use super::prelude::*;

const TESTS: &[&str] = &[
    "derived_extract_round_trip_through_the_registry",
    "repair_preview_preserves_attributes_and_originals",
    "extraction_retries_reopens_and_undoes",
    "cancelled_or_stale_preparation_keeps_the_project",
];

const REQUEST: &[Parameter] = &[arg(
    "request",
    ValueType::Json {
        schema: "derived.schema.json#/$defs/DerivedRequest",
    },
    Unit::None,
    "Source layer UUID, unique non-null text or integer key column, selected keys (null for all), output name optional repair flag (MakeValid Linework), and optional result UUID to replace.",
)];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "data.editable.get",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Inspect local features in native XY, their stable identities, attribute schema, parent and source keys, CRS units, fitted canvas, base snapshot and pending differences from refreshed source data.",
        arguments: &[LAYER],
        result: ValueType::Json {
            schema: "editable.schema.json#/$defs/EditInspection",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#446",
        tests: &[
            "geographic_edit_review_uses_stable_ids_across_history_and_refresh",
            "geographic_edits_preserve_all_versions_and_validate_shapes",
            "snapping_respects_targets_and_units",
            "geographic_vertices_split_and_polygon_union_keep_lineage",
        ],
        bindings: Bindings {
            session: &["Session.capture_editable", "Session.editable_get"],
            ffi: &[
                "Engine.prepare_editable",
                "EditableJob.run",
                "EditableJob.cancel",
            ],
            cli: &["capability invoke"],
            native: &[
                "MapDocument.showGeographicFeatures",
                "GeographicEditInspector",
                "GeographicEditModel",
                "GeographicEditCanvas",
            ],
        },
    },
    Capability {
        id: "data.editable.preview",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Review a local fork, create, delete, split, merge, attribute, vertex, ring, multipart, snapped move, shared node or source resolution. Review changed features before applying.",
        arguments: &[
            LAYER,
            arg(
                "request",
                ValueType::Json {
                    schema: "editable.schema.json#/$defs/EditRequest",
                },
                Unit::None,
                "Expected document revision and one typed edit. Fork and resolve use source keys. Adjust uses feature UUIDs, source XY or fitted points, optional shared neighbor, explicit snap targets and tolerance in screen points or projected metres.",
            ),
        ],
        result: ValueType::Json {
            schema: "editable.schema.json#/$defs/EditPreview",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#446",
        tests: &[
            "geographic_edit_review_uses_stable_ids_across_history_and_refresh",
            "geographic_edits_preserve_all_versions_and_validate_shapes",
            "snapping_respects_targets_and_units",
            "geographic_vertices_split_and_polygon_union_keep_lineage",
        ],
        bindings: Bindings {
            session: &["Session.editable_preview"],
            ffi: &[
                "Engine.prepare_editable",
                "EditableJob.run",
                "EditableJob.cancel",
            ],
            cli: &["capability invoke"],
            native: &[
                "GeographicEditInspector",
                "GeographicEditModel",
                "GeographicEditCanvas",
            ],
        },
    },
    Capability {
        id: "data.editable.apply",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Action,
        summary: "Apply the unchanged geographic edit review as a single undo step on an editable local copy. No changes are written to the original provider.",
        arguments: &[
            LAYER,
            arg(
                "review",
                ValueType::Json {
                    schema: "editable.schema.json#/$defs/EditReview",
                },
                Unit::None,
                "Exact review from data.editable.preview for this layer, document and revision.",
            ),
        ],
        result: ValueType::Json {
            schema: "editable.schema.json#/$defs/EditResult",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: true,
        owner: "#446",
        tests: &[
            "geographic_edit_review_uses_stable_ids_across_history_and_refresh",
            "geographic_edits_preserve_all_versions_and_validate_shapes",
            "snapping_respects_targets_and_units",
            "geographic_vertices_split_and_polygon_union_keep_lineage",
        ],
        bindings: Bindings {
            session: &["Session.editable_apply", "Session.insert_editable"],
            ffi: &["Engine.commit_editable_native"],
            cli: &["capability invoke"],
            native: &[
                "GeographicEditInspector",
                "GeographicEditModel",
                "GeographicEditCanvas",
            ],
        },
    },
    Capability {
        id: "data.geometry.check",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Check keyed feature validity and duplicate coordinates. Optionally inspect shared polygon edges, overlaps and narrow gaps. Does not infer network connectivity.",
        arguments: &[arg(
            "request",
            ValueType::Json {
                schema: "derived.schema.json#/$defs/GeometryCheckRequest",
            },
            Unit::None,
            "Source layer UUID and stable key column. Null coverage_tolerance skips polygon coverage. Set zero for edge agreement or a positive gap width in raw layer coordinates.",
        )],
        result: ValueType::Json {
            schema: "derived.schema.json#/$defs/GeometryCheckReport",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#442",
        tests: &[
            "geometry_check_through_the_registry",
            "coverage_distinguishes_gaps_overlaps_and_contacts",
        ],
        bindings: Bindings {
            session: &[
                "Session.geometry_check",
                "Session.geometry_check_with_cancel",
                "Session.capture_geometry",
            ],
            ffi: &[
                "Engine.prepare_geometry_check",
                "GeometryCheckJob.run",
                "GeometryCheckJob.cancel",
            ],
            cli: &["derived check"],
            native: &["DerivedVectorRecipeModel.checkGeometry"],
        },
    },
    Capability {
        id: "data.derived.list",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "List saved vector extracts and geometry repairs with their result layer IDs, source snapshots, stale state, row counts and reusable rerun requests.",
        arguments: &[],
        result: ValueType::Array {
            of: &ValueType::Json {
                schema: "derived.schema.json#/$defs/DerivedStatus",
            },
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#432",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.derived_list"],
            ffi: &["Engine.derived_results"],
            cli: &["derived list"],
            native: &["DerivedVectorRecipeModel.refresh"],
        },
    },
    Capability {
        id: "data.derived.describe",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Estimate a vector extract or geometry repair before running it. Report source rows, output limits, coordinate system and columns.",
        arguments: REQUEST,
        result: ValueType::Json {
            schema: "derived.schema.json#/$defs/DerivedEstimate",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#432",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.derived_estimate"],
            ffi: &["Engine.estimate_derived_result"],
            cli: &["derived estimate"],
            native: &["DerivedVectorRecipeModel.estimate"],
        },
    },
    Capability {
        id: "data.derived.preview",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Preview a keyed extract, geometry repair or rerun without changing the map. Review geometry changes, snapshot, counts, schema changes, affected overrides and conflicts. Discard the report to keep the current layer.",
        arguments: REQUEST,
        result: ValueType::Json {
            schema: "derived.schema.json#/$defs/DerivedReport",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#432",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.capture_derived",
                "Session.derived_prepare",
                "Session.derived_prepare_with_cancel",
            ],
            ffi: &[
                "Engine.prepare_derived_result",
                "DerivedResultJob.run",
                "DerivedResultJob.cancel",
            ],
            cli: &["derived preview"],
            native: &[
                "DerivedVectorRecipeModel.run",
                "DerivedVectorRecipeModel.discard",
            ],
        },
    },
    Capability {
        id: "data.derived.apply",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Action,
        summary: "Recheck the complete reviewed vector extract or geometry repair, then add or replace one layer in a single Undo step. Refuse stale reports, conflicting manual edits and locked destinations.",
        arguments: &[arg(
            "report",
            ValueType::Json {
                schema: "derived.schema.json#/$defs/DerivedReport",
            },
            Unit::None,
            "Complete report from data.derived.preview, including the stable operation ID.",
        )],
        result: ValueType::Json {
            schema: "derived.schema.json#/$defs/DerivedResult",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#432",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.derived_apply",
                "Session.derived_apply_with_cancel",
                "Session.insert_derived",
            ],
            ffi: &["Engine.commit_derived_result_native"],
            cli: &["derived apply"],
            native: &["DerivedVectorRecipeModel.apply"],
        },
    },
];
