use super::prelude::*;
const SCENE: Parameter = arg(
    "scene_id",
    ValueType::String,
    Unit::None,
    "Scene UUID from terrain.scene.list.",
);
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene.list_features",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Inspect explicit scene objects, their stable source keys, elevation modes, draw order and candidate tables.",
        arguments: &[SCENE],
        result: ValueType::Object {
            doc: "Current document revision, project table candidates and selected features in scene order.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1283",
        tests: &["scene_features_reject_ambiguous_keys_and_retain_identity"],
        bindings: Bindings {
            session: &["Session.scene_features"],
            ffi: &["Engine.scene_features"],
            cli: &["scene feature list"],
            native: &["StudioSceneFeatures"],
        },
    },
    Capability {
        id: "terrain.scene.set_feature",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Add, move, hide, remove or change the height of a keyed object without editing the plan map.",
        arguments: &[
            SCENE,
            arg(
                "edit",
                ValueType::Object {
                    doc: "action=add requires layer_id, key_column, key and height. Other actions use feature_id with visible (visible boolean), height (height object), move (index, zero based) or remove. Height mode is ground, relative or absolute. Supply metres for the latter two.",
                },
                Unit::None,
                "One scene feature edit.",
            ),
            arg(
                "expected_revision",
                ValueType::Integer,
                Unit::Revision,
                "Document revision from terrain.scene.list_features.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#1283",
        tests: &["scene_features_reject_ambiguous_keys_and_retain_identity"],
        bindings: Bindings {
            session: &["Session.edit_scene_feature"],
            ffi: &["Engine.edit_scene_feature"],
            cli: &["scene feature edit"],
            native: &["StudioSceneFeatures"],
        },
    },
];
