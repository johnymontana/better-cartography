//! Tagged colour and document swatches (#854): list, add, edit and remove
//! the named sRGB, CMYK and spot colours artwork is painted from. A profile
//! is an opaque reference; CMYK and spot inks are shown by a naive
//! conversion until ICC (#860), and PDF export refuses them until #868.

use super::prelude::*;

/// The `swatch_id` argument of the swatch rows.
const SWATCH: Parameter = arg(
    "swatch_id",
    ValueType::String,
    Unit::None,
    "The swatch's id (a UUID), as color.swatch.list reports it.",
);

const SWATCH_RECORD: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/Swatch",
};

const VALUE: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ColorValue",
};

const TESTS: &[&str] = &[
    "color_adapters_match_session_and_one_history_step",
    "color_rows_report_missing_swatches_and_bad_values",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "color.swatch.list",
        version: 1,
        domain: Domain::Color,
        kind: Kind::Inspect,
        summary: "The document's colour swatches, in order: each with its id, name, value (a #rrggbb hex for sRGB, or a CMYK or spot-ink object) and whether paints applied from it stay linked to it (global).",
        arguments: &[],
        result: ValueType::Array { of: &SWATCH_RECORD },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#854",
        tests: &["color_swatch_list_matches_session"],
        bindings: Bindings {
            session: &["Session.swatch_list"],
            ffi: &["Engine.swatch_list"],
            cli: &["color swatch list"],
            native: &[],
        },
    },
    Capability {
        id: "color.swatch.add",
        version: 1,
        domain: Domain::Color,
        kind: Kind::Action,
        summary: "Add a named colour swatch: sRGB, CMYK (percent, with an optional profile reference) or a spot ink with a tint and an sRGB or CMYK alternate. A spot swatch is always global and one ink has one swatch. Give a fill or stroke {\"swatch\": id} to paint from it.",
        arguments: &[
            arg(
                "name",
                ValueType::String,
                Unit::None,
                "The swatch's name; leading and trailing spaces are dropped.",
            ),
            arg("value", VALUE, Unit::None, "The colour."),
            opt(
                "global",
                ValueType::Boolean,
                Unit::None,
                "Whether paints applied from it stay linked, so editing the swatch repaints them; true when omitted.",
            ),
        ],
        result: SWATCH_RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#854",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.swatch_add"],
            ffi: &["Engine.swatch_add"],
            cli: &["color swatch add"],
            native: &[],
        },
    },
    Capability {
        id: "color.swatch.set",
        version: 1,
        domain: Domain::Color,
        kind: Kind::Action,
        summary: "Edit a swatch's name, value or global flag as one undo step: every fill and stroke linked to it takes the new value in the same step (or is unlinked, keeping its colour, when the swatch stops being global). Unchanged when nothing changes.",
        arguments: &[
            SWATCH,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The new name; leading and trailing spaces are dropped.",
            ),
            opt("value", VALUE, Unit::None, "The new colour."),
            opt(
                "global",
                ValueType::Boolean,
                Unit::None,
                "Whether paints stay linked to it; a spot swatch is always global.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#854",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.swatch_set"],
            ffi: &["Engine.swatch_set"],
            cli: &["color swatch set"],
            native: &[],
        },
    },
    Capability {
        id: "color.swatch.remove",
        version: 1,
        domain: Domain::Color,
        kind: Kind::Action,
        summary: "Remove a swatch as one undo step. Fills and strokes linked to it keep their colour and are unlinked; Undo relinks them.",
        arguments: &[SWATCH],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::StagedDestructiveEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#854",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.swatch_remove"],
            ffi: &["Engine.swatch_remove"],
            cli: &["color swatch remove"],
            native: &[],
        },
    },
];
