//! Effects of page artwork (#885): a node's drop shadows and Gaussian
//! blurs, each with a stable id and an enabled flag, applied in order to
//! what the node draws. Read them, add one, edit one and remove one, each
//! edit one undo step. Lengths are points in the space the node is placed
//! in (page points on the page), so an effect keeps its physical size at
//! every DPI; σ is half of each. PNG, the canvas and SVG draw them; PDF
//! refuses them until #900.

use super::prelude::*;

const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The artwork node's id (a UUID), as art.tree.list reports it.",
);

const EFFECT: Parameter = arg(
    "effect_id",
    ValueType::String,
    Unit::None,
    "The effect's id (a UUID), as art.effect.get reports it.",
);

const COLOR: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ColorValue",
};

const TESTS: &[&str] = &[
    "art_effect_adapters_match_session_and_one_history_step",
    "art_effect_rows_report_missing_targets_locks_and_bad_values",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "layer.effect.get",
        version: 1,
        domain: Domain::Layer,
        kind: Kind::Inspect,
        summary: "Inspect the ordered effects on a map layer’s features and imagery, their physical outset and the revision. Placed map labels draw above these effects.",
        arguments: &[arg(
            "layer_id",
            ValueType::String,
            Unit::None,
            "Target layer UUID.",
        )],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/LayerEffectRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#891",
        tests: &["layer_edge_effects_preserve_original_style_and_undo"],
        bindings: Bindings {
            session: &["Session.layer_effect_get"],
            ffi: &["Engine.layer_effect_get"],
            cli: &["layer effects"],
            native: &["EffectsInspector", "MapWindowController.editLayerEffects"],
        },
    },
    Capability {
        id: "layer.effect.set",
        version: 1,
        domain: Domain::Layer,
        kind: Kind::Action,
        summary: "Add, change, toggle or remove a layer effect at the inspected revision, as one undo step. Layer effect colours accept sRGB and spot inks with sRGB alternates.",
        arguments: &[
            arg(
                "layer_id",
                ValueType::String,
                Unit::None,
                "Target layer UUID.",
            ),
            arg(
                "expected_revision",
                ValueType::Integer,
                Unit::None,
                "Inspected document revision.",
            ),
            arg(
                "edit",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/EffectEdit",
                },
                Unit::None,
                "Typed effect edit.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#891",
        tests: &["layer_edge_effects_preserve_original_style_and_undo"],
        bindings: Bindings {
            session: &["Session.layer_effect_edit"],
            ffi: &["Engine.layer_effect_set_native"],
            cli: &["layer effects"],
            native: &["EffectsInspector"],
        },
    },
    Capability {
        id: "art.effect.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One artwork node's effects, in the order they apply: each shadow, blur or glow with its id and whether it is enabled, and outset_pt, how far the enabled ones draw past the node.",
        arguments: &[ART],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/EffectRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#885",
        tests: &["art_effect_get_matches_session"],
        bindings: Bindings {
            session: &["Session.art_effect_get"],
            ffi: &["Engine.art_effect_get"],
            cli: &["art effect get"],
            native: &["EffectsInspector", "MapWindowController.editArtworkEffects"],
        },
    },
    Capability {
        id: "art.effect.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Add a drop shadow, Gaussian blur, inner shadow, inner glow or outer glow to an artwork node as one undo step, after its other effects unless index puts it earlier. Lengths are points on the page, so the effect keeps its physical size at every DPI; the softness σ is half of blur_pt or radius_pt. PNG, the canvas and SVG draw it; PDF refuses it until #900. Returns the new effect with its id.",
        arguments: &[
            ART,
            arg(
                "kind",
                ValueType::Enum {
                    values: &[
                        "drop_shadow",
                        "blur",
                        "inner_shadow",
                        "inner_glow",
                        "outer_glow",
                    ],
                },
                Unit::None,
                "Gaussian blur, drop or inner shadow, or an inner or outer glow.",
            ),
            opt(
                "dx_pt",
                ValueType::Number,
                Unit::Points,
                "A shadow's offset to the right, -144 to 144. Defaults to 2 pt.",
            ),
            opt(
                "dy_pt",
                ValueType::Number,
                Unit::Points,
                "A shadow's offset down, -144 to 144. Defaults to 2 pt.",
            ),
            opt(
                "blur_pt",
                ValueType::Number,
                Unit::Points,
                "A drop shadow's softness, 0 (hard) to 144: its edge fades over this width (σ = blur_pt / 2); 4 pt when omitted. Not for a blur.",
            ),
            opt(
                "color",
                COLOR,
                Unit::None,
                "A shadow or glow's colour: a #rrggbb(aa) hex, or a CMYK or spot colour object; black for shadows and white for glows when omitted.",
            ),
            opt(
                "opacity",
                ValueType::Number,
                Unit::Fraction,
                "A shadow or glow's opacity, 0 to 1. Defaults to 0.5 for a drop shadow and 1 for an inner shadow or glow.",
            ),
            opt(
                "size_pt",
                ValueType::Number,
                Unit::Points,
                "Width of an inner shadow or glow, in points.",
            ),
            opt(
                "choke",
                ValueType::Number,
                Unit::None,
                "Hard fraction of an edge effect, from 0 to 1.",
            ),
            opt(
                "blend",
                ValueType::String,
                Unit::None,
                "Blend mode of an edge effect.",
            ),
            opt(
                "radius_pt",
                ValueType::Number,
                Unit::Points,
                "A blur's softness, 0 to 144: an edge fades over this width (σ = radius_pt / 2); 4 pt when omitted. Not for a drop shadow.",
            ),
            opt(
                "enabled",
                ValueType::Boolean,
                Unit::None,
                "A disabled effect is kept but draws nothing in any output; true when omitted.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the effects, in the order they apply; last when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/Effect",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#885",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_effect_add", "Session.art_effect_edit"],
            ffi: &["Engine.art_effect_add", "Engine.art_effect_set_native"],
            cli: &[
                "art effect add shadow",
                "art effect add blur",
                "art effect add inner-shadow",
                "art effect add inner-glow",
                "art effect add outer-glow",
            ],
            native: &["EffectsInspector"],
        },
    },
    Capability {
        id: "art.effect.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Edit one effect of an artwork node as one undo step: a drop shadow's offset, blur, colour and opacity, a blur's radius, or whether it is enabled. Unchanged when nothing changes.",
        arguments: &[
            ART,
            EFFECT,
            opt(
                "dx_pt",
                ValueType::Number,
                Unit::Points,
                "A shadow's offset to the right, -144 to 144.",
            ),
            opt(
                "dy_pt",
                ValueType::Number,
                Unit::Points,
                "A shadow's offset down, -144 to 144.",
            ),
            opt(
                "blur_pt",
                ValueType::Number,
                Unit::Points,
                "A drop shadow's softness, 0 to 144.",
            ),
            opt("color", COLOR, Unit::None, "A shadow or glow's colour."),
            opt(
                "opacity",
                ValueType::Number,
                Unit::Fraction,
                "A shadow or glow's opacity, 0 to 1.",
            ),
            opt(
                "size_pt",
                ValueType::Number,
                Unit::Points,
                "Width of an inner shadow or glow, in points.",
            ),
            opt(
                "choke",
                ValueType::Number,
                Unit::None,
                "Hard fraction of an edge effect, from 0 to 1.",
            ),
            opt(
                "blend",
                ValueType::String,
                Unit::None,
                "Blend mode of an edge effect.",
            ),
            opt(
                "radius_pt",
                ValueType::Number,
                Unit::Points,
                "A blur's softness, 0 to 144.",
            ),
            opt(
                "enabled",
                ValueType::Boolean,
                Unit::None,
                "Whether the effect draws.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#885",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_effect_set", "Session.art_effect_edit"],
            ffi: &["Engine.art_effect_set", "Engine.art_effect_set_native"],
            cli: &["art effect set"],
            native: &["EffectsInspector"],
        },
    },
    Capability {
        id: "art.effect.remove",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Remove one effect from an artwork node as one undo step.",
        arguments: &[ART, EFFECT],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#885",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_effect_remove", "Session.art_effect_edit"],
            ffi: &["Engine.art_effect_remove", "Engine.art_effect_set_native"],
            cli: &["art effect remove"],
            native: &["EffectsInspector"],
        },
    },
];
