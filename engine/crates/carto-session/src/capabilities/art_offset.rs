//! Offset path and outline stroke (#889): preview, apply and cancel. The
//! issue's `art.path.offset` and `art.path.outline_stroke` cannot be ids:
//! ADR 0012's ids have three segments, the last starting with a verb of
//! `VERBS`. They are `art.offset.preview|apply`,
//! `art.outline_stroke.preview|apply` and `art.path_preview.cancel`.

use super::prelude::*;

const PREVIEW: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ArtPathPreview",
};

const RECORDS: ValueType = ValueType::Array {
    of: &ValueType::Json {
        schema: "art.schema.json#/$defs/ArtRecord",
    },
};

const TESTS: &[&str] = &[
    "art_offset_adapters_match_session_and_one_history_step",
    "art_offset_rows_refuse_bad_input_stale_previews_and_locks_without_a_change",
];

const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The node's id, as art.tree.list reports it: a rectangle or a path.",
);

const DISTANCE: Parameter = arg(
    "distance_pt",
    ValueType::Number,
    Unit::Points,
    "How far the outline moves, in points of the node's parent's space (page points at a page's top level): outward when positive, inward when negative; not 0.",
);

const JOIN: Parameter = opt(
    "join",
    ValueType::Enum {
        values: &["miter", "round", "bevel"],
    },
    Unit::None,
    "How corners going outward are joined; miter when absent.",
);

const MITER_LIMIT: Parameter = opt(
    "miter_limit",
    ValueType::Number,
    Unit::None,
    "SVG's miter limit, 1 to 100: a miter longer than this times the band's width (2 × |distance_pt|) is beveled; 4 (the renderers') when absent.",
);

const SLOT: Parameter = arg(
    "slot_id",
    ValueType::String,
    Unit::None,
    "The stroke slot's id (a UUID), as art.appearance.get reports it.",
);

const PREVIEW_ID: Parameter = opt(
    "preview_id",
    ValueType::String,
    Unit::None,
    "A preview of this same edit (same arguments) to commit exactly; refused as stale_revision once the document has moved. Computed now when absent.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.offset.preview",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Preview offsetting a rectangle or a path whose subpaths are all closed by distance_pt (outward when positive) with miter, round or bevel joins, on the current revision, changing nothing: returns the preview (preview_id, the revision, the node that would replace it under the evenodd fill rule with its id, name, style and transform, and the measured error, at most 0.05 pt). art.offset.apply with the preview_id commits exactly it. Curves stay Bézier curves. A preview is kept in memory until applied or cancelled (at most 16; the oldest goes). Refused as art.offset.apply is, and as stale_revision when the document moves while it is computed.",
        arguments: &[ART, DISTANCE, JOIN, MITER_LIMIT],
        result: PREVIEW,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#889",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.art_offset_preview",
                "Session.art_offset_prepare",
                "Session.art_path_preview_finish",
            ],
            ffi: &["Engine.art_offset_preview"],
            cli: &["art offset"],
            native: &[],
        },
    },
    Capability {
        id: "art.offset.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Offset a rectangle or a path whose subpaths are all closed by distance_pt in its parent's space, as one undo step: outward when positive (holes shrink), inward when negative; corners going outward take join (miter falls back to bevel past miter_limit). The result replaces the node in place, under the evenodd fill rule, keeping its id, name, appearance and transform; curves are refitted as Bézier curves within 0.05 pt. With preview_id it commits exactly that preview, refused as stale_revision once the document has moved. Returns the path's record (an array of one). Undo restores the node exactly. Refused, with nothing changed: a missing node (missing_target), text, a map frame, a group or an image (type at /art_id), an open subpath (range at /art_id; outline its stroke instead), a distance of 0, not finite or beyond the artwork extent (range at /distance_pt), a miter limit outside 1 to 100 (range at /miter_limit), an inset that collapses the shape (empty_result at /distance_pt, \"offset of −50 pt collapses …\") and a result that cannot be refitted within 0.05 pt (numeric_precision); a locked node or one in a locked group, or the clip of a clipping group, is refused too.",
        arguments: &[ART, DISTANCE, JOIN, MITER_LIMIT, PREVIEW_ID],
        result: RECORDS,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#889",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_offset_apply"],
            ffi: &["Engine.art_offset_apply"],
            cli: &["art offset"],
            native: &[],
        },
    },
    Capability {
        id: "art.outline_stroke.preview",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Preview turning one stroke slot of a rectangle or a path into a filled compound path (evenodd, no self-overlap) on the current revision, changing nothing: the area the stroke paints with its width, caps, joins and dashes, in the node's space with its transform, filled with the stroke's paint, opacity, blend mode and overprint. Returns the preview (preview_id, revision, the nodes that would take the node's place bottom first, and the measured error, at most 0.05 pt); art.outline_stroke.apply with the preview_id commits exactly it. Refused as art.outline_stroke.apply is, and as stale_revision when the document moves while it is computed.",
        arguments: &[ART, SLOT],
        result: PREVIEW,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#889",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.art_outline_stroke_preview",
                "Session.art_outline_stroke_prepare",
                "Session.art_path_preview_finish",
            ],
            ffi: &["Engine.art_outline_stroke_preview"],
            cli: &["art outline-stroke"],
            native: &[],
        },
    },
    Capability {
        id: "art.outline_stroke.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Turn one stroke slot of a rectangle or a path into an editable filled compound path, as one undo step: the outline (evenodd, Bézier curves within 0.05 pt) has one fill slot with the stroke's paint, opacity, blend mode and overprint, and the node's transform. When the node has other enabled slots it stays, without that stroke, and the outline goes directly above it as a new node named \"<name> outline\"; otherwise the outline replaces the node and keeps its id. With preview_id it commits exactly that preview, refused as stale_revision once the document has moved. Returns the records of the nodes in the node's place, bottom first (the outline last). Refused, with nothing changed: a missing node or slot (missing_target), a fill slot (type at /slot_id), a stroke 0 wide or disabled (range at /slot_id), a dash pattern that cuts the stroke into more than 10000 dashes (range at /slot_id), text, a map frame, a group or an image (type at /art_id); a locked node or one in a locked group, or the clip of a clipping group, is refused too.",
        arguments: &[ART, SLOT, PREVIEW_ID],
        result: RECORDS,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#889",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_outline_stroke_apply"],
            ffi: &["Engine.art_outline_stroke_apply"],
            cli: &["art outline-stroke"],
            native: &[],
        },
    },
    Capability {
        id: "art.path_preview.cancel",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Drop an offset or outline-stroke preview by its preview_id. Returns whether one was dropped (false when it was already applied, cancelled or replaced, or never made); through invoke the call is unchanged, since the document and its history do not change.",
        arguments: &[arg(
            "preview_id",
            ValueType::String,
            Unit::None,
            "The preview_id art.offset.preview or art.outline_stroke.preview returned.",
        )],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::SettingsChange,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#889",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_path_preview_cancel"],
            ffi: &["Engine.art_path_preview_cancel"],
            cli: &[],
            native: &[],
        },
    },
];
