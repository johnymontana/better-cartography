//! Scene operations require the same revision as the reviewed consumer list.
use super::prelude::*;

const SCENE: Parameter = arg(
    "scene_id",
    ValueType::String,
    Unit::None,
    "Scene UUID from terrain.scene.list.",
);
const VIEW: Parameter = arg(
    "view_id",
    ValueType::String,
    Unit::None,
    "Saved view UUID from terrain.scene_view.list.",
);
const NAME: Parameter = arg(
    "name",
    ValueType::String,
    Unit::None,
    "A distinct scene name.",
);
const REV: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Document revision from terrain.scene.list_references.",
);
const fn edit(
    id: &'static str,
    summary: &'static str,
    arguments: &'static [Parameter],
    cli: &'static [&'static str],
) -> Capability {
    Capability {
        id,
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary,
        arguments,
        result: ValueType::Object {
            doc: "Current revision and affected scene UUID, null on removal.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#1279",
        tests: &["scene_links_guard_selected_consumers_and_undo"],
        bindings: Bindings {
            session: &["Session.change_scene_links"],
            ffi: &["Engine.change_scene_links"],
            cli,
            native: &["StudioSceneLinks"],
        },
    }
}

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene.list_references",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Inspect terrain consumers and replacement candidates before changing scene links.",
        arguments: &[SCENE],
        result: ValueType::Object {
            doc: "Document revision, scene, bound terrain, users and compatible replacement layers.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1279",
        tests: &["scene_links_guard_selected_consumers_and_undo"],
        bindings: Bindings {
            session: &["Session.scene_references"],
            ffi: &["Engine.scene_references"],
            cli: &["scene links list"],
            native: &["StudioSceneLinks"],
        },
    },
    edit(
        "terrain.scene.add_copy",
        "Duplicate one scene and all its views with fresh UUIDs, sharing terrain.",
        &[SCENE, NAME, REV],
        &["scene links duplicate"],
    ),
    edit(
        "terrain.scene.remove",
        "Remove a scene and its unlocked views without deleting any terrain assets.",
        &[SCENE, REV],
        &["scene links delete"],
    ),
    edit(
        "terrain.scene.set_surface",
        "Rebind only this scene to a compatible prepared terrain layer.",
        &[SCENE, LAYER, REV],
        &["scene links rebind"],
    ),
    edit(
        "terrain.scene_view.remove",
        "Remove one unlocked view and replace its reset link if needed.",
        &[
            SCENE,
            VIEW,
            opt(
                "replacement",
                ValueType::String,
                Unit::None,
                "Other view UUID in this scene, required only when deleting the default with views remaining.",
            ),
            REV,
        ],
        &["scene links remove-view"],
    ),
];
