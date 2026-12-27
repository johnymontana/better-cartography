//! Finite vector extracts share the document's revision and history (#432).
use super::prelude::*;

const TESTS: &[&str] = &[
    "derived_extract_round_trip_through_the_registry",
    "repair_preview_preserves_attributes_and_originals",
    "vector_tools_through_the_registry",
    "raster_samples_through_the_registry",
    "sampled_attributes_preserve_keys_and_detect_stale_inputs",
    "projected_overlays_preserve_parent_keys_and_exact_attributes",
    "extraction_retries_reopens_and_undoes",
    "cancelled_or_stale_preparation_keeps_the_project",
];

const REQUEST: &[Parameter] = &[arg(
    "request",
    ValueType::Json {
        schema: "derived.schema.json#/$defs/DerivedRequest",
    },
    Unit::None,
    "Source layer UUID, unique non-null text or integer key column, selected keys (null for all), output name, optional point sample (raster layer UUID, one-based band, nearest or bilinear sampling, preserve or apply scaling, prefix, reject or suffix collisions), repair flag (MakeValid Linework) or typed process (extract with field comparison, same-schema merge, clip, intersect, difference or dissolve with named aggregates), and optional result UUID to replace.",
)];

pub(super) const ROWS: &[Capability] = &[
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
        summary: "List saved vector processing results with their result layer IDs, vector and raster source checks, stale state, row counts and reusable rerun requests.",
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
        summary: "Estimate point sampling, a vector operation, extract or geometry repair before running it. Report source rows, output limits, coordinate system and columns.",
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
        summary: "Preview raster values and missing reasons for up to 4096 keyed points, a projected vector operation, keyed extract, geometry repair or rerun without changing the map. Review geometry changes, snapshot, counts, schema changes, affected overrides and conflicts. Discard the report to keep the current layer.",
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
        summary: "Recheck the reviewed result and any sampled raster, then add or replace one layer in a single Undo step. Refuse stale reports, conflicting manual edits and locked destinations.",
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
