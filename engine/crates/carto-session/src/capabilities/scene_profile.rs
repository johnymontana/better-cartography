//! Reversible publishing intent stays separate from artifact access.
use super::prelude::*;
const SCENE: Parameter = arg(
    "scene_id",
    ValueType::String,
    Unit::None,
    "Scene UUID from terrain.scene.list.",
);
const REV: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Document revision from terrain.scene_profile.list.",
);
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene_profile.list",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Review this scene’s publishing profiles, layer choices, settings, dependencies and stale inputs.",
        arguments: &[SCENE],
        result: ValueType::Object {
            doc: "Scene UUID, revision, clip, layers and profiles with review status.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1297",
        tests: &["profile_choices_are_reversible"],
        bindings: Bindings {
            session: &["Session.scene_profiles"],
            ffi: &["Engine.scene_profiles"],
            cli: &["scene profile list"],
            native: &["StudioSceneProfiles"],
        },
    },
    Capability {
        id: "terrain.scene_profile.check",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Check a saved profile’s inputs without writing files. Stale settings require author review.",
        arguments: &[
            SCENE,
            arg(
                "profile_id",
                ValueType::String,
                Unit::None,
                "Profile UUID from terrain.scene_profile.list.",
            ),
            REV,
        ],
        result: ValueType::Object {
            doc: "Saved profile, resolved dependency fingerprint, optional pose and dependency labels.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1297",
        tests: &["profile_choices_are_reversible"],
        bindings: Bindings {
            session: &["Session.resolve_scene_profile"],
            ffi: &["Engine.scene_profiles"],
            cli: &["scene profile validate"],
            native: &["StudioSceneProfiles"],
        },
    },
    Capability {
        id: "terrain.scene_profile.set",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Create, update, duplicate or delete a profile. Changes intent only, never writes an artifact.",
        arguments: &[
            SCENE,
            arg(
                "edit",
                ValueType::Object {
                    doc: "action create or update with name and version 1 settings (target, units, optional size and view_id, clip, height_factor, pivot_m, quality, byte_limit, triangle_limit, layers). duplicate needs name. All actions except create require id.",
                },
                Unit::None,
                "Profile edit with reviewed settings.",
            ),
            REV,
        ],
        result: ValueType::Object {
            doc: "Affected profile UUID and new revision. Null ID after deletion or no change.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#1297",
        tests: &["profile_choices_are_reversible"],
        bindings: Bindings {
            session: &["Session.edit_scene_profile"],
            ffi: &["Engine.edit_scene_profile"],
            cli: &[
                "scene profile create",
                "scene profile update",
                "scene profile duplicate",
                "scene profile delete",
            ],
            native: &["StudioSceneProfiles"],
        },
    },
];
