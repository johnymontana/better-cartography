//! Finite vector extracts share the document's revision and history (#432).
use super::prelude::*;

const TESTS: &[&str] = &[
    "derived_extract_round_trip_through_the_registry",
    "repair_preview_preserves_attributes_and_originals",
    "vector_tools_through_the_registry",
    "measurement_tools_through_the_registry",
    "spatial_join_through_the_registry",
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
    "Source UUID, unique text or integer key column, selected keys (null for all), name and optional replacement UUID. Choose a repair, extract or typed projected process. Use a comparison, merge, clip, intersect, difference, dissolve or by_location with a named primary-to-secondary predicate and extract, one_to_many or summary output. Choose a second layer and key, field prefix or aggregates, and whether to keep unmatched rows. For fixed, field or arithmetic buffers, length/area, nearest distance or nearest_join set full precision and units. Nearest requires planar method, projected EPSG and optional inclusive maximum. Equal distances use the first text key for attributes and retain all tied keys.",
)];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "data.projection.describe",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Suggest a local projected CRS for the complete source extent, including the sampled scale error. Review and set processing_epsg explicitly before processing.",
        arguments: &[
            LAYER,
            arg(
                "key_column",
                ValueType::String,
                Unit::None,
                "Unique non-null text or integer key column on the source.",
            ),
        ],
        result: ValueType::Json {
            schema: "derived.schema.json#/$defs/SpatialProjection",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#444",
        tests: &["measurement_tools_through_the_registry"],
        bindings: Bindings {
            session: &["Session.suggest_spatial_crs"],
            ffi: &["Engine.suggest_spatial_crs"],
            cli: &["derived projection"],
            native: &["DerivedVectorRecipeModel.suggestProjection"],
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
        summary: "List saved vector processing results with their result layer IDs, source snapshots, stale state, row counts and reusable rerun requests.",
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
        summary: "Estimate a vector operation, extract or geometry repair before running it. Report source rows, output limits, coordinate system and columns.",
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
        summary: "Preview a projected vector operation, keyed extract, geometry repair or rerun without changing the map. Review selected primary keys, match counts, excluded nulls, ties, geometry changes, snapshot, output fields, affected overrides and conflicts. Discard the report to keep the current layer.",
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
                "DerivedVectorRecipeModel.selectMatches",
                "DerivedVectorRecipeModel.discard",
            ],
        },
    },
    Capability {
        id: "data.derived.apply",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Action,
        summary: "Recheck the complete reviewed vector result, then add or replace one layer in a single Undo step. Refuse stale reports, conflicting manual edits and locked destinations.",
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
