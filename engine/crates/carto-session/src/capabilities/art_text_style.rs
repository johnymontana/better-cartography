//! Paragraph and character styles (#867): list, add, edit and remove the
//! document's named text styles; apply one to a text or a range of it; set
//! character values on a range (or any value on the whole text); reset an
//! override so the style's value applies again. A style sets only the
//! properties it has and takes the rest from the style it is based on;
//! editing it restyles every text that uses it, but for each text's
//! overrides, in the same undo step. Ranges are bytes of the content's
//! UTF-8 on character (grapheme cluster) boundaries, never rounded.

use super::prelude::*;

const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The text's id (a UUID), as art.tree.list reports it.",
);

const STYLE: Parameter = arg(
    "style_id",
    ValueType::String,
    Unit::None,
    "The style's id (a UUID) as art.text_style.list reports it, or its name (ignoring case).",
);

const RANGE: Parameter = opt(
    "range",
    ValueType::Array {
        of: &ValueType::Integer,
    },
    Unit::None,
    "[start, end): bytes of the content's UTF-8, non-empty and on character boundaries (a combining mark stays with its base); refused, never rounded, otherwise, with the nearest boundaries named. The whole text when omitted.",
);

const KIND: Parameter = opt(
    "kind",
    ValueType::Enum {
        values: &["paragraph", "character"],
    },
    Unit::None,
    "paragraph (applied to a whole text; sets any property) or character (applied to a range; sets font, size, weight, italic, tracking and fill only); paragraph when omitted.",
);

const FONT: Parameter = opt(
    "font",
    ValueType::String,
    Unit::None,
    "The font family, as the system names it (kept when not installed; drawn in the fallback face and reported).",
);
const SIZE: Parameter = opt(
    "size_pt",
    ValueType::Number,
    Unit::Points,
    "The em, more than 0 and at most 57600.",
);
const WEIGHT: Parameter = opt(
    "weight",
    ValueType::Integer,
    Unit::None,
    "CSS weight, 1–1000 (400 regular, 700 bold).",
);
const ITALIC: Parameter = opt(
    "italic",
    ValueType::Boolean,
    Unit::None,
    "Italic or upright.",
);
const TRACKING: Parameter = opt(
    "tracking_pt",
    ValueType::Number,
    Unit::Points,
    "Extra advance after each character (negative tightens), within ±57600.",
);
const FILL: Parameter = opt(
    "fill",
    ValueType::Json {
        schema: "art.schema.json#/$defs/PaintRef",
    },
    Unit::None,
    "The glyphs' colour: a #rrggbb(aa) hex, a CMYK or spot colour object, or {\"swatch\": id}, whose value is copied.",
);
const LEADING: Parameter = opt(
    "leading_pt",
    ValueType::Number,
    Unit::Points,
    "Paragraph: baseline to baseline, more than 0 and at most 57600; the font's own spacing when never set.",
);
const ALIGN: Parameter = opt(
    "align",
    ValueType::Enum {
        values: &["left", "center", "right"],
    },
    Unit::None,
    "Paragraph: which end of each line sits at the anchor, or at the box's inset.",
);
const SPACE_BEFORE: Parameter = opt(
    "space_before_pt",
    ValueType::Number,
    Unit::Points,
    "Paragraph: extra space above each paragraph after the first (a line after a hard break), 0 to 57600.",
);
const SPACE_AFTER: Parameter = opt(
    "space_after_pt",
    ValueType::Number,
    Unit::Points,
    "Paragraph: extra space below each paragraph before the last, 0 to 57600.",
);
const INDENT: Parameter = opt(
    "indent_pt",
    ValueType::Number,
    Unit::Points,
    "Paragraph: the left indent of every line, 0 to 57600.",
);

/// The properties a style or a text takes, as `art.text.remove_override`'s
/// `property` and `art.text_style.set`'s `unset` name them.
pub(crate) const PROPERTIES: &[&str] = &[
    "font",
    "size_pt",
    "weight",
    "italic",
    "tracking_pt",
    "fill",
    "leading_pt",
    "align",
    "space_before_pt",
    "space_after_pt",
    "indent_pt",
];

const UNSETTABLE: &[&str] = &[
    "based_on",
    "font",
    "size_pt",
    "weight",
    "italic",
    "tracking_pt",
    "fill",
    "leading_pt",
    "align",
    "space_before_pt",
    "space_after_pt",
    "indent_pt",
];

const RECORD: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/TextStyleRecord",
};

