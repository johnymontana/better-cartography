use super::prelude::*;
const SCENE: Parameter = arg(
    "scene_id",
    ValueType::String,
    Unit::None,
    "Stable scene UUID.",
);
const CHOICE: Parameter = arg(
    "request",
    ValueType::Object {
        doc: "feature_id and optionally suppress or replacement {layer_id,key_column,key}.",
    },
    Unit::None,
    "Check the original feature, choose a new key explicitly or suppress without dropping the anchor.",
);
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene_feature.get_match",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Review a potentially changed key, geometry and anchor without changing the project.",
        arguments: &[SCENE, CHOICE],
        result: ValueType::Object {
            doc: "Review signature, revision, status, message, anchor, candidate location, views and whether the choice can be applied.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1286",
        tests: &["repair_preserves_identity_and_manual_intent"],
        bindings: Bindings {
            session: &["Session.review_scene_repair"],
            ffi: &["Engine.review_scene_repair"],
            cli: &["scene repair review"],
            native: &["StudioFeatureRepair"],
        },
    },
    Capability {
        id: "terrain.scene_feature.set_link",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Apply a reviewed replacement or suppression. Keep world anchors and height settings.",
        arguments: &[
            SCENE,
            CHOICE,
            arg(
                "signature",
                ValueType::String,
                Unit::None,
                "Exact review signature from terrain.scene_feature.get_match.",
            ),
            arg(
                "expected_revision",
                ValueType::Integer,
                Unit::Revision,
                "Reviewed document revision.",
            ),
        ],
        result: ValueType::Object {
            doc: "Changed flag and document revision.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#1286",
        tests: &["repair_preserves_identity_and_manual_intent"],
        bindings: Bindings {
            session: &["Session.apply_scene_repair"],
            ffi: &["Engine.apply_scene_repair"],
            cli: &["scene repair apply"],
            native: &["StudioFeatureRepair"],
        },
    },
];
