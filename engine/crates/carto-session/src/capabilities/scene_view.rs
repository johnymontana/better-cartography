//! View edits require the same revision as the reviewed consumer list.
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
    "A distinct name in the scene.",
);
const POSE: Parameter = arg(
    "pose",
    ValueType::Json {
        schema: "project.schema.json#/$defs/ScenePose",
    },
    Unit::None,
    "Orthographic camera in grid metres and degrees, optional crop and color visibility.",
);
const REV: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Document revision from terrain.scene_view.list.",
);
const LOCKED: Parameter = arg(
    "locked",
    ValueType::Boolean,
    Unit::None,
    "True to lock. An assistant cannot change locks.",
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
            doc: "Current revision, saved poses and dependent consumers by stable ID.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#1278",
        tests: &["saved_views_check_history_permissions_and_consumers"],
        bindings: Bindings {
            session: &["Session.edit_scene_view"],
            ffi: &["Engine.edit_scene_view"],
            cli,
            native: &["StudioSavedViews"],
        },
    }
}

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene_view.list",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "List saved views, locks, reset destination and consumers without changing the camera.",
        arguments: &[SCENE],
        result: ValueType::Object {
            doc: "Document revision, scene crop, saved views and consumers by UUID.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1278",
        tests: &["saved_views_check_history_permissions_and_consumers"],
        bindings: Bindings {
            session: &["Session.scene_views"],
            ffi: &["Engine.scene_views"],
            cli: &["scene view list"],
            native: &["StudioSavedViews"],
        },
    },
    edit(
        "terrain.scene_view.save",
        "Save a new named view. The first becomes the Reset Camera destination.",
        &[SCENE, NAME, POSE, REV],
        &["scene view save"],
    ),
    edit(
        "terrain.scene_view.add_copy",
        "Duplicate a saved pose with a new view UUID and independent reset history.",
        &[SCENE, VIEW, NAME, REV],
        &["scene view duplicate"],
    ),
    edit(
        "terrain.scene_view.rename",
        "Rename a saved view without changing its camera.",
        &[SCENE, VIEW, NAME, REV],
        &["scene view rename"],
    ),
    edit(
        "terrain.scene_view.set",
        "Update one unlocked view after reviewing its consumers.",
        &[SCENE, VIEW, POSE, REV],
        &["scene view update"],
    ),
    edit(
        "terrain.scene_view.revert",
        "Restore the original saved camera, crop and visibility.",
        &[SCENE, VIEW, REV],
        &["scene view reset"],
    ),
    edit(
        "terrain.scene_view.set_default",
        "Select a saved view for Reset Camera.",
        &[SCENE, VIEW, REV],
        &["scene view default"],
    ),
    edit(
        "terrain.scene_view.set_lock",
        "Explicit author action to lock or unlock a view. Unavailable to the assistant.",
        &[SCENE, VIEW, LOCKED, REV],
        &["scene view lock"],
    ),
];
