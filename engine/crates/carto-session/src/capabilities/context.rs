//! Shared document context (#323): the host context the app pushes, the
//! project card and paged inspection, reference resolution and the user's
//! constraints. None of these commit or record undo; see
//! `carto_session::host_context`.

use super::prelude::*;

const SCHEMA_HOST_CONTEXT: ValueType = ValueType::Json {
    schema: "context.schema.json#/$defs/HostContext",
};
const SCHEMA_CONSTRAINT: ValueType = ValueType::Json {
    schema: "context.schema.json#/$defs/ConstraintRecord",
};
const SCHEMA_PATCH: ValueType = ValueType::Json {
    schema: "context.schema.json#/$defs/ConstraintPatch",
};
const SCHEMA_CONVERSATION_REF: ValueType = ValueType::Json {
    schema: "context.schema.json#/$defs/ConversationRef",
};

const CLI: &[&str] = &["capability invoke"];

const CONSTRAINT_ID: Parameter = arg(
    "id",
    ValueType::String,
    Unit::None,
    "The constraint's id, as agent.constraint.list reports it.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "host.context.set",
        version: 1,
        domain: Domain::Host,
        kind: Kind::Action,
        summary: "Push what the host shows the user: document id, the revision it read, selected layers, attribute-table features and Labels-tool label, view extent and canvas size; and, from the Layout workspace, the selected page artwork, the page shown (active_page_id) and a text node's selected characters (selected_text_range, [start, end) in Unicode scalar values). The app pushes it on every selection or view change, the CLI from --host-context, #331 from a task's host_context turn. Session state: nothing is committed or undoable; a context for another document is refused, as is a text range that is reversed, past its text's end or in a node that is not a text. Ids whose layer, node or page is gone are dropped.",
        arguments: &[arg(
            "context",
            SCHEMA_HOST_CONTEXT,
            Unit::None,
            "The host context; document_id must be this document's.",
        )],
        result: SCHEMA_HOST_CONTEXT,
        availability: Availability::Implemented,
        effect: Effect::SettingsChange,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &[
            "host_context_set_refuses_another_document",
            "host_selection_get_reports_the_pushed_context",
            "a_text_range_is_validated_on_push_and_pruned_after",
        ],
        bindings: Bindings {
            session: &["Session.set_host_context", "Session.clear_host_context"],
            ffi: &["Engine.set_host_context"],
            cli: CLI,
            native: &["HostContextSync"],
        },
    },
    Capability {
        id: "host.context.get",
        version: 1,
        domain: Domain::Host,
        kind: Kind::Inspect,
        summary: "The host context last pushed, with selected ids whose layer was removed taken out; null before any push.",
        arguments: &[],
        result: SCHEMA_HOST_CONTEXT,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &["host_selection_get_reports_the_pushed_context"],
        bindings: Bindings {
            session: &["Session.host_context"],
            ffi: &["Engine.host_context_json"],
            cli: CLI,
            native: &["HostContextSync"],
        },
    },
    Capability {
        id: "agent.context.get",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Inspect,
        summary: "The compact project card: document, view, selection (and stale selections), in a document with pages the page shown with its selected artwork (kind, lock, text range, frame scale 1:N) and its map frames with their links (at most 12 of each, the rest paged with agent.context.list section=art or frames), locks, active user constraints, current pending approvals, warnings and jobs, never shortened; then layers and recent changes within the budget, each shortened section listed in omitted with the agent.context.list call that pages it. chars and an estimated token count are reported; over_budget is true when the sections that are never shortened alone exceed it.",
        arguments: &[opt(
            "max_chars",
            ValueType::Integer,
            Unit::Bytes,
            "The card's budget in characters, 200 to 65536; 2175 (about 1500 tokens of the MLX text model) when not given.",
        )],
        result: ValueType::Json {
            schema: "context.schema.json#/$defs/ProjectCard",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &[
            "card_never_drops_locks_constraints_or_selection",
            "card_keeps_current_pending_approval_when_required_context_exceeds_budget",
            "agent_context_get_matches_session",
            "card_names_the_selected_text_range_and_frame_scale",
        ],
        bindings: Bindings {
            session: &["Session.project_card"],
            ffi: &["Engine.project_card_json"],
            cli: CLI,
            native: &[],
        },
    },
    Capability {
        id: "agent.context.list",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Inspect,
        summary: "One page of a context section in a fixed order: layers (drawing order), features of a layer (by feature id, attribute values marked untrusted imported data), placed labels of a layer, warnings, recent changes (oldest first), constraints, jobs, locks, the selected page artwork (art, in the host's order, of page_id when given) or the map frames of a page (frames, of page_id or else the card's page).",
        arguments: &[
            arg(
                "section",
                ValueType::Enum {
                    values: crate::host_context::ContextSection::NAMES,
                },
                Unit::None,
                "The section to page.",
            ),
            opt(
                "layer_id",
                ValueType::LayerId,
                Unit::None,
                "The layer whose features or labels to page; required for those sections.",
            ),
            opt(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page whose selected artwork (art) or map frames (frames) to page; the card's page for frames when not given. Other sections do not use it.",
            ),
            opt(
                "page",
                ValueType::Integer,
                Unit::None,
                "The page, from 1; 1 when not given.",
            ),
            opt(
                "page_size",
                ValueType::Integer,
                Unit::None,
                "Items per page, 1 to 200; 50 when not given.",
            ),
        ],
        result: ValueType::Json {
            schema: "context.schema.json#/$defs/ContextPage",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &[
            "context_list_pages_layers_and_features_deterministically",
            "context_reports_running_jobs",
            "context_list_pages_selected_art_and_frames",
        ],
        bindings: Bindings {
            session: &["Session.context_page", "Session.context_snapshot"],
            ffi: &["Engine.context_snapshot_json"],
            cli: CLI,
            native: &[],
        },
    },
    Capability {
        id: "agent.reference.query",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Inspect,
        summary: "Resolve the user's words (this layer, these rivers, only this valley, the previous variant) to one target scoped to this document and revision, from the host selection, layer names, the active restrict_region constraint and the conversation's references; duplicate names, a removed selection or nothing to go on are one needs_input question naming each candidate as name (id), never a guess. A stale expected revision is stale_revision.",
        arguments: &[
            arg(
                "phrase",
                ValueType::String,
                Unit::None,
                "The user's words, e.g. \"this layer\".",
            ),
            arg(
                "kind",
                ValueType::Enum {
                    values: &["layer", "feature", "label", "region", "variant"],
                },
                Unit::None,
                "What the phrase names.",
            ),
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "A name the phrase carries (\"Rivers\"), matched case-insensitively.",
            ),
            opt(
                "expected_revision",
                ValueType::Integer,
                Unit::Revision,
                "The project revision the request was built at.",
            ),
            opt(
                "expected_layer_revision",
                ValueType::Integer,
                Unit::Revision,
                "The resolved layer's revision the request expects.",
            ),
            opt(
                "conversation_refs",
                ValueType::Array {
                    of: &SCHEMA_CONVERSATION_REF,
                },
                Unit::None,
                "What the conversation named earlier (proposal variants), newest last; supplied by the runtime.",
            ),
        ],
        result: ValueType::Json {
            schema: "context.schema.json#/$defs/ReferenceTarget",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &[
            "duplicate_rivers_asks_which_layer",
            "this_layer_resolves_the_single_selection",
            "deleted_selection_asks_instead_of_guessing",
            "only_this_valley_resolves_selected_features_then_region_constraint_then_asks",
            "manual_edit_during_inference_is_stale_revision",
            "previous_variant_resolves_in_this_document_only",
        ],
        bindings: Bindings {
            session: &["Session.resolve_reference"],
            ffi: &[],
            cli: CLI,
            native: &[],
        },
    },
    Capability {
        id: "agent.constraint.list",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Inspect,
        summary: "The user's constraints (preserve manual labels, units, palette, region, free text) with scope, provenance and lifetime.",
        arguments: &[opt(
            "active_only",
            ValueType::Boolean,
            Unit::None,
            "Only active, unexpired constraints; true when not given.",
        )],
        result: ValueType::Array {
            of: &SCHEMA_CONSTRAINT,
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &["constraints_round_trip_json_and_survive_replace"],
        bindings: Bindings {
            session: &["Session.constraints"],
            ffi: &[],
            cli: CLI,
            native: &[],
        },
    },
    Capability {
        id: "agent.constraint.add",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Action,
        summary: "Record a constraint the user stated or confirmed: an empty id is assigned. Claimed user_explicit/user_confirmed provenance grants no authority: ordinary settings approval or a trusted host's exact fresh-user-event authorization is required. Session facts survive same-document replacement; fresh-process store replay remains #323/#540. Not undoable. The engine captures actual region_crs metadata, ignoring a caller-selected CRS.",
        arguments: &[arg(
            "record",
            SCHEMA_CONSTRAINT,
            Unit::None,
            "The constraint; scope.document_id must be this document's.",
        )],
        result: SCHEMA_CONSTRAINT,
        availability: Availability::Implemented,
        effect: Effect::SettingsChange,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &[
            "constraint_provenance_is_user_only",
            "constraints_round_trip_json_and_survive_replace",
        ],
        bindings: Bindings {
            session: &["Session.add_constraint", "Session.replace_constraints"],
            ffi: &[],
            cli: CLI,
            native: &[],
        },
    },
    Capability {
        id: "agent.constraint.set",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Action,
        summary: "Revise a constraint at the user's request: its text, value, scope, lifetime or whether it is active. Ordinary settings approval or trusted exact fresh-user-event authorization is required; model-authored provenance grants no authority. Only explicit region/scope changes rebind the region to the actual current map CRS; wording/expiry/active changes cannot bless historical coordinates.",
        arguments: &[
            CONSTRAINT_ID,
            arg(
                "patch",
                SCHEMA_PATCH,
                Unit::None,
                "The fields to change; the others are kept.",
            ),
        ],
        result: SCHEMA_CONSTRAINT,
        availability: Availability::Implemented,
        effect: Effect::SettingsChange,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &["constraints_round_trip_json_and_survive_replace"],
        bindings: Bindings {
            session: &["Session.set_constraint"],
            ffi: &[],
            cli: CLI,
            native: &[],
        },
    },
    Capability {
        id: "agent.constraint.remove",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Action,
        summary: "Remove a constraint at the user's request, with ordinary settings approval or trusted exact fresh-user-event authorization. Model-authored provenance grants no authority.",
        arguments: &[CONSTRAINT_ID],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::SettingsChange,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#323",
        tests: &["constraints_round_trip_json_and_survive_replace"],
        bindings: Bindings {
            session: &["Session.remove_constraint"],
            ffi: &[],
            cli: CLI,
            native: &[],
        },
    },
];
