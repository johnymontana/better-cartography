//! The review receipt contains the request and its verified conversion hash.
//! Preview holds no session state. Discarding a receipt cancels the operation.

use super::prelude::*;

const TESTS: &[&str] = &[
    "freeze_preview_and_apply_through_the_registry",
    "freeze_is_editable_durable_and_one_undo_without_touching_source",
    "freeze_rejects_cancelled_stale_and_unavailable_copies",
    "native_freeze_is_detached_cancellable_and_revision_bound",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.freeze.preview",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Review a map frame's selected vector tables or managed rasters at final quality. Returns the document revision, extent, scale, clipping, placed labels, feature counts, unavailable sources, expected losses and a snapshot digest. Nothing is inserted. Discard this report to cancel.",
        arguments: &[arg(
            "request",
            ValueType::Json {
                schema: "art-freeze.schema.json#/$defs/FreezeRequest",
            },
            Unit::None,
            "Layer UUIDs, frame UUID, whether to clip and whether to hide the originals in this frame on apply.",
        )],
        result: ValueType::Json {
            schema: "art-freeze.schema.json#/$defs/FreezeReport",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#905",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.freeze_prepare",
                "Session.freeze_prepare_with_cancel",
                "Session.capture_freeze",
            ],
            ffi: &[
                "Engine.art_freeze_capture",
                "FreezeOperation.prepare",
                "FreezeOperation.cancel",
            ],
            cli: &["freeze prepare", "freeze cancel"],
            native: &["FreezeArtworkModel.prepare"],
        },
    },
    Capability {
        id: "art.freeze.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Recheck a reviewed freeze report and add editable paths, text and embedded images directly above the frame. The group follows movement of its sibling frame but stays independent of map view edits and source refreshes. Optionally hide the originals only in that frame. One undo step. Unavailable inputs and stale reports are refused.",
        arguments: &[arg(
            "report",
            ValueType::Json {
                schema: "art-freeze.schema.json#/$defs/FreezeReport",
            },
            Unit::None,
            "The complete reviewed result of art.freeze.preview.",
        )],
        result: ValueType::Json {
            schema: "art-freeze.schema.json#/$defs/FreezeResult",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#905",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.freeze_apply",
                "Session.freeze_apply_with_cancel",
                "Session.insert_freeze",
            ],
            ffi: &["Engine.art_freeze_apply"],
            cli: &["freeze apply"],
            native: &["FreezeArtworkModel.apply"],
        },
    },
];
