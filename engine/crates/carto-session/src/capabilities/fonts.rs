//! Fonts in a document (#862): which fonts its text is set in, replacing
//! one family with another, and turning text into outlines.

use super::prelude::*;

const TESTS: &[&str] = &[
    "font_rows_match_session_and_one_history_step",
    "font_rows_refuse_bad_requests_without_a_change",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.font_report.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "The fonts of the document's drawn artwork text (visible, filled text on every page; map frames' labels, whose font is their layer's label style, are not listed), one entry per requested font (family, weight, italic), worst first: its status (substituted: the family is not installed and the text is set in another; missing_glyphs: characters no installed font has, which print as placeholder boxes; fallback: the family is installed and characters it lacks are set in another installed face, which is not a substitution; ok), the faces its glyphs are set in (family, PostScript name, role, the characters each sets, whether a PDF can embed it), the text nodes using it and the missing characters. Lists are capped (16 nodes, 8 faces a font, fonts past about 7 KB of JSON) and say how many were left out.",
        arguments: &[],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/FontReport",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#862",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.font_report"],
            ffi: &["Engine.fonts_report", "Engine.typography_library"],
            cli: &["fonts report"],
            native: &["LayoutTypographyInspector"],
        },
    },
    Capability {
        id: "art.text.set_family",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Replace a font family: every unlocked text set in from_family (on one page, or every page) is set in to_family, as one undo step; locked texts are left as they are and listed (never refused). The changed and the locked texts are each listed up to 32, with how many more. With preview true nothing changes: the result lists the texts that would change and whether the new family would be substituted (not installed), at the same revision. Unchanged when no text is in from_family.",
        arguments: &[
            arg(
                "from_family",
                ValueType::String,
                Unit::None,
                "The family to replace, as the texts ask for it (case and surrounding spaces ignored), e.g. from art.font_report.get.",
            ),
            arg(
                "to_family",
                ValueType::String,
                Unit::None,
                "The family to set instead, as the system names it (1–256 bytes); kept even when it is not installed, which the result reports.",
            ),
            opt(
                "page_id",
                ValueType::String,
                Unit::None,
                "Only this page's texts (a UUID, as page.tree.list reports it); every page when omitted.",
            ),
            opt(
                "preview",
                ValueType::Boolean,
                Unit::None,
                "Report what would change and commit nothing; false by default.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/FontReplacement",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#862",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.replace_font"],
            ffi: &["Engine.art_text_replace_font"],
            cli: &["fonts replace"],
            native: &[],
        },
    },
    Capability {
        id: "art.text_outline.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Outline text: each text becomes one compound path of its glyph outlines (non-zero fill rule, what it draws: an area text's overset lines and a path text's glyphs off its path are left out) with its transform and fill, placed directly above it, and the text is hidden and kept, all as one undo step. One compound path per text, not a group of glyph paths (art.tree.group groups outlines); a text inside a group is outlined in that group. Refused, changing nothing, for a node that is not text, a locked or hidden text, a text with no fill or no glyph with an outline, a text with glyphs in a face without outlines (colour emoji, which the outline would leave out), and a text of more than 100000 path nodes.",
        arguments: &[arg(
            "art_ids",
            ValueType::Array {
                of: &ValueType::String,
            },
            Unit::None,
            "The texts' ids (UUIDs), as art.tree.list reports them; a repeated id counts once.",
        )],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/TextOutlines",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#862",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.outline_text"],
            ffi: &["Engine.art_text_outline"],
            cli: &["art outline"],
            native: &[],
        },
    },
];
