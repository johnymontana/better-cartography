//! Opacity and luminance masks of page artwork (#882): mask a group by one
//! of its children (its luminance or alpha, inverted on request), change
//! the mask and release it. The ids are `art.mask.add`, `art.mask.set` and
//! `art.mask.remove`: the issue's `art.mask.opacity.{make,release,set}` has
//! four segments, and ADR 0012's verbs have no make or release.

use super::prelude::*;

const RECORD: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ArtRecord",
};

const KIND: ValueType = ValueType::Enum {
    values: &["luminance", "alpha"],
};

const TESTS: &[&str] = &[
    "art_mask_adapters_match_session_and_one_history_step",
    "art_mask_rows_refuse_bad_input_and_locks_without_a_change",
];

const GROUP: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The group's id, as art.tree.list reports it.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.mask.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Make a group a masked group, as one undo step: one child directly in it (any item but a map frame, a scale bar or a group holding one; the topmost child when by is omitted) becomes its opacity mask, and the group's other children draw through its luminance (white keeps, black hides; the default) or its alpha, inverted when invert is true; it clips (what it does not cover is hidden) unless clip is false, when a luminance mask keeps what it does not cover. The mask child is not drawn while it masks, keeps its appearance and stays editable; while it masks it cannot be removed, moved out of the group or clip it. Returns the group's record. No step when the group already has that mask; a group masked otherwise is masked this way instead. Refused, with nothing changed, when a node is missing, the group is locked or in a locked group, by is not directly in the group (the group itself or an ancestor is a cycle), is or holds a map frame or a scale bar, or is the group's clip, an alpha mask does not clip, or clipping and masked groups would nest more than 16 deep. PDF preserves a vector soft mask.",
        arguments: &[
            GROUP,
            opt(
                "by",
                ValueType::String,
                Unit::None,
                "The id of the item directly in the group that masks it; the group's topmost child when omitted.",
            ),
            opt(
                "kind",
                KIND,
                Unit::None,
                "What of the mask keeps the group: its luminance times its alpha (luminance, the default) or its alpha.",
            ),
            opt(
                "invert",
                ValueType::Boolean,
                Unit::None,
                "Keep what the mask does not cover and hide what it does; false when omitted.",
            ),
            opt(
                "clip",
                ValueType::Boolean,
                Unit::None,
                "Hide what the mask does not cover (Illustrator's Clip); true when omitted. False keeps it, for a luminance mask only.",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#882",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_mask_make"],
            ffi: &["Engine.art_mask_make", "Engine.art_path_action_native"],
            cli: &["art mask make"],
            native: &["LayoutWorkspaceModel.applyPathAction"],
        },
    },
    Capability {
        id: "art.mask.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Change a masked group's mask, as one undo step: its kind (luminance or alpha), whether it is inverted and whether it clips, each kept when omitted. Returns the group's record. No step when nothing changes. Refused, with nothing changed, when the node is missing or not a group, the group has no mask, it is locked or in a locked group, or the result is an alpha mask that does not clip.",
        arguments: &[
            GROUP,
            opt(
                "kind",
                KIND,
                Unit::None,
                "luminance or alpha; kept when omitted.",
            ),
            opt(
                "invert",
                ValueType::Boolean,
                Unit::None,
                "Whether the mask is inverted; kept when omitted.",
            ),
            opt(
                "clip",
                ValueType::Boolean,
                Unit::None,
                "Whether the mask hides what it does not cover; kept when omitted.",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#882",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_mask_set"],
            ffi: &["Engine.art_mask_set", "Engine.art_path_action_native"],
            cli: &["art mask set"],
            native: &["LayoutWorkspaceModel.applyPathAction"],
        },
    },
    Capability {
        id: "art.mask.remove",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Release a group's mask, as one undo step: every child draws again, the mask child with its own appearance, exactly as before the mask. Returns the group's record. No step when the group has no mask. Refused, with nothing changed, when the node is missing or not a group, or the group is locked or in a locked group.",
        arguments: &[GROUP],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#882",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_mask_release"],
            ffi: &["Engine.art_mask_release", "Engine.art_path_action_native"],
            cli: &["art mask release"],
            native: &["LayoutWorkspaceModel.applyPathAction"],
        },
    },
];
