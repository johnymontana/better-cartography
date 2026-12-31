//! Inspect and edit registered, scene-local color passes.
use super::prelude::*;
const SCENE: Parameter = arg(
    "scene_id",
    ValueType::String,
    Unit::None,
    "Scene UUID from terrain.scene.list.",
);
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene.get_appearance",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Inspect the elevation tint, selected texture pass, water layer options and surface warnings.",
        arguments: &[SCENE],
        result: ValueType::Object {
            doc: "Document revision, palette, shaded, water_layer_id, water_visible, candidate vector tables and warnings.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1280",
        tests: &["scene_appearance_controls_are_reversible"],
        bindings: Bindings {
            session: &["Session.scene_appearance"],
            ffi: &["Engine.scene_appearance"],
            cli: &["scene get-appearance"],
            native: &["StudioSurfaceAppearance"],
        },
    },
    Capability {
        id: "terrain.scene.set_appearance",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Change scene elevation tint, relief display and registered polygon water fill. The shared map recipe and heights stay unchanged.",
        arguments: &[
            SCENE,
            arg(
                "palette",
                ValueType::Enum {
                    values: &["original", "linked", "alpine", "parchment"],
                },
                Unit::None,
                "linked uses the map recipe. alpine and parchment override elevation tint. original resets to diagnostic tint.",
            ),
            arg(
                "shaded",
                ValueType::Boolean,
                Unit::None,
                "Show baked relief when true or diffuse color when false. Set true for original.",
            ),
            opt(
                "water_layer_id",
                ValueType::LayerId,
                Unit::None,
                "Local polygon table UUID. Omit to clear the selection.",
            ),
            arg(
                "water_visible",
                ValueType::Boolean,
                Unit::None,
                "Use the selected layer for lake color. Requires a water layer. Set false for original.",
            ),
            arg(
                "expected_revision",
                ValueType::Integer,
                Unit::Revision,
                "Document revision from terrain.scene.get_appearance.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#1280",
        tests: &["scene_appearance_controls_are_reversible"],
        bindings: Bindings {
            session: &["Session.set_scene_appearance"],
            ffi: &["Engine.set_scene_appearance"],
            cli: &["scene set-appearance"],
            native: &["StudioSurfaceAppearance"],
        },
    },
];
