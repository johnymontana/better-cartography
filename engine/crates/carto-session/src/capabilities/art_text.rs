//! Point text on pages (#845): add a title, read it with its layout by the
//! label shaper, and edit its content, font, alignment and tracking.
//! Positions and sizes are page points, y down from the trim box's top-left
//! corner; content is any UTF-8, kept byte for byte.

use super::prelude::*;

const ALIGN: Parameter = opt(
    "align",
    ValueType::Enum {
        values: &["left", "center", "right"],
    },
    Unit::None,
    "Which end of each line sits at the anchor; left when a new text omits it, unchanged when an edit does.",
);

const TRACKING: Parameter = opt(
    "tracking_pt",
    ValueType::Number,
    Unit::Points,
    "Extra advance after each character (negative tightens), within ±57600; 0 when a new text omits it.",
);

const TESTS: &[&str] = &[
    "art_text_adapters_match_session_and_one_history_step",
    "art_text_rows_refuse_bad_text_without_a_change",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.text.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put point text on a page: its content (any UTF-8, kept byte for byte; \\n breaks a line), font family, size, weight and italic, page position of its anchor (the first line's baseline at the aligned end), and optionally name, alignment, tracking, fill colour and position among the page's items (on top when omitted). Shaped as map labels are; a family that is not installed is drawn in the fallback face and reported as a warning by page exports.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            arg(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] on the page of the anchor: the first line's baseline at its left end, centre or right end as align says.",
            ),
            arg(
                "content",
                ValueType::String,
                Unit::None,
                "The text: 1 to 65536 bytes of UTF-8, no control characters but tab, line feed and carriage return. Never normalized.",
            ),
            arg(
                "font",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FontSpec",
                },
                Unit::None,
                "{family, size_pt, weight?, italic?}: the family as the system names it (kept when not installed), the em in points (more than 0, at most 57600), CSS weight 1–1000 (400 when omitted).",
            ),
            ALIGN,
            TRACKING,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The node's name; the content's first line (40 characters at most) when omitted.",
            ),
            opt(
                "fill",
                ValueType::Color,
                Unit::None,
                "The glyphs' colour; black when omitted.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the page's items, bottom first; on top when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ArtRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#845",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_text"],
            ffi: &["Engine.art_add_text"],
            cli: &["art add text"],
            native: &[],
        },
    },
    Capability {
        id: "art.text.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One text node: its record (content, font, alignment, tracking, anchor, transform, fill, page and index) and its layout by the label shaper: the lines with their baselines, the glyphs' box in its own space and on the page, the family requested and the one it is set in, and whether that is a substitution.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The text's id (a UUID), as art.tree.list reports it.",
        )],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/TextRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#845",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.text_get"],
            ffi: &["Engine.art_text_get"],
            cli: &["art get"],
            native: &[],
        },
    },
    Capability {
        id: "art.text.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Change a text's content (replacing all of it, byte for byte), font fields, alignment or tracking as one undo step. Unchanged when nothing changes; refused while the node is locked and for a node that is not text. Name, visibility, position and fill are art.node.set's.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The text's id (a UUID), as art.tree.list reports it.",
            ),
            opt(
                "content",
                ValueType::String,
                Unit::None,
                "The new text, as art.text.add takes it.",
            ),
            opt(
                "font",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FontPatch",
                },
                Unit::None,
                "{family?, size_pt?, weight?, italic?}: the fields given replace the font's own.",
            ),
            ALIGN,
            TRACKING,
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#845",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_text"],
            ffi: &["Engine.art_text_set"],
            cli: &["art set"],
            native: &[],
        },
    },
];
