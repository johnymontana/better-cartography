//! Groups of page artwork (#855): group sibling nodes, take a group apart,
//! and move a node into a group, out of one or among its siblings. The ids
//! mirror `layer.tree.group`, `layer.tree.ungroup` and `layer.tree.move`.
//! Every edit keeps each node where it is on the page (ADR 0015: a nested
//! node's page transform is `parent · … · node`).

use super::prelude::*;

const RECORD: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ArtRecord",
};

const TESTS: &[&str] = &[
    "art_group_adapters_match_session_and_one_history_step",
    "art_group_rows_refuse_bad_input_cycles_and_locks_without_a_change",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.tree.group",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put artwork nodes that share one parent (the top level of one page, or one group) into a new group with the identity transform, at the place of the topmost of them and keeping their order, as one undo step; returns the group's record. Nothing moves on the page. Refused, with nothing changed, when a node is missing, locked or in a locked group (the message names the locked node), the nodes do not share a parent, or groups would nest more than 64 deep.",
        arguments: &[
            arg(
                "art_ids",
                ValueType::Array {
                    of: &ValueType::String,
                },
                Unit::None,
                "The nodes' ids, as art.tree.list reports them, all with one parent_id on one page; a repeated id counts once.",
            ),
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The group's name, 1–256 bytes of printable text; Group <n> when omitted.",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#855",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_group"],
            ffi: &["Engine.art_group"],
            cli: &["art group"],
            native: &[
                "LayoutWorkspaceModel.groupSelection",
                "MapWindowController.groupLayoutItems",
            ],
        },
    },
    Capability {
        id: "art.tree.ungroup",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put a group's children in its place, each keeping where it is on the page (its transform becomes the group's composed with its own; the children of a hidden group stay hidden), as one undo step; returns their records, bottom first. Undo restores the identical tree. Refused, with nothing changed, when the node is missing, not a group, locked, in a locked group or holds a locked child.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The group's id, as art.tree.list reports it.",
        )],
        result: ValueType::Array { of: &RECORD },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#855",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_ungroup"],
            ffi: &["Engine.art_ungroup"],
            cli: &["art ungroup"],
            native: &[
                "LayoutWorkspaceModel.ungroupSelection",
                "MapWindowController.ungroupLayoutItems",
            ],
        },
    },
    Capability {
        id: "art.tree.move",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Move an artwork node into a group, to its page's top level, or among its siblings, at an index among its new siblings, keeping where it is on the page, as one undo step; returns its record. No step when it is already there. Refused, with nothing changed, when a node is missing, the node or the destination is locked or in a locked group, the destination is not a group, is the node or inside it, is on another page, or groups would nest more than 64 deep.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The node's id, as art.tree.list reports it.",
            ),
            opt(
                "parent_id",
                ValueType::String,
                Unit::None,
                "The group to move into, on the node's page; the page's top level when omitted.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the new siblings (counted without the node), bottom first; on top when omitted, clamped to the end.",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#855",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_reparent"],
            ffi: &["Engine.art_reparent"],
            cli: &["art reparent"],
            native: &["LayoutWorkspaceModel.dropItem"],
        },
    },
];
