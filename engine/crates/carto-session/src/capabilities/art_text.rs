//! Text on pages (#845): add a title, read it with its layout by the label
//! shaper, and edit its content, font, alignment and tracking. Area and
//! path text (#851): wrap it in a box or set it along a path, and read its
//! layout with its overset state. Positions and sizes are page points, y
//! down from the trim box's top-left corner; content is any UTF-8, kept
//! byte for byte.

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

const FRAME_TESTS: &[&str] = &[
    "art_text_frame_rows_match_session_and_one_history_step",
    "art_text_frame_rows_refuse_bad_frames_without_a_change",
];

const FRAME_SUMMARY: &str = "{type: point} | {type: area, w, h, inset?, valign?} | {type: on_path, path, offset?}: point text; a box w × h pt whose top-left corner is the text's anchor, lines wrapped inside inset pt (0 when omitted) and set at the top, center or bottom (valign, top when omitted); or the path artwork path (an id on the same page) from offset pt along it (0 when omitted), the text's align saying which end is there.";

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
            opt(
                "frame",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/TextFrame",
                },
                Unit::None,
                "Area or path text (#851), as art.text.set_frame takes it; point text when omitted.",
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
            ffi: &["Engine.art_add_text", "Engine.art_add_text_native"],
            cli: &["art add text"],
            native: &["LayoutWorkspaceModel.commitText", "LayoutTextEditor"],
        },
    },
    Capability {
        id: "art.text.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One text node: its record (content, font, alignment, tracking, anchor, transform, fill, page and index) and its layout by the label shaper: the lines with their baselines, the glyphs' box in its own space and on the page, the family requested and the one it is set in, and whether that is a substitution.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The text's id (a UUID), as art.tree.list reports it.",
            ),
            opt(
                "range",
                ValueType::Array {
                    of: &ValueType::Integer,
                },
                Unit::None,
                "UTF-8 grapheme byte range. An empty range inspects the character at the caret, or the preceding one at the end.",
            ),
        ],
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
            session: &["Session.text_get", "Session.text_get_range"],
            ffi: &["Engine.art_text_get", "Engine.typography_inspect"],
            cli: &["art get"],
            native: &[
                "LayoutWorkspaceModel.editText",
                "LayoutTextEditor",
                "LayoutTypographyInspector",
            ],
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
            session: &["Session.set_text", "Session.set_text_content_if_current"],
            ffi: &["Engine.art_text_set", "Engine.art_text_set_content_native"],
            cli: &["art set"],
            native: &["LayoutWorkspaceModel.commitText", "LayoutTextEditor"],
        },
    },
    Capability {
        id: "art.text.set_frame",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Set how a text is set, as one undo step: at a point; wrapped in a box whose top-left corner is its anchor, with an inset and vertical alignment; or along a path artwork on the same page from an offset. Text that does not fit the box or the path is overset: kept in full and not drawn, reported by art.text_layout.get and as a page export warning. Unchanged when the frame is the same; refused while the node is locked, for a node that is not text, and for a path that is not a path on the text's page.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The text's id (a UUID), as art.tree.list reports it.",
            ),
            arg(
                "frame",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/TextFrame",
                },
                Unit::None,
                FRAME_SUMMARY,
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#851",
        tests: FRAME_TESTS,
        bindings: Bindings {
            session: &["Session.set_text_frame"],
            ffi: &["Engine.art_text_set_frame", "Engine.typography_edit"],
            cli: &["art set"],
            native: &["LayoutTypographyInspector"],
        },
    },
    Capability {
        id: "art.text_layout.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One text's layout by the label shaper: point, area or path text; whether it is overset (some of it not drawn because its box or path does not hold it, or its path is gone; the text is kept in full); the lines drawn with their baselines; how many lines and glyphs there are and how many are drawn; the box in its own space and on the page; the family requested and the one it is set in.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The text's id (a UUID), as art.tree.list reports it.",
        )],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/TextLayout",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#851",
        tests: FRAME_TESTS,
        bindings: Bindings {
            session: &["Session.text_layout"],
            ffi: &["Engine.art_text_layout_get"],
            cli: &["art get"],
            native: &[],
        },
    },
];
