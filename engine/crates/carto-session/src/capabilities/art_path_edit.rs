//! Node editing of page paths (#861): move a node's anchor or handle, set
//! its mode, insert and delete nodes, and close, open, split, join and
//! reverse subpaths, each one undo step. The issue's
//! `art.path.node.{move,set_mode,insert,delete}` and
//! `art.path.{split,join,close,open,reverse}` cannot be ids: ADR 0012's ids
//! have three segments, the last starting with a verb of `VERBS`. They are
//! `art.path_node.{move,set_mode,add,remove}`, `art.subpath.close`,
//! `art.subpath.open` and one row `art.subpath.apply` with `op` (`split`,
//! `join`, `reverse`), as #873 made the booleans one row. Nodes are named by
//! their stable ids (`art.path.get`'s `page_nodes`); coordinates are page
//! points through the path's transform.

use super::prelude::*;

const TESTS: &[&str] = &[
    "art_path_edit_adapters_match_session_and_one_history_step",
    "art_path_edit_rows_refuse_bad_nodes_and_locks_without_a_change",
    "each_node_edit_is_one_step_and_undo_restores_the_nodes_exactly",
    "moves_take_page_points_through_a_moved_and_rotated_path",
];

const ART_ID: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The path's id (a UUID), as art.tree.list reports it.",
);

