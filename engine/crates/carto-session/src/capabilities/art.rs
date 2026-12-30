//! Artwork on pages (#837): list, read, add rectangles, edit, lock and
//! remove. Positions and sizes are page points, y down from the trim box's
//! top-left corner.

use super::prelude::*;

/// The `art_id` argument of the art rows.
const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The artwork node's id (a UUID), as art.tree.list reports it.",
);

/// A fill or stroke: a colour value or a document swatch (#854).
const PAINT: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/PaintRef",
};

const RECORD: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ArtRecord",
};

const TESTS: &[&str] = &[
    "art_adapters_match_session_and_one_history_step",
    "page_and_art_rows_report_missing_targets_and_locks",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.tree.list",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "The artwork of one page, bottom first, or of every page in page order: each node (id, name, visibility, lock, transform, fill and stroke, kind and geometry) with its page id, page index and index among its siblings; a group's children follow it, depth first, each with its group's parent_id (#855).",
        arguments: &[opt(
            "page_id",
            ValueType::String,
            Unit::None,
            "Only this page's artwork (a page id of page.tree.list); every page's when omitted.",
        )],
        result: ValueType::Array { of: &RECORD },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#837",
        tests: &["page_tree_list_and_art_reads_match_session"],
        bindings: Bindings {
            session: &["Session.art_list"],
            ffi: &["Engine.art_list", "Engine.art_inspector_list_native"],
            cli: &["art list"],
            native: &[],
        },
    },
    Capability {
        id: "art.node.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One artwork node and where it is: its page id, page index and index on the page.",
        arguments: &[ART],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#837",
        tests: &[
            "page_tree_list_and_art_reads_match_session",
            "page_and_art_rows_report_missing_targets_and_locks",
        ],
        bindings: Bindings {
            session: &["Session.art_get"],
            ffi: &["Engine.art_get"],
            cli: &["art get"],
            native: &[],
        },
    },
    Capability {
        id: "art.fire_finder.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Insert the editable Osborne Fire Finder illustration on a page, including a bearing dial, two schematic station bearings, captions and source notes.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "Page id from page.tree.list.",
            ),
            opt(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "Panel's top-left [x,y] in trim-relative page points. Defaults to the upper right.",
            ),
            opt(
                "width_pt",
                ValueType::Number,
                Unit::Points,
                "Panel width. Height scales proportionally. Defaults to the designed width or smaller to fit the page.",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#1008",
        tests: &[
            "fire_finder_is_editable_and_independent_after_reopen",
            "fire_finder_controlled_result_is_the_editable_group_and_checks_placement",
        ],
        bindings: Bindings {
            session: &["Session.add_fire_finder"],
            ffi: &["Engine.art_add_fire_finder"],
            cli: &["art add fire-finder"],
            native: &[
                "LayoutWorkspaceModel.addFireFinder",
                "MapWindowController.insertFireFinder",
            ],
        },
    },
    Capability {
        id: "art.shape.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Draw a parametric primitive in page points. The outline is black and 1 pt wide. Closed shapes have a grey fill. The default polygon has six sides and the default star has five points and a half inner radius. Use art.node.set to change paint or dimensions.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            arg(
                "kind",
                ValueType::Enum {
                    values: &["rect", "ellipse", "polygon", "star", "line"],
                },
                Unit::None,
                "Primitive to place. Edit its parameters with art.node.set.",
            ),
            arg(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "Top left in page points, or the start of a line.",
            ),
            arg(
                "size_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "Shape width and height, or signed endpoint offsets for a line.",
            ),
            opt(
                "corner_pt",
                ValueType::Number,
                Unit::Points,
                "Rectangle corner radius. Defaults to zero.",
            ),
            opt(
                "sides",
                ValueType::Integer,
                Unit::None,
                "Polygon sides from 3 to 256.",
            ),
            opt(
                "points",
                ValueType::Integer,
                Unit::None,
                "Star points from 3 to 256.",
            ),
            opt(
                "inner",
                ValueType::Number,
                Unit::None,
                "Star inner radius as a fraction greater than zero and less than one.",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#871",
        tests: &[
            "shape_adapters_match_session_and_preserve_identity",
            "shape_edits_expansion_and_reader_requirement_are_atomic",
        ],
        bindings: Bindings {
            session: &["Session.add_shape"],
            ffi: &["Engine.art_add_shape"],
            cli: &[],
            native: &["LayoutWorkspaceModel.finishShape"],
        },
    },
    Capability {
        id: "art.shape.expand",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Convert an unlocked rectangle, ellipse, polygon, star or line to a Bézier path in place. The ID, appearance and transform survive. Undo restores the editable shape parameters.",
        arguments: &[ART],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#871",
        tests: &[
            "shape_adapters_match_session_and_preserve_identity",
            "shape_edits_expansion_and_reader_requirement_are_atomic",
        ],
        bindings: Bindings {
            session: &["Session.expand_shape"],
            ffi: &["Engine.art_expand_shape"],
            cli: &[],
            native: &["LayoutWorkspaceModel.expandShape"],
        },
    },
    Capability {
        id: "art.rect.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put a rectangle on a page: its top-left corner and size in page points (y down from the trim box's top-left), with optional name, corner radius, solid fill and stroke, and position among the page's items (on top when omitted).",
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
                "[x, y] of the top-left corner.",
            ),
            arg(
                "size_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[width, height], not negative.",
            ),
            opt(
                "corner_pt",
                ValueType::Number,
                Unit::Points,
                "Corner radius; square corners when omitted.",
            ),
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The node's name; \"Rectangle <n>\" when omitted.",
            ),
            opt(
                "fill",
                PAINT,
                Unit::None,
                "Solid fill: a #rrggbb(aa) hex (sRGB), a CMYK or spot colour object, or {\"swatch\": id} of color.swatch.list; no fill when omitted.",
            ),
            opt(
                "stroke",
                PAINT,
                Unit::None,
                "Solid stroke, given as fill is; no stroke when omitted.",
            ),
            opt(
                "stroke_width_pt",
                ValueType::Number,
                Unit::Points,
                "Stroke width; 1 pt when a stroke is given without it. Needs stroke.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the page's items, bottom first; on top when omitted.",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#837",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_rect"],
            ffi: &["Engine.art_add_rect"],
            cli: &["art add rect"],
            native: &["LayoutWorkspaceModel.addRectangle"],
        },
    },
    Capability {
        id: "art.node.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Edit one artwork node: name, visibility, raw transform, fill and stroke (null removes them), stroke width, shape size, rectangle corner radius, polygon sides, star points and inner radius, and a path's fill rule (art.path.set_nodes replaces its nodes; art.text.set edits a text's content and font). A text takes a fill and no stroke. Unchanged when nothing changes; refused while the node is locked, and for a move or turn of a text set along a path (it follows its path; change its offset with art.text.set_frame).",
        arguments: &[
            ART,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The new name; leading and trailing spaces are dropped.",
            ),
            opt(
                "visible",
                ValueType::Boolean,
                Unit::None,
                "Whether the node is drawn.",
            ),
            opt(
                "transform",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[a, b, c, d, e, f], node to page: x' = a·x + c·y + e, y' = b·x + d·y + f. Finite and not singular; |a|, |b|, |c|, |d|, |e| and |f| at most 57600 (MAX_ART_EXTENT_PT, four 14400 pt page sides), and the node's transformed corners within ±57600 pt of the page origin on both axes.",
            ),
            opt(
                "fill",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/ColorOrNone",
                },
                Unit::None,
                "Solid fill: a #rrggbb(aa) hex (sRGB), a CMYK or spot colour object, or {\"swatch\": id} of color.swatch.list (linked when the swatch is global); null for no fill.",
            ),
            opt(
                "stroke",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/ColorOrNone",
                },
                Unit::None,
                "Solid stroke, given as fill is, or null for no stroke; a new stroke is 1 pt wide unless stroke_width_pt says; a width change keeps the stroke's colour and swatch link.",
            ),
            opt(
                "stroke_width_pt",
                ValueType::Number,
                Unit::Points,
                "Stroke width; the node needs a stroke.",
            ),
            opt(
                "size_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "Shape width and height, or signed endpoint offsets for a line.",
            ),
            opt(
                "corner_pt",
                ValueType::Number,
                Unit::Points,
                "A rectangle's corner radius.",
            ),
            opt(
                "extent_indicators",
                ValueType::Array {
                    of: &ValueType::Object {
                        doc: "An ExtentIndicator with of and optional style fields in art.schema.json.",
                    },
                },
                Unit::None,
                "Locator outlines on a map frame. Each has of (a frame ID on this page) and optional style with color and width_pt. An empty array clears them.",
            ),
            opt(
                "sides",
                ValueType::Integer,
                Unit::None,
                "Polygon sides from 3 to 256.",
            ),
            opt(
                "points",
                ValueType::Integer,
                Unit::None,
                "Star points from 3 to 256.",
            ),
            opt(
                "inner",
                ValueType::Number,
                Unit::None,
                "Star inner radius as a fraction greater than zero and less than one.",
            ),
            opt(
                "fill_rule",
                ValueType::Enum {
                    values: &["nonzero", "evenodd"],
                },
                Unit::None,
                "A path's fill rule (#842).",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#837",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_art"],
            ffi: &["Engine.art_set", "Engine.art_set_shape"],
            cli: &["art set"],
            native: &[
                "LayoutWorkspaceModel.setFrameBox",
                "LayoutWorkspaceModel.setIndicators",
                "LayoutWorkspaceModel.editShape",
                "LayoutShapeInspector",
            ],
        },
    },
    Capability {
        id: "art.lock.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Lock or unlock an artwork node; a locked node refuses every other edit. A protection change: the user decides.",
        arguments: &[
            ART,
            arg(
                "locked",
                ValueType::Boolean,
                Unit::None,
                "Whether the node is locked.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::UserConsent],
        cancellable: false,
        undoable: true,
        owner: "#837",
        tests: &[
            "art_lock_set_is_a_protection_change_and_one_history_step",
            "page_and_art_rows_report_missing_targets_and_locks",
        ],
        bindings: Bindings {
            session: &["Session.set_art_locked"],
            ffi: &["Engine.art_set_locked"],
            cli: &["art set"],
            native: &[],
        },
    },
    Capability {
        id: "art.tree.remove",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Remove artwork nodes, from any pages, as one undo step; returns how many. A group goes with what is in it. Nothing is removed when any is missing or locked, is in a locked group or is a group holding a locked node. Removing a map frame that a scale bar (#853) or a north arrow (#865) not removed with it is linked to is refused with the problem code linked, naming them and the choices; linked says what to do with them in the same step.",
        arguments: &[
            arg(
                "art_ids",
                ValueType::Array {
                    of: &ValueType::String,
                },
                Unit::None,
                "The nodes' ids, as art.tree.list reports them; a repeated id counts once.",
            ),
            opt(
                "linked",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/LinkedArt",
                },
                Unit::None,
                "What to do with scale bars (#853) and north arrows (#865) linked to a removed map frame: \"remove\" removes them too; {\"retarget\": \"<frame id>\"} links them to another map frame on their page. Not used when nothing is linked.",
            ),
        ],
        result: ValueType::Integer,
        availability: Availability::Implemented,
        effect: Effect::StagedDestructiveEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#837",
        tests: &[
            "art_adapters_match_session_and_one_history_step",
            "page_and_art_rows_report_missing_targets_and_locks",
            "art_tree_remove_refuses_a_linked_frame_and_takes_a_choice",
            "removing_a_linked_frame_offers_remove_or_retarget",
            "page_north_arrow_rows_refuse_bad_links_and_values_without_a_change",
        ],
        bindings: Bindings {
            session: &[
                "Session.remove_art",
                "Session.remove_art_with",
                "Session.art_clipboard_cut",
            ],
            ffi: &[
                "Engine.art_remove",
                "Engine.art_remove_with",
                "Engine.art_clipboard_cut",
            ],
            cli: &["art remove"],
            native: &["LayoutWorkspaceModel.deleteSelection"],
        },
    },
];
