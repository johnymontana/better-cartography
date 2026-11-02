//! Inspect or declare a ground-visibility analysis, without calculating it.
use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.visibility.get",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Inspect the saved visibility declaration, or the proposed Montana atlas preset for a document without one. Includes physical units, planned scenario and grid definitions, whether calculation is available, and the document revision.",
        arguments: &[],
        result: ValueType::Json {
            schema: "visibility.schema.json#/$defs/VisibilityInspection",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#990",
        tests: &["inspect_and_declare_visibility_through_controlled_tools"],
        bindings: Bindings {
            session: &["Session.visibility_settings"],
            ffi: &["Engine.visibility_settings"],
            cli: &["visibility show"],
            native: &[
                "MapDocument.showVisibilitySettings",
                "VisibilitySettingsSheet",
            ],
        },
    },
    Capability {
        id: "terrain.visibility.set",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Declare or change the observer fallback and target heights, maximum sightline distance and curvature coefficient as one Undo step. Inspect first. Only the declaration is saved; this action does not calculate coverage.",
        arguments: &[
            arg(
                "assumptions",
                ValueType::Json {
                    schema: "visibility.schema.json#/$defs/VisibilityAssumptions",
                },
                Unit::None,
                "Complete set of sightline assumptions, all distances in metres. Explicit null observer_height_m requires sourced observer heights.",
            ),
            arg(
                "expected_revision",
                ValueType::Integer,
                Unit::Revision,
                "Document revision returned by terrain.visibility.get.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#990",
        tests: &[
            "inspect_and_declare_visibility_through_controlled_tools",
            "visibility_settings_reject_invalid_stale_and_locked_edits",
        ],
        bindings: Bindings {
            session: &["Session.set_visibility_settings"],
            ffi: &["Engine.set_visibility_settings"],
            cli: &["visibility set"],
            native: &["VisibilitySettingsSheet"],
        },
    },
];
