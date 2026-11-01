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
        id: "art.effect.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One artwork node's effects, in the order they apply: each drop shadow (dx_pt, dy_pt, blur_pt, color, opacity) or Gaussian blur (radius_pt) with its id and whether it is enabled, and outset_pt, how far the enabled ones draw past the node.",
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
            native: &[],
        },
    },
    Capability {
        id: "art.effect.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Add a drop shadow or a Gaussian blur to an artwork node as one undo step, after its other effects unless index puts it earlier. Lengths are points on the page, so the effect keeps its physical size at every DPI; the softness σ is half of blur_pt or radius_pt. PNG, the canvas and SVG draw it; PDF refuses it until #900. Returns the new effect with its id.",
        arguments: &[
            ART,
            arg(
                "kind",
                ValueType::Enum {
                    values: &["drop_shadow", "blur"],
                },
                Unit::None,
                "A drop shadow under the node's drawing, or a blur of it.",
            ),
            opt(
                "dx_pt",
                ValueType::Number,
                Unit::Points,
                "A drop shadow's offset to the right, -144 to 144; 2 pt when omitted. Not for a blur.",
            ),
            opt(
                "dy_pt",
                ValueType::Number,
                Unit::Points,
                "A drop shadow's offset down, -144 to 144; 2 pt when omitted. Not for a blur.",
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
                "A drop shadow's colour: a #rrggbb(aa) hex, or a CMYK or spot colour object; black when omitted. Not for a blur.",
            ),
            opt(
                "opacity",
                ValueType::Number,
                Unit::Fraction,
                "A drop shadow's opacity, 0 to 1; 0.5 when omitted. Not for a blur.",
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
            session: &["Session.art_effect_add"],
            ffi: &["Engine.art_effect_add"],
            cli: &["art effect add shadow", "art effect add blur"],
            native: &[],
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
                "A drop shadow's offset to the right, -144 to 144.",
            ),
            opt(
                "dy_pt",
                ValueType::Number,
                Unit::Points,
                "A drop shadow's offset down, -144 to 144.",
            ),
            opt(
                "blur_pt",
                ValueType::Number,
                Unit::Points,
                "A drop shadow's softness, 0 to 144.",
            ),
            opt("color", COLOR, Unit::None, "A drop shadow's colour."),
            opt(
                "opacity",
                ValueType::Number,
                Unit::Fraction,
                "A drop shadow's opacity, 0 to 1.",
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
            session: &["Session.art_effect_set"],
            ffi: &["Engine.art_effect_set"],
            cli: &["art effect set"],
            native: &[],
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
            session: &["Session.art_effect_remove"],
            ffi: &["Engine.art_effect_remove"],
            cli: &["art effect remove"],
            native: &[],
        },
    },
];
