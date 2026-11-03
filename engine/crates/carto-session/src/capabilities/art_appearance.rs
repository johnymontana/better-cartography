//! Appearance stacks (#866): a node's ordered fill and stroke slots, each
//! with its paint, opacity, blend mode and enabled flag, bottom first. Read
//! them, add one, edit one, remove one and reorder them, each edit one undo
//! step. Widths and dashes are page points. Reordering is
//! `art.appearance.set_order`: ADR 0012's verbs have no `reorder`, and the
//! stacking order of a page's items is `art.order.set` likewise.

use super::prelude::*;

const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The artwork node's id (a UUID), as art.tree.list reports it.",
);

const SLOT: Parameter = arg(
    "slot_id",
    ValueType::String,
    Unit::None,
    "The slot's id (a UUID), as art.appearance.get reports it.",
);

const PAINT: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/PaintRef",
};

const CAP: ValueType = ValueType::Enum {
    values: &["butt", "round", "square"],
};

const JOIN: ValueType = ValueType::Enum {
    values: &["miter", "round", "bevel"],
};

const PROFILE: Parameter = opt(
    "width_profile",
    ValueType::Array {
        of: &ValueType::Array {
            of: &ValueType::Number,
        },
    },
    Unit::None,
    "Increasing [fraction of length, width in points] stops from 0 to 1. An empty array restores constant width.",
);
const MARKERS: Parameter = opt(
    "markers",
    ValueType::Json {
        schema: "art.schema.json#/$defs/StrokeMarkers",
    },
    Unit::None,
    "Start and end symbol shapes and sizes in points. An empty object removes both.",
);
const ALIGN: ValueType = ValueType::Enum {
    values: &["center", "inside", "outside"],
};

const BLEND: ValueType = ValueType::Enum {
    values: &[
        "normal",
        "multiply",
        "screen",
        "overlay",
        "darken",
        "lighten",
        "soft_light",
        "hard_light",
    ],
};