const TESTS: &[&str] = &[
    "text_style_adapters_match_session_and_one_history_step",
    "text_style_rows_refuse_bad_input_without_a_change",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.text_style.list",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "The document's paragraph and character styles, in order: each with its id, name, kind, the style it is based on, the properties it sets itself, what it sets with the styles it is based on (resolved), and how many texts and style runs use it.",
        arguments: &[],
        result: ValueType::Array { of: &RECORD },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#867",
        tests: &["text_style_list_matches_session"],
        bindings: Bindings {
            session: &["Session.text_style_list"],
            ffi: &["Engine.text_style_list", "Engine.typography_library"],
            cli: &["art text-style list"],
            native: &[
                "MapWindowController.showTextStyles",
                "LayoutTextStylesLibrary",
            ],
        },
    },
    Capability {
        id: "art.text_style.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Add a named paragraph or character style as one undo step: the properties it sets (every one optional) and the style of the same kind it takes the others from. Names are unique ignoring case; a character style sets no paragraph property; a based-on chain never loops and is at most 16 styles deep.",
        arguments: &[
            arg(
                "name",
                ValueType::String,
                Unit::None,
                "The style's name; leading and trailing spaces are dropped.",
            ),
            KIND,
            opt(
                "based_on",
                ValueType::String,
                Unit::None,
                "The id or name of a style of the same kind whose properties this one takes where it sets none.",
            ),
            FONT,
            SIZE,
            WEIGHT,
            ITALIC,
            TRACKING,
            FILL,
            LEADING,
            ALIGN,
            SPACE_BEFORE,
            SPACE_AFTER,
            INDENT,
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#867",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.text_style_add"],
            ffi: &["Engine.text_style_add", "Engine.typography_edit"],
            cli: &["art text-style add"],
            native: &["LayoutTextStylesLibrary"],
        },
    },
    Capability {
        id: "art.text_style.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Edit a text style as one undo step: every text and style run that uses it, directly or through a style based on it, takes its new values in the same step, but for the properties each overrides; locked texts follow too. Properties named in unset are no longer set by the style. Unchanged when nothing changes.",
        arguments: &[
            STYLE,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The new name; leading and trailing spaces are dropped.",
            ),
            opt(
                "based_on",
                ValueType::String,
                Unit::None,
                "The id or name of the style it is based on (unset based_on for none).",
            ),
            FONT,
            SIZE,
            WEIGHT,
            ITALIC,
            TRACKING,
            FILL,
            LEADING,
            ALIGN,
            SPACE_BEFORE,
            SPACE_AFTER,
            INDENT,
            opt(
                "unset",
                ValueType::Array {
                    of: &ValueType::Enum { values: UNSETTABLE },
                },
                Unit::None,
                "Properties (or based_on) the style no longer sets: it takes them from the style it is based on, and texts keep their values.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#867",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.text_style_set"],
            ffi: &["Engine.text_style_set", "Engine.typography_edit"],
            cli: &["art text-style set"],
            native: &["LayoutTextStylesLibrary"],
        },
    },
    Capability {
        id: "art.text_style.remove",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Remove a text style as one undo step. Without a replacement, texts keep their values and are unlinked, and derived styles prevent removal. With a compatible replacement, rebind texts, runs and derived styles together.",
        arguments: &[
            STYLE,
            opt(
                "only_if_unused",
                ValueType::Boolean,
                Unit::None,
                "Require a replacement for any style with users.",
            ),
            opt(
                "replacement",
                ValueType::String,
                Unit::None,
                "Compatible style to rebind users to before removing this style.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::StagedDestructiveEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#867",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.text_style_remove",
                "Session.text_style_replace",
                "Session.text_style_delete",
            ],
            ffi: &["Engine.text_style_remove", "Engine.typography_edit"],
            cli: &["art text-style remove"],
            native: &["LayoutTextStylesLibrary"],
        },
    },
    Capability {
        id: "art.text.apply_style",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Apply a style to a text as one undo step. A paragraph style is the whole text's (no range): it takes every value the style sets and its overrides are cleared. A character style is set on a range (the whole text when omitted), splitting and merging style runs: the runs there drop their own character values and take the style's (the paragraph's where it sets none). Without style_id the text's paragraph style (no range) or the character styles in range are unlinked, keeping their values. Set keep_overrides to retain locally set character properties and existing overrides. Unchanged when nothing changes; refused while the text is locked.",
        arguments: &[
            ART,
            opt(
                "style_id",
                ValueType::String,
                Unit::None,
                "The style's id or name; omitted to unlink.",
            ),
            RANGE,
            opt(
                "keep_overrides",
                ValueType::Boolean,
                Unit::None,
                "Keep locally set character values and existing overrides when applying a style.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#867",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.text_apply_style",
                "Session.text_apply_style_with_overrides",
            ],
            ffi: &["Engine.art_text_apply_style", "Engine.typography_edit"],
            cli: &["art text-style apply"],
            native: &["LayoutTypographyInspector", "LayoutTextStylesLibrary"],
        },
    },
    Capability {
        id: "art.text.set_range",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Set text values as one undo step. With a range: character values (font, size, weight, italic, tracking, fill) on that part of the content, splitting overlapping style runs, merging equal neighbours and dropping runs that change nothing (at most 256); a run in a character style keeps them as overrides. Without: any value, paragraph ones too, on the whole text; a text in a paragraph style keeps them as overrides. A paragraph value with a range is refused at its field. Unchanged when nothing changes; refused while the text is locked. Path text takes no style runs, leading, spacing or indent yet (unavailable).",
        arguments: &[
            ART,
            RANGE,
            FONT,
            SIZE,
            WEIGHT,
            ITALIC,
            TRACKING,
            FILL,
            LEADING,
            ALIGN,
            SPACE_BEFORE,
            SPACE_AFTER,
            INDENT,
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#867",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.text_set_range", "Session.edit_typography"],
            ffi: &["Engine.art_text_set_range", "Engine.typography_edit"],
            cli: &["art text-style range"],
            native: &["LayoutTypographyInspector"],
        },
    },
    Capability {
        id: "art.text.remove_override",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Reset an override as one undo step: the property is no longer the text's own (without range; the text must have a paragraph style) or the style runs' in range (a character property), and takes its style's value again; a run without a character style takes the paragraph's. Unchanged when nothing was overridden; refused while the text is locked.",
        arguments: &[
            ART,
            arg(
                "property",
                ValueType::Enum { values: PROPERTIES },
                Unit::None,
                "The property to reset.",
            ),
            RANGE,
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#867",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.text_reset_override"],
            ffi: &["Engine.art_text_reset_override", "Engine.typography_edit"],
            cli: &["art text-style reset"],
            native: &["LayoutTypographyInspector"],
        },
    },
];
