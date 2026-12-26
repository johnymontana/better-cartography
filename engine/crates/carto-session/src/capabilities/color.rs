//! Tagged colour and document swatches (#854): list, add, edit and remove
//! the named sRGB, CMYK and spot colours artwork is painted from; PDF export
//! prints CMYK as process colour and spot inks as Separations (#868).
//!
//! The document's colour profiles (#860): inspect them, assign a working
//! CMYK profile (values kept) or convert to one (values rewritten), and
//! preview either. CMYK read in a working CMYK profile is displayed through
//! it with ICC; without one it keeps the naive placeholder.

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

/// The `to` argument of the profile rows.
const TO: Parameter = arg(
    "to",
    ValueType::String,
    Unit::None,
    "The CMYK profile: asset:<name>.icc, an ICC profile among the package's assets (add one with asset.file.import); for assign also none, which stops colour-managing CMYK.",
);

const TO_OR_NONE: Parameter = arg(
    "to",
    ValueType::String,
    Unit::None,
    "The working CMYK profile: asset:<name>.icc, an ICC profile among the package's assets (add one with asset.file.import), or none to stop colour-managing CMYK.",
);

const INTENT: Parameter = opt(
    "intent",
    ValueType::Enum {
        values: &[
            "perceptual",
            "relative_colorimetric",
            "saturation",
            "absolute_colorimetric",
        ],
    },
    Unit::None,
    "The rendering intent; the document's (relative_colorimetric by default) when omitted.",
);

const REPORT: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ProfileReport",
};

const PROFILE_TESTS: &[&str] = &[
    "color_profile_adapters_match_session_and_one_history_step",
    "color_profile_rows_report_missing_and_wrong_profiles",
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
            ffi: &["Engine.swatch_list", "Engine.swatch_usage"],
            cli: &["color swatch list"],
            native: &["LayoutSwatches"],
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
            ffi: &["Engine.swatch_add", "Engine.color_edit_native"],
            cli: &["color swatch add"],
            native: &["LayoutSwatches"],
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
            ffi: &["Engine.swatch_set", "Engine.color_edit_native"],
            cli: &["color swatch set"],
            native: &["LayoutSwatches"],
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
            session: &["Session.swatch_remove", "Session.swatch_replace"],
            ffi: &["Engine.swatch_remove", "Engine.color_edit_native"],
            cli: &["color swatch remove"],
            native: &["LayoutSwatches"],
        },
    },
    Capability {
        id: "color.profile.get",
        version: 1,
        domain: Domain::Color,
        kind: Kind::Inspect,
        summary: "The document's colour settings: the RGB working space (builtin:srgb), the working CMYK profile (an ICC asset, asset:<name>.icc) and the rendering intent; whether each profile resolves (ok, missing, invalid or wrong_space, with why); how many swatch values and page paints read the working CMYK profile or keep a profile of their own; and the ICC profiles among the package's assets.",
        arguments: &[],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ColorProfileInfo",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#860",
        tests: &["color_profile_get_matches_session"],
        bindings: Bindings {
            session: &["Session.color_profile_inspect"],
            ffi: &["Engine.color_profile_inspect"],
            cli: &["color profile show"],
            native: &["LayoutSwatches"],
        },
    },
    Capability {
        id: "color.profile.preview",
        version: 1,
        domain: Domain::Color,
        kind: Kind::Inspect,
        summary: "What color.profile.set_assign or set_convert would do, changing nothing: the settings before and after, every affected value (assign: read anew with its numbers kept; convert: before and after) and every CMYK value left alone because it names a profile of its own.",
        arguments: &[
            arg(
                "operation",
                ValueType::Enum {
                    values: &["assign", "convert"],
                },
                Unit::None,
                "Which edit to preview.",
            ),
            TO,
            INTENT,
        ],
        result: REPORT,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#860",
        tests: &["color_profile_preview_matches_session_and_changes_nothing"],
        bindings: Bindings {
            session: &[
                "Session.color_profile_assign",
                "Session.color_profile_convert",
            ],
            ffi: &[
                "Engine.color_profile_assign",
                "Engine.color_profile_convert",
            ],
            cli: &["color profile assign", "color profile convert"],
            native: &["LayoutSwatches"],
        },
    },
    Capability {
        id: "color.profile.set_assign",
        version: 1,
        domain: Domain::Color,
        kind: Kind::Action,
        summary: "Assign the working CMYK profile (an ICC asset of the package, asset:<name>.icc, or none) and optionally the rendering intent, as one undo step: every colour value keeps its numbers, so CMYK read in the working profile displays differently. Refused at /to when the profile is missing, not a valid ICC profile or not CMYK. Unchanged when nothing changes.",
        arguments: &[TO_OR_NONE, INTENT],
        result: REPORT,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#860",
        tests: PROFILE_TESTS,
        bindings: Bindings {
            session: &["Session.color_profile_assign"],
            ffi: &["Engine.color_profile_assign", "Engine.color_edit_native"],
            cli: &["color profile assign"],
            native: &["LayoutSwatches"],
        },
    },
    Capability {
        id: "color.profile.set_convert",
        version: 1,
        domain: Domain::Color,
        kind: Kind::Action,
        summary: "Convert the document to a CMYK profile (an ICC asset, asset:<name>.icc) with Little CMS, as one undo step: every swatch value and fill or stroke read in the working CMYK profile (spot alternates included) is rewritten so its colour stays the same, each ink rounded to 0.01 %, and the profile becomes the working one; CMYK naming a profile of its own is skipped. Undo restores the exact prior values. Refused at /to without a working CMYK profile to convert from, or when the target is missing, invalid or not CMYK.",
        arguments: &[TO, INTENT],
        result: REPORT,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#860",
        tests: PROFILE_TESTS,
        bindings: Bindings {
            session: &["Session.color_profile_convert"],
            ffi: &["Engine.color_profile_convert", "Engine.color_edit_native"],
            cli: &["color profile convert"],
            native: &["LayoutSwatches"],
        },
    },
];
