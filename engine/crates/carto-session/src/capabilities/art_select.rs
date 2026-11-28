//! Targeting and transforming page artwork (#846): hit-test a page point,
//! transform, align and distribute nodes, and change their stacking order.
//! Coordinates are page points, y down; angles degrees, positive clockwise
//! (ADR 0015).

use super::prelude::*;

const ART_IDS: Parameter = arg(
    "art_ids",
    ValueType::Array {
        of: &ValueType::String,
    },
    Unit::None,
    "The nodes' ids (UUIDs), as art.tree.list reports them, all on one page; a repeated id counts once.",
);

const RECORDS: ValueType = ValueType::Array {
    of: &ValueType::Json {
        schema: "art.schema.json#/$defs/ArtRecord",
    },
};

const BINDING_TESTS: &[&str] = &[
    "art_select_adapters_match_session_and_one_history_step",
    "art_select_rows_refuse_bad_input_without_a_change",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.snap.query",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Inspect guide, node, edge, centre and grid targets at a point or moving bounds. Converts screen tolerance by zoom and excludes the moving items.",
        arguments: &[
            arg("page_id", ValueType::String, Unit::None, "The page UUID."),
            arg(
                "request",
                ValueType::Json {
                    schema: "art-select.schema.json#/$defs/SnapRequest",
                },
                Unit::None,
                "Point, optional moving bounds, excluded artwork and snap settings.",
            ),
        ],
        result: ValueType::Json {
            schema: "art-select.schema.json#/$defs/SnapResult",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#869",
        tests: &[
            "snap_and_guide_adapters_share_the_page_and_one_undo",
            "art_snap_reports_the_page_guide_at_three_zoom_levels",
        ],
        bindings: Bindings {
            session: &["Session.snap"],
            ffi: &["Engine.art_snap"],
            cli: &["art snap"],
            native: &[
                "LayoutWorkspaceModel.snapPoint",
                "MapWindowController.toggleLayoutSnapping",
            ],
        },
    },
    Capability {
        id: "page.guide.set",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Add, move or remove one page guide in trim-relative points as a single undoable edit. Indices are zero-based in page guide order.",
        arguments: &[
            arg("page_id", ValueType::String, Unit::None, "The page UUID."),
            arg(
                "edit",
                ValueType::Json {
                    schema: "art-select.schema.json#/$defs/GuideEdit",
                },
                Unit::None,
                "Add a guide, move its existing index, or remove its existing index.",
            ),
            opt(
                "expected_revision",
                ValueType::Integer,
                Unit::None,
                "Refuse if the document changed since the guide was inspected.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#869",
        tests: &[
            "snap_and_guide_adapters_share_the_page_and_one_undo",
            "art_snap_reports_the_page_guide_at_three_zoom_levels",
        ],
        bindings: Bindings {
            session: &["Session.edit_page_guide"],
            ffi: &["Engine.edit_page_guide"],
            cli: &["capability invoke"],
            native: &["LayoutWorkspaceModel.editGuide"],
        },
    },
    Capability {
        id: "art.hit.query",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "The visible, unlocked artwork of a page at a page point, topmost first, each with the part it hit: its stroke within tolerance_pt of the stroke's band on the page, else its fill (a text's fill is the box the label shaper sets its glyphs in). Tested through each node's inverse transform; returns stable artwork ids. A group is hit through its visible children and reported by its own id; within scopes the test to one group's children (isolation, #855), and include_locked reports locked nodes too.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            arg(
                "point_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] on the page, from the trim box's top-left corner, y down.",
            ),
            arg(
                "tolerance_pt",
                ValueType::Number,
                Unit::Points,
                "How far outside a stroke's band still hits, in page points (at zoom z, a screen tolerance divided by z); finite, not negative.",
            ),
            opt(
                "within",
                ValueType::String,
                Unit::None,
                "A group's id on the page: test its children only and report their ids (#855); the page's top level when omitted.",
            ),
            opt(
                "include_locked",
                ValueType::Boolean,
                Unit::None,
                "Report locked nodes too (false when omitted), so a press on one can be refused with its reason.",
            ),
        ],
        result: ValueType::Json {
            schema: "art-select.schema.json#/$defs/ArtHits",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#846",
        tests: BINDING_TESTS,
        bindings: Bindings {
            session: &["Session.art_hit", "Session.art_hit_scoped"],
            ffi: &["Engine.art_hit", "Engine.art_hit_scoped"],
            cli: &["art hit"],
            native: &[
                "LayoutWorkspaceModel.select",
                "LayoutPasteboardView.mouseDown",
            ],
        },
    },
    Capability {
        id: "art.transform.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Move, scale, rotate, reflect or set the transform of one page's nodes about one origin (the centre of their bounds when omitted), as one undo step, composed as ADR 0015 orders it; returns their records. A scale can keep stroke widths on the page. Refused, with nothing changed, when any node is missing or locked or a result would be singular or out of range. A text set along a path follows its path: a move or turn of it alone is refused, and in a selection it is left in place.",
        arguments: &[
            ART_IDS,
            arg(
                "op",
                ValueType::Json {
                    schema: "art-select.schema.json#/$defs/TransformOp",
                },
                Unit::None,
                "The transform, tagged by type, lengths in page points and angles in degrees: {type: move, dx_pt, dy_pt}, {type: scale, sx, sy, keep_stroke_width?}, {type: rotate, angle_deg} (clockwise), {type: reflect, axis: horizontal|vertical} or {type: set, transform: [a, b, c, d, e, f]}.",
            ),
            opt(
                "origin_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] on the page that a scale, rotation or reflection keeps in place; the centre of the nodes' bounds when omitted. A move or a set takes none.",
            ),
        ],
        result: RECORDS,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#846",
        tests: BINDING_TESTS,
        bindings: Bindings {
            session: &["Session.art_transform"],
            ffi: &["Engine.art_transform", "Engine.art_transform_native"],
            cli: &[
                "art move",
                "art scale",
                "art rotate",
                "art reflect",
                "art transform",
            ],
            native: &[
                "MapWindowController.transformAndAlignArtwork",
                "LayoutWorkspaceModel.applyPrecisionEdit",
                "LayoutWorkspaceModel.commitDrag",
                "LayoutWorkspaceModel.nudge",
                "LayoutSelectionOverlay",
            ],
        },
    },
    Capability {
        id: "art.align.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Align one page's nodes by an edge or centre line of their bounds_pt (exact page bounds; a text's shaped glyph box) to the selection, the margins or the page, or distribute three or more evenly, moving each by a translation only, as one undo step; returns their records. Refused, with nothing changed, when any node is missing or locked. A text set along a path follows its path: aligning it alone is refused, and in a selection it is left in place.",
        arguments: &[
            ART_IDS,
            arg(
                "edge",
                ValueType::Enum {
                    values: &["left", "center", "right", "top", "middle", "bottom"],
                },
                Unit::None,
                "Which edge or centre line lines up (center: the vertical centre line, middle: the horizontal one).",
            ),
            opt(
                "to",
                ValueType::Enum {
                    values: &["selection", "margins", "page"],
                },
                Unit::None,
                "What to align to: the union of the nodes' bounds (when omitted), the trim box inside the margins, or the trim box.",
            ),
            opt(
                "distribute",
                ValueType::Boolean,
                Unit::None,
                "Space the nodes' edge coordinates evenly instead (at least three nodes): between the outermost two for the selection, across the margins or page otherwise.",
            ),
        ],
        result: RECORDS,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#846",
        tests: BINDING_TESTS,
        bindings: Bindings {
            session: &["Session.art_align"],
            ffi: &["Engine.art_align", "Engine.art_align_native"],
            cli: &["art align"],
            native: &[
                "LayoutWorkspaceModel.applyPrecisionEdit",
                "MapWindowController.transformAndAlignArtwork",
            ],
        },
    },
    Capability {
        id: "art.order.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Bring one page's nodes to the front, send them to the back, or move them one step forward or backward in the stacking order, keeping their order relative to each other, as one undo step; returns their records with their new indices. Refused, with nothing changed, when any node is missing or locked.",
        arguments: &[
            ART_IDS,
            arg(
                "order",
                ValueType::Enum {
                    values: &["front", "back", "forward", "backward"],
                },
                Unit::None,
                "Where the nodes go: front (on top), back (at the bottom), forward or backward (one step).",
            ),
        ],
        result: RECORDS,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#846",
        tests: BINDING_TESTS,
        bindings: Bindings {
            session: &["Session.art_order"],
            ffi: &["Engine.art_order"],
            cli: &["art order"],
            native: &[],
        },
    },
];
