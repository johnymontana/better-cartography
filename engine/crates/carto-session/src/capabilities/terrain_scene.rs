//! Named 3D scenes can be edited before a project has any pages.
use super::prelude::*;

const NAME: Parameter = arg(
    "name",
    ValueType::String,
    Unit::None,
    "A nonempty scene name.",
);
const REVISION: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Document revision returned by terrain.scene.list.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene.get_surface",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Job,
        summary: "Inspect verified local elevation and gaps. With x and y read a single native cell, otherwise summarize bounded preview samples. Host Stop cancels the read.",
        arguments: &[
            arg(
                "scene_id",
                ValueType::String,
                Unit::None,
                "Scene UUID from terrain.scene.list.",
            ),
            opt(
                "x",
                ValueType::Integer,
                Unit::Pixels,
                "Absolute zero-based column in the source processing grid. Supply y too.",
            ),
            opt(
                "y",
                ValueType::Integer,
                Unit::Pixels,
                "Absolute zero-based row from the north. Supply x too.",
            ),
            REVISION,
        ],
        result: ValueType::Object {
            doc: "Job ID, grid spacing, coverage, physical elevation range in metres and datum. A gap has no elevation. Replays return the original job record.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: true,
        undoable: false,
        owner: "#1271",
        tests: &["controlled_scene_surface_reads_a_cell_without_editing"],
        bindings: Bindings {
            session: &[
                "Session.snapshot_scene_surface",
                "Session.finish_scene_surface",
                "Session.inspect_scene_surface",
            ],
            ffi: &[
                "Engine.read_scene_surface",
                "SceneSurfaceRead.coverage",
                "SceneSurfaceRead.sample",
            ],
            cli: &["scene surface", "capability invoke"],
            native: &["StudioSceneSurface"],
        },
    },
    Capability {
        id: "terrain.scene.list",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "List named 3D scenes and prepared terrain sources without creating a page or rendering terrain.",
        arguments: &[],
        result: ValueType::Object {
            doc: "Document revision, scenes with stable scene_id and source binding, and terrain sources with layer_id.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1269",
        tests: &["controlled_scene_edits_preserve_identity"],
        bindings: Bindings {
            session: &["Session.terrain_scenes"],
            ffi: &["Engine.terrain_scenes"],
            cli: &["scene list"],
            native: &["StudioScenes", "MapWindowController.toggleScenes"],
        },
    },
    Capability {
        id: "terrain.scene.add",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Create a named 3D scene from prepared terrain. The map and pages stay unchanged.",
        arguments: &[
            arg(
                "layer_id",
                ValueType::LayerId,
                Unit::None,
                "Terrain layer UUID from terrain.scene.list.",
            ),
            NAME,
            opt(
                "crop",
                ValueType::Json {
                    schema: "project.schema.json#/$defs/Bbox",
                },
                Unit::Metres,
                "Bounds in the terrain processing CRS. Omit for the full grid.",
            ),
            opt(
                "style_scale_denominator",
                ValueType::Number,
                Unit::ScaleDenominator,
                "N in 1:N. Omit for the terrain layer's scale.",
            ),
            REVISION,
        ],
        result: ValueType::Object {
            doc: "New 3D scene summary including scene_id, name, source, crop and style scale.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::TerrainLayer,
            Prerequisite::TerrainWritable,
            Prerequisite::Unlocked,
        ],
        cancellable: false,
        undoable: true,
        owner: "#1269",
        tests: &[
            "controlled_scene_edits_preserve_identity",
            "scene_actions_reject_invalid_locked_and_stale_edits",
        ],
        bindings: Bindings {
            session: &["Session.create_terrain_scene"],
            ffi: &["Engine.create_terrain_scene"],
            cli: &["scene create"],
            native: &["StudioScenes"],
        },
    },
    Capability {
        id: "terrain.scene.rename",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Rename a 3D scene by its stable ID. The source binding stays unchanged.",
        arguments: &[
            arg(
                "scene_id",
                ValueType::String,
                Unit::None,
                "Scene UUID from terrain.scene.list.",
            ),
            NAME,
            REVISION,
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#1269",
        tests: &[
            "controlled_scene_edits_preserve_identity",
            "scene_actions_reject_invalid_locked_and_stale_edits",
        ],
        bindings: Bindings {
            session: &["Session.rename_terrain_scene"],
            ffi: &["Engine.rename_terrain_scene"],
            cli: &["scene rename"],
            native: &["StudioScenes"],
        },
    },
];
