//! Compound paths and path booleans (#873): unite, subtract, intersect or
//! exclude paths and rectangles, combine them into one compound path, and
//! release a compound path. The issue's `art.path.compound.{make,release}`
//! cannot be ids: ADR 0012's ids have three segments, the last starting
//! with a verb of `VERBS`. They are `art.compound.group` and
//! `art.compound.ungroup`, and the four booleans are one row,
//! `art.boolean.apply`, with `op`.

use super::prelude::*;

const RECORD: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ArtRecord",
};

const TESTS: &[&str] = &[
    "art_boolean_adapters_match_session_and_one_history_step",
    "art_boolean_rows_refuse_bad_input_and_locks_without_a_change",
];

const ART_IDS: Parameter = arg(
    "art_ids",
    ValueType::Array {
        of: &ValueType::String,
    },
    Unit::None,
    "The operands' ids, as art.tree.list reports them: two or more paths or rectangles with one parent_id on one page, in any order (their stacking order decides); a repeated id counts once.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.boolean.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Unite, subtract, intersect or exclude paths and rectangles that share one parent, as one undo step: they are replaced by one path that keeps the topmost operand's id, name, appearance and transform (so its strokes draw as wide as before and path text set on it stays on it), at the topmost operand's place; the other operands' ids are gone. The result is always under the evenodd fill rule so holes are holes. subtract is the bottom-most operand minus the union of all the others; exclude keeps what an odd number of operands cover; union and intersect take any number. Curves are refitted as Bézier curves within 0.05 pt of the exact result, never left as a polyline. Returns the path's record. Undo puts the operands back exactly. Refused, with nothing changed, at /art_ids: fewer than two operands, different parents or an open subpath (range), text, a map frame or a group (type), an empty or degenerate result such as disjoint shapes intersected (empty_result), and a result that cannot be refitted within 0.05 pt (numeric_precision); a locked operand or one in a locked group, or the clip of a clipping group, is refused too.",
        arguments: &[
            arg(
                "op",
                ValueType::Enum {
                    values: &["union", "subtract", "intersect", "exclude"],
                },
                Unit::None,
                "The boolean.",
            ),
            ART_IDS,
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#873",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_boolean"],
            ffi: &["Engine.art_boolean", "Engine.art_path_action_native"],
            cli: &["art boolean"],
            native: &["LayoutWorkspaceModel.applyPathAction"],
        },
    },
    Capability {
        id: "art.compound.group",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Combine paths and rectangles that share one parent into one compound path under an explicit fill rule, as one undo step: all their subpaths, open or closed, bottom operand first, in one path that keeps the topmost operand's id, name, appearance and transform, at the topmost operand's place; the other operands' ids are gone. Returns the compound's record. Undo puts the operands back exactly. Refused, with nothing changed, at /art_ids: fewer than two operands or different parents (range), text, a map frame or a group (type); a locked operand or one in a locked group, or the clip of a clipping group, is refused too.",
        arguments: &[
            ART_IDS,
            arg(
                "fill_rule",
                ValueType::Enum {
                    values: &["nonzero", "evenodd"],
                },
                Unit::None,
                "What the compound's fill covers where subpaths overlap: nonzero (by winding) or evenodd (alternating, so an inner subpath is a hole).",
            ),
        ],
        result: RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#873",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_compound_make"],
            ffi: &["Engine.art_compound_make", "Engine.art_path_action_native"],
            cli: &["art compound make"],
            native: &["LayoutWorkspaceModel.applyPathAction"],
        },
    },
    Capability {
        id: "art.compound.ungroup",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Release a compound path into one path per subpath, in order, in its place, each keeping its transform, fill rule and appearance, the first also its id, as one undo step; returns their records, bottom first. Undo restores the compound exactly. Refused, with nothing changed, at /art_id when the node is not a path (type) or is a path of one subpath (range); a locked node or one in a locked group, or the clip of a clipping group, is refused too.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The compound path's id, as art.tree.list reports it.",
        )],
        result: ValueType::Array { of: &RECORD },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#873",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_compound_release"],
            ffi: &[
                "Engine.art_compound_release",
                "Engine.art_path_action_native",
            ],
            cli: &["art compound release"],
            native: &["LayoutWorkspaceModel.applyPathAction"],
        },
    },
];