const TESTS: &[&str] = &[
    "art_appearance_adapters_match_session_and_one_history_step",
    "art_appearance_rows_report_missing_targets_locks_and_bad_slots",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.appearance.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Add, duplicate, change, remove or reorder artwork appearance slots at the inspected revision. Rectangle and path paints accept linear or radial gradients and package patterns.",
        arguments: &[
            ART,
            arg(
                "expected_revision",
                ValueType::Integer,
                Unit::Revision,
                "Revision of the inspected artwork.",
            ),
            arg(
                "edit",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/AppearanceEdit",
                },
                Unit::None,
                "A typed slot edit.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#877",
        tests: &["surface_paint_edit_round_trip_and_guards"],
        bindings: Bindings {
            session: &["Session.art_appearance_edit"],
            ffi: &["Engine.art_appearance_edit_native"],
            cli: &["art appearance edit"],
            native: &["ArtworkAppearanceInspector"],
        },
    },
    Capability {
        id: "art.appearance.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One artwork node's appearance: its fill and stroke slots, bottom first, each with its id, kind (fill, or stroke with width_pt, cap, join, dash and align), paint, opacity, blend mode and whether it is enabled.",
        arguments: &[ART],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/AppearanceRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#866",
        tests: &["art_appearance_get_matches_session"],
        bindings: Bindings {
            session: &["Session.art_appearance_get"],
            ffi: &["Engine.art_appearance_get"],
            cli: &["art appearance get"],
            native: &["ArtworkAppearanceInspector"],
        },
    },
    Capability {
        id: "art.appearance.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Add a fill or stroke slot to an artwork node's appearance as one undo step: its paint, a stroke's width, caps, joins, dash and alignment, and optionally its opacity, blend mode, enabled flag and position in the stack (on top when omitted). Two strokes, a wide one under a narrow one, make a cased line. Returns the new slot with its id.",
        arguments: &[
            ART,
            arg(
                "kind",
                ValueType::Enum {
                    values: &["fill", "stroke"],
                },
                Unit::None,
                "What the slot paints: the area (a path's closed subpaths) or a line along the outline.",
            ),
            arg(
                "paint",
                PAINT,
                Unit::None,
                "A #rrggbb(aa) hex (sRGB), a CMYK or spot colour object, or {\"swatch\": id} of color.swatch.list.",
            ),
            opt(
                "width_pt",
                ValueType::Number,
                Unit::Points,
                "A stroke's width, 0 to 57600; 1 pt when omitted. Not for a fill.",
            ),
            opt(
                "cap",
                CAP,
                Unit::None,
                "A stroke's caps; butt when omitted. Not for a fill.",
            ),
            opt(
                "join",
                JOIN,
                Unit::None,
                "A stroke's joins; miter when omitted. Not for a fill.",
            ),
            opt(
                "dash",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "A stroke's dash and gap lengths, an even number (2 to 64) of them, not all 0; solid when omitted. Not for a fill.",
            ),
            PROFILE,
            MARKERS,
            opt(
                "align",
                ALIGN,
                Unit::None,
                "A stroke's alignment on the outline; center when omitted. open paths use center; closed paths also support inside and outside. Not for a fill.",
            ),
            opt(
                "opacity",
                ValueType::Number,
                Unit::Fraction,
                "0 to 1; 1 when omitted. A slot below 1 composites as a whole.",
            ),
            opt(
                "blend",
                BLEND,
                Unit::None,
                "How the slot composites with what is under it; normal when omitted.",
            ),
            opt(
                "enabled",
                ValueType::Boolean,
                Unit::None,
                "A disabled slot is kept but draws nothing in any output; true when omitted.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position in the stack, bottom first; on top when omitted.",
            ),
            opt(
                "overprint",
                ValueType::Boolean,
                Unit::None,
                "Overprint the inks under the slot in print instead of knocking them out (#868): a CMYK or spot paint's op/OP with OPM 1 in PDF; an sRGB paint is knocked out with a warning. False when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/AppearanceSlot",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#866",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_appearance_add"],
            ffi: &[
                "Engine.art_appearance_add",
                "Engine.art_appearance_stroke_native",
            ],
            cli: &["art appearance add"],
            native: &["LayoutStrokeInspector"],
        },
    },
    Capability {
        id: "art.appearance.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Edit one slot of an artwork node's appearance as one undo step: its paint, opacity, blend mode, enabled flag, and a stroke's width, caps, joins, dash (null for solid) and alignment. Unchanged when nothing changes.",
        arguments: &[
            ART,
            SLOT,
            opt(
                "paint",
                PAINT,
                Unit::None,
                "The slot's new paint, given as art.appearance.add's.",
            ),
            opt(
                "width_pt",
                ValueType::Number,
                Unit::Points,
                "A stroke's width, 0 to 57600.",
            ),
            opt("cap", CAP, Unit::None, "A stroke's caps."),
            opt("join", JOIN, Unit::None, "A stroke's joins."),
            opt(
                "dash",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/DashOrNone",
                },
                Unit::Points,
                "A stroke's dash and gap lengths, an even number of them, or null for a solid line.",
            ),
            PROFILE,
            MARKERS,
            opt(
                "align",
                ALIGN,
                Unit::None,
                "A stroke's alignment; open paths use center; closed paths also support inside and outside.",
            ),
            opt("opacity", ValueType::Number, Unit::Fraction, "0 to 1."),
            opt("blend", BLEND, Unit::None, "The slot's blend mode."),
            opt(
                "enabled",
                ValueType::Boolean,
                Unit::None,
                "Whether the slot draws.",
            ),
            opt(
                "overprint",
                ValueType::Boolean,
                Unit::None,
                "Whether the slot overprints the inks under it in print (#868): CMYK and spot paints only.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#866",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_appearance_set"],
            ffi: &[
                "Engine.art_appearance_set",
                "Engine.art_appearance_stroke_native",
            ],
            cli: &["art appearance set"],
            native: &["LayoutStrokeInspector"],
        },
    },
    Capability {
        id: "art.appearance.remove",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Remove one slot from an artwork node's appearance as one undo step.",
        arguments: &[ART, SLOT],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#866",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_appearance_remove"],
            ffi: &["Engine.art_appearance_remove"],
            cli: &["art appearance remove"],
            native: &[],
        },
    },
    Capability {
        id: "art.appearance.set_order",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put an artwork node's appearance slots in a new order, bottom first, as one undo step: every slot id exactly once. Unchanged when the order is the same.",
        arguments: &[
            ART,
            arg(
                "slot_ids",
                ValueType::Array {
                    of: &ValueType::String,
                },
                Unit::None,
                "Every slot id of the appearance exactly once, in the new order, bottom first.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#866",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_appearance_reorder"],
            ffi: &["Engine.art_appearance_reorder"],
            cli: &["art appearance reorder"],
            native: &[],
        },
    },
];
