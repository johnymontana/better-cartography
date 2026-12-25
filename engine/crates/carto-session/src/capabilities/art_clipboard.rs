//! #908 calls these copy/paste. ADR 0012's verbs are get and apply.
//! Neither handler reads or writes the host pasteboard.
use super::prelude::*;

const PAYLOAD: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ArtworkClipboard",
};
const TESTS: &[&str] = &[
    "clipboard_adapters_copy_and_paste_an_editable_selection",
    "clipboard_formats_cut_and_paste_preserve_the_document",
    "clipboard_rejects_stale_locked_foreign_and_damaged_input",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.clipboard.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Copy artwork on one page into a versioned editable payload for this open document. Includes page coordinates, linked definitions and asset references. No system clipboard access.",
        arguments: &[arg(
            "art_ids",
            ValueType::Array {
                of: &ValueType::String,
            },
            Unit::None,
            "The selected artwork IDs on one page. Groups carry their children once, in drawing order.",
        )],
        result: PAYLOAD,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#908",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_clipboard_copy", "Session.art_clipboard_render"],
            ffi: &["Engine.art_clipboard_copy"],
            cli: &[],
            native: &["LayoutWorkspaceModel.copyArtwork"],
        },
    },
    Capability {
        id: "art.clipboard.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Paste a recent art.clipboard.get payload on top of a page in this document as one undo step. Fresh IDs preserve internal links. Returns the new root IDs in drawing order. No system clipboard access.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The destination page ID.",
            ),
            arg(
                "payload",
                PAYLOAD,
                Unit::None,
                "Unmodified payload from art.clipboard.get in this open document.",
            ),
            opt(
                "in_place",
                ValueType::Boolean,
                Unit::None,
                "Keep page coordinates in points. Otherwise shift 12 pt right and down.",
            ),
        ],
        result: ValueType::Array {
            of: &ValueType::String,
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#908",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_clipboard_paste"],
            ffi: &["Engine.art_clipboard_paste"],
            cli: &[],
            native: &[
                "LayoutWorkspaceModel.pasteArtwork",
                "MapWindowController.pasteArtworkInPlace",
            ],
        },
    },
];