const NODE_ID: Parameter = arg(
    "node_id",
    ValueType::Integer,
    Unit::None,
    "The node's id within the path, as art.path.get's page_nodes report it; ids are stable, not positions.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.path_node.move",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Move a path node's anchor, or its in or out handle, to a point on the page (x, y or both; the other kept), as one undo step, through the path's transform. An anchor carries its handles; a handle keeps the node's mode: a smooth node turns its other handle to stay on one line through the anchor (keeping that handle's length), a symmetric node mirrors it, a corner node leaves it. A handle moved onto its anchor is removed. Returns false, with no step, when the point is already there. Refused, with nothing changed, for a locked path or one in a locked group, a node that is not a path (/art_id, type), a node id the path does not have (/node_id, missing_target), neither x_pt nor y_pt (missing_required) and a point the page cannot hold (/subpaths, range).",
        arguments: &[
            ART_ID,
            NODE_ID,
            opt(
                "part",
                ValueType::Enum {
                    values: &["anchor", "in", "out"],
                },
                Unit::None,
                "What moves: the anchor (with its handles), the handle towards the previous node (in) or towards the next (out); anchor when omitted.",
            ),
            opt(
                "x_pt",
                ValueType::Number,
                Unit::Points,
                "The new x on the page, from the trim box's left; kept when omitted.",
            ),
            opt(
                "y_pt",
                ValueType::Number,
                Unit::Points,
                "The new y on the page, down from the trim box's top; kept when omitted.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#861",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.path_node_move"],
            ffi: &[
                "Engine.art_path_node_move",
                "Engine.art_path_node_move_native",
            ],
            cli: &["art node move"],
            native: &["LayoutWorkspaceModel.commitNodeDrag", "LayoutPathBar"],
        },
    },
    Capability {
        id: "art.path_node.set_mode",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Set a path node's mode, as one undo step: corner (handles independent; they stay where they are), smooth (handles on one line through the anchor) or symmetric (on one line and equally long). Smooth and symmetric make the handles collinear from the ones the node has: two handles turn to the line that bisects them, keeping their lengths (symmetric: their mean); one handle stays and the other is made opposite it (symmetric: its mirror; smooth: a third of the way to the neighbour on that side); a node without handles takes the tangent from its previous neighbour to its next, each handle a third of the way to its neighbour. Returns false, with no step, when nothing changes. Refused, with nothing changed, for a locked path or one in a locked group, a node that is not a path (/art_id, type) and a node id the path does not have (/node_id, missing_target).",
        arguments: &[
            ART_ID,
            NODE_ID,
            arg(
                "mode",
                ValueType::Enum {
                    values: &["corner", "smooth", "symmetric"],
                },
                Unit::None,
                "The node's new mode.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#861",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.path_node_set_mode"],
            ffi: &["Engine.art_path_node_set_mode"],
            cli: &["art node mode"],
            native: &["LayoutWorkspaceModel.setNodeMode", "LayoutPathBar"],
        },
    },
    Capability {
        id: "art.path_node.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Insert a node into a path at t of the segment that starts at a node (to the next node, or for the last node of a closed subpath to the first), as one undo step, without changing the drawn geometry: the cubic is split exactly (de Casteljau), the new node is smooth (a corner on a straight segment), and a symmetric neighbour whose handle the split shortens becomes smooth. Returns the new node's id, the path's largest id plus one; no other id changes. Refused, with nothing changed, for a locked path or one in a locked group, a node that is not a path (/art_id, type), a node id the path does not have (/node_id, missing_target), the last node of an open subpath (/node_id, range) and t not strictly between 0 and 1 (/t, range).",
        arguments: &[
            ART_ID,
            NODE_ID,
            arg(
                "t",
                ValueType::Number,
                Unit::Fraction,
                "Where on the segment, strictly between 0 (its start node) and 1 (the next node), by the curve's parameter.",
            ),
        ],
        result: ValueType::Integer,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#861",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.path_node_insert"],
            ffi: &["Engine.art_path_node_insert"],
            cli: &["art node insert"],
            native: &["LayoutWorkspaceModel.insertNode", "LayoutPathBar"],
        },
    },
    Capability {
        id: "art.path_node.remove",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Delete a node from a path, as one undo step; its neighbours are joined by their own handles. A subpath keeps at least two nodes, so deleting one of its last two is refused (/node_id, range). Refused too, with nothing changed, for a locked path or one in a locked group, a node that is not a path (/art_id, type) and a node id the path does not have (/node_id, missing_target).",
        arguments: &[ART_ID, NODE_ID],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#861",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.path_node_delete"],
            ffi: &["Engine.art_path_node_delete"],
            cli: &["art node delete"],
            native: &["LayoutWorkspaceModel.deleteNode", "LayoutPathBar"],
        },
    },
    Capability {
        id: "art.subpath.close",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Close the open subpath that holds a node, as one undo step: a segment runs from its last node to its first through the handles they kept (the last's out, the first's in); when the two anchors are the same point and three or more nodes remain, the last merges into the first. Returns false, with no step, for a closed subpath. Refused, with nothing changed, for a locked path or one in a locked group, a node that is not a path (/art_id, type) and a node id the path does not have (/node_id, missing_target).",
        arguments: &[ART_ID, NODE_ID],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#861",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.path_close"],
            ffi: &["Engine.art_path_close"],
            cli: &["art path close"],
            native: &["LayoutWorkspaceModel.toggleSubpathClosed", "LayoutPathBar"],
        },
    },
    Capability {
        id: "art.subpath.open",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Open the closed subpath that holds a node, as one undo step: the segment from its last node to its first goes, and the two keep their handles (which draw nothing), so closing it again gives the same curve. Returns false, with no step, for an open subpath. Refused, with nothing changed, for a locked path or one in a locked group, a node that is not a path (/art_id, type) and a node id the path does not have (/node_id, missing_target).",
        arguments: &[ART_ID, NODE_ID],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#861",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.path_open"],
            ffi: &["Engine.art_path_open"],
            cli: &["art path open"],
            native: &["LayoutWorkspaceModel.toggleSubpathClosed", "LayoutPathBar"],
        },
    },
    Capability {
        id: "art.subpath.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Split, join or reverse a path's subpaths, as one undo step, keeping every node's id; returns the path after it, as art.path.get does. split at a node: an open subpath becomes two that meet there (the node ends the first and a copy starts the second, after it), a closed one opens there (the node first and a copy last); the copy takes the path's largest id plus one and both keep their handles, so join gives the path back; refused at an end of an open subpath (/node_id, range). join two end nodes of open subpaths (node_id, other_node_id): one subpath where node_id's was, the nodes merged into node_id when their anchors are the same point, else joined by a segment through their handles; the two ends of one subpath close it; refused for a node that is not an open end (range). reverse the subpath that holds node_id, or every subpath without it: the nodes in reverse order with in and out swapped, a closed subpath keeping its first node. Refused, with nothing changed, for a locked path or one in a locked group, a node that is not a path (/art_id, type) and a node id the path does not have (/node_id or /other_node_id, missing_target).",
        arguments: &[
            arg(
                "op",
                ValueType::Enum {
                    values: &["split", "join", "reverse"],
                },
                Unit::None,
                "The edit.",
            ),
            ART_ID,
            opt(
                "node_id",
                ValueType::Integer,
                Unit::None,
                "The node: where split splits, the first end join joins, the subpath reverse reverses (every subpath when omitted). Needed by split and join.",
            ),
            opt(
                "other_node_id",
                ValueType::Integer,
                Unit::None,
                "join's second end node; only join takes it.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/PathRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#861",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.path_split",
                "Session.path_join",
                "Session.path_reverse",
            ],
            ffi: &[
                "Engine.art_path_split",
                "Engine.art_path_join",
                "Engine.art_path_reverse",
            ],
            cli: &["art path split", "art path join", "art path reverse"],
            native: &[
                "LayoutWorkspaceModel.splitAtNode",
                "LayoutWorkspaceModel.joinNodes",
                "LayoutWorkspaceModel.reversePath",
                "LayoutPathBar",
            ],
        },
    },
];
