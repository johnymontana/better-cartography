//! Frame overrides and the locator frame (#859): list how each layer shows
//! in one map frame, hide a layer or its labels in that frame only, and add
//! a locator frame for a page's main frame. The shared layers, the map view
//! and every other frame are unchanged by any of them.

use super::prelude::*;

const ART_ID: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The map frame's id (a UUID), as art.tree.list reports it.",
);

const TESTS: &[&str] = &[
    "art_frame_override_adapters_match_session_and_one_history_step",
    "art_frame_override_rows_refuse_bad_input_without_a_change",
    "overrides_are_listed_set_and_cleared_one_undo_step_each",
    "the_locator_frame_follows_the_recipe_in_one_undo_step",
    "locator_overrides_leave_the_main_frame_byte_identical",
    "a_frame_is_overridden_and_a_locator_added_from_the_cli",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.frame_override.list",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "How each layer shows in one map frame: one row per layer in the layer tree's order with its kind, depth, shared visibility, its visibility and labels in this frame, whether it places labels at all, and the frame's override for it (visible, labels) if any; and the overrides whose layer is no longer in the project, which drawing skips.",
        arguments: &[ART_ID],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/FrameOverrides",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#859",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.frame_overrides"],
            ffi: &["Engine.art_frame_overrides"],
            cli: &["art override"],
            native: &[
                "LayoutWorkspaceModel.frameOverrides",
                "FrameOverridesSection",
            ],
        },
    },
    Capability {
        id: "art.frame_override.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Hide or show a layer, or its labels, in one map frame only, as one undo step: sets the given fields of the frame's override of the layer and keeps the others; a field equal to what the frame shows without it (the shared visibility, or labels on) is dropped, so turning a toggle back removes the override, and clear removes it outright. visible false hides the layer (a group hides its layers) whatever its shared visibility; labels false places none of its labels (nor its layers' for a group). The shared layers, the map view and other frames are unchanged. Unchanged when nothing changes; refused while the frame is locked, for a node that is not a frame and for a layer not in the project (except to clear its stale override).",
        arguments: &[
            ART_ID,
            arg(
                "layer_id",
                ValueType::LayerId,
                Unit::None,
                "The layer's id, as layer.tree.list or art.frame_override.list reports it.",
            ),
            opt(
                "visible",
                ValueType::Boolean,
                Unit::None,
                "Show (true) or hide (false) the layer in this frame; unchanged when omitted.",
            ),
            opt(
                "labels",
                ValueType::Boolean,
                Unit::None,
                "false places none of the layer's labels in this frame; true keeps them, over a group's false. Unchanged when omitted.",
            ),
            opt(
                "clear",
                ValueType::Boolean,
                Unit::None,
                "true removes the frame's override of the layer (also of a layer no longer in the project); not given with visible or labels.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#859",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_frame_override"],
            ffi: &["Engine.art_frame_override_set"],
            cli: &["art override"],
            native: &[
                "LayoutWorkspaceModel.setFrameOverride",
                "FrameOverridesSection",
            ],
        },
    },
    Capability {
        id: "art.frame_locator.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Add a locator frame for a page's main map frame as one undo step named \"Add Locator Frame\": in the top-right corner of the page's margin box, a quarter of its width wide with the main frame's aspect, in the main frame's CRS at its centre and a fixed scale ten times smaller than the scale it shows; every layer's labels off and the detail layers (vector layers holding only points or lines) hidden, as frame overrides art.frame_override.set can change. The main frame, the shared layers and the map view are unchanged. Refused when the page has no map frame.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            opt(
                "main_art_id",
                ValueType::String,
                Unit::None,
                "The map frame to locate, on this page; the page's first (bottom-most) map frame when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ArtRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#859",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_locator_frame"],
            ffi: &["Engine.art_add_locator_frame"],
            cli: &["art add locator"],
            native: &[
                "LayoutWorkspaceModel.addLocatorFrame",
                "MapWindowController.addLocatorFrame",
            ],
        },
    },
];
