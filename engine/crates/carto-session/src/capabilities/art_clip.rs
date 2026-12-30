//! Clipping groups of page artwork (#879): clip a group by one of its
//! children, a rectangle or path directly in it, and release the clip.
//! The ids are `art.clip.add` and `art.clip.remove`: ADR 0012's verbs have
//! no make or release, and an id has three segments.

use super::prelude::*;

const RECORD: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ArtRecord",
};

const TESTS: &[&str] = &[
    "art_clip_adapters_match_session_and_one_history_step",
    "art_clip_rows_refuse_bad_input_and_locks_without_a_change",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.clip.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Make a group a clipping group, as one undo step: its other children draw only inside the outline of one child, a rectangle or path directly in it (the topmost child when by is omitted), which itself is not drawn while it clips and keeps its appearance. Returns the group's record, whose bounds are the clip's. No step when the group is already clipped by that child; a group clipped by another child is clipped by this one instead. While it clips, the child cannot be removed or moved out of the group. Refused, with nothing changed, when a node is missing, the group is locked or in a locked group, by is not a rectangle or path directly in the group, or clipping groups would nest more than 16 deep.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The group's id, as art.tree.list reports it.",
            ),
            opt(
                "by",
                ValueType::String,
                Unit::None,
                "The id of the rectangle or path directly in the group that clips it; the group's topmost child when omitted.",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#879",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_clip_make"],
            ffi: &["Engine.art_clip_make", "Engine.art_path_action_native"],
            cli: &["art clip make"],
            native: &["LayoutWorkspaceModel.applyPathAction"],
        },
    },
    Capability {
        id: "art.clip.remove",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Release a group's clip, as one undo step: every child draws again, the clipping child with its own appearance, exactly as before the clip. Returns the group's record. No step when the group has no clip. Refused, with nothing changed, when the node is missing or not a group, or the group is locked or in a locked group.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The group's id, as art.tree.list reports it.",
        )],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#879",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_clip_release"],
            ffi: &["Engine.art_clip_release", "Engine.art_path_action_native"],
            cli: &["art clip release"],
            native: &["LayoutWorkspaceModel.applyPathAction"],
        },
    },
];
