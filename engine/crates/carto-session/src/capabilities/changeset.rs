//! Revision-aware agent commits (#44): prepare a change-set of edits,
//! commit it as one undo step after checking it still applies, revert it
//! by a compensating commit, cancel it, and read the records. See
//! `carto_session::changeset`.
//! Records belong to a live Session. CLI `changeset apply` prepares and commits
//! in one process; separate CLI invocations cannot access that process's ledger,
//! so revert/cancel/get/list advertise Session/FFI bindings only.

use super::prelude::*;

const SCHEMA_READ: ValueType = ValueType::Json {
    schema: "changeset.schema.json#/$defs/ReadScope",
};
const SCHEMA_STEP: ValueType = ValueType::Json {
    schema: "changeset.schema.json#/$defs/ChangeStep",
};
const SCHEMA_RECORD: ValueType = ValueType::Json {
    schema: "changeset.schema.json#/$defs/ChangeSetRecord",
};

const OPERATION_ID: Parameter = arg(
    "operation_id",
    ValueType::String,
    Unit::None,
    "The change-set's operation id, as agent.changeset.begin was given it.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "agent.changeset.begin",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Action,
        summary: "Prepare a change-set: steps of layer.opacity.set, layer.blend.set, layer.visibility.set, layer.name.set, layer.scale_range.set, layer.style.set, label.override.set, label.override.remove, view.extent.set, style.simple.set, style.raster.set, style.preset.apply, label.layer_overrides.remove, layer.style.set_patch, label.simple.set, data.column.add, data.column.set and data.join.apply, each with exactly that row's arguments, checked as the direct call checks them and recorded with the values they replace. Nothing is applied and nothing is undoable until agent.changeset.commit; the same operation_id and steps again return the same record. Terrain steps (#328), each writing the layer's /terrain value: terrain.scale.set, terrain.pipeline.set, terrain.node.set, terrain.node.set_parameter, terrain.node.set_port, terrain.node.add, terrain.node.remove, terrain.node.move, terrain.node.set_enabled, terrain.output.set, terrain.preset.apply and terrain.builtin_preset.apply.",
        arguments: &[
            arg(
                "operation_id",
                ValueType::String,
                Unit::None,
                "Your id for this edit, 1 to 128 characters; reuse it only to retry the same steps.",
            ),
            arg(
                "label",
                ValueType::String,
                Unit::None,
                "The Undo menu's name for the edit, 1 to 80 characters.",
            ),
            opt(
                "expected_revision",
                ValueType::Integer,
                Unit::Revision,
                "The project revision the steps were built against.",
            ),
            opt(
                "reads",
                ValueType::Array { of: &SCHEMA_READ },
                Unit::None,
                "What the steps were decided from: the document, or layers; a change to them since makes commit a conflict.",
            ),
            arg(
                "steps",
                ValueType::Array { of: &SCHEMA_STEP },
                Unit::None,
                "The edits, 1 to 64, each {operation, arguments}; one step per value.",
            ),
        ],
        result: SCHEMA_RECORD,
        availability: Availability::Implemented,
        effect: Effect::SettingsChange,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#44",
        tests: &[
            "changeset_rows_read_every_argument",
            "duplicate_operation_id_returns_the_record_or_is_refused",
            "begin_refuses_rows_outside_the_step_vocabulary",
        ],
        bindings: Bindings {
            session: &["Session.begin_change_set"],
            ffi: &["Engine.begin_change_set"],
            cli: &["changeset apply"],
            native: &[],
        },
    },
    Capability {
        id: "agent.changeset.commit",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Action,
        summary: "Commit a prepared change-set as one undo step labelled with its label, after checking that the document, its read scopes and every value it replaces are still as prepared; otherwise stale_revision, nothing applied, and agent.changeset.get shows the conflicts. A repeated commit applies nothing again.",
        arguments: &[OPERATION_ID],
        result: SCHEMA_RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#44",
        tests: &[
            "changeset_commit_through_invoke_is_one_undo_step",
            "three_style_steps_commit_as_one_undo_step_and_revert_keeps_manual_edits",
            "unrelated_manual_edit_after_prepare_still_commits",
            "lock_taken_after_prepare_refuses_the_commit",
            "injected_apply_failure_leaves_nothing_applied",
        ],
        bindings: Bindings {
            session: &["Session.commit_change_set"],
            ffi: &["Engine.commit_change_set"],
            cli: &["changeset apply"],
            native: &[],
        },
    },
    Capability {
        id: "agent.changeset.revert",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Action,
        summary: "Undo a committed change-set's own effect, one undo step labelled “Revert <label>”: each value goes back only where it is still the one the change-set wrote. A value changed since is a conflict (stale_revision) and nothing is reverted, so a later manual edit is never lost.",
        arguments: &[OPERATION_ID],
        result: SCHEMA_RECORD,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#44",
        tests: &[
            "revert_after_a_user_edit_of_the_same_value_is_a_conflict",
            "injected_revert_failure_is_an_integrity_error_with_evidence",
        ],
        bindings: Bindings {
            session: &["Session.revert_change_set"],
            ffi: &["Engine.revert_change_set"],
            cli: &[],
            native: &[],
        },
    },
    Capability {
        id: "agent.changeset.cancel",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Action,
        summary: "Cancel a change-set: a prepared one is never applied (cancelled); a committed one stays committed and is reported as such.",
        arguments: &[OPERATION_ID],
        result: SCHEMA_RECORD,
        availability: Availability::Implemented,
        effect: Effect::SettingsChange,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#44",
        tests: &["cancel_before_and_after_commit"],
        bindings: Bindings {
            session: &["Session.cancel_change_set"],
            ffi: &["Engine.cancel_change_set"],
            cli: &[],
            native: &[],
        },
    },
    Capability {
        id: "agent.changeset.get",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Inspect,
        summary: "One change-set's record: state, the revisions it was prepared, committed and reverted at, its steps with the values before and after, and the conflicts of its last commit or revert.",
        arguments: &[OPERATION_ID],
        result: SCHEMA_RECORD,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#44",
        tests: &["changeset_get_matches_session"],
        bindings: Bindings {
            session: &["Session.change_set"],
            ffi: &["Engine.change_set_json"],
            cli: &[],
            native: &[],
        },
    },
    Capability {
        id: "agent.changeset.list",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Inspect,
        summary: "The change-sets this session keeps (the latest 64), oldest first, optionally only those in one state.",
        arguments: &[opt(
            "state",
            ValueType::Enum {
                values: &[
                    "prepared",
                    "committed",
                    "unchanged",
                    "cancelled",
                    "conflict",
                    "reverted",
                    "failed",
                    "integrity_error",
                ],
            },
            Unit::None,
            "Only change-sets in this state.",
        )],
        result: ValueType::Array { of: &SCHEMA_RECORD },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#44",
        tests: &["changeset_get_matches_session"],
        bindings: Bindings {
            session: &["Session.change_sets"],
            ffi: &["Engine.change_sets_json"],
            cli: &[],
            native: &[],
        },
    },
];
