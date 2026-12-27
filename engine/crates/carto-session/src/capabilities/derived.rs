//! Finite vector extracts share the document's revision and history (#432).
use super::prelude::*;

const TESTS: &[&str] = &[
    "derived_extract_round_trip_through_the_registry",
    "extraction_retries_reopens_and_undoes",
    "cancelled_or_stale_preparation_keeps_the_project",
];

const REQUEST: &[Parameter] = &[arg(
    "request",
    ValueType::Json {
        schema: "derived.schema.json#/$defs/DerivedRequest",
    },
    Unit::None,
    "Source layer UUID, unique non-null text or integer key column, selected keys (null for all), output name and optional result UUID to replace.",
)];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "data.derived.list",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "List saved vector extracts with their result layer IDs, source snapshots, stale state, row counts and reusable rerun requests.",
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
        summary: "Estimate a vector extract before running it. Report source rows, output limits, coordinate system and columns.",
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
        summary: "Preview a keyed extract or rerun without changing the map. Review snapshot, counts, schema changes, affected overrides and conflicts. Discard the report to keep the current layer.",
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
        summary: "Recheck the complete reviewed vector extract, then add or replace one layer in a single Undo step. Refuse stale reports, conflicting manual edits and locked destinations.",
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
