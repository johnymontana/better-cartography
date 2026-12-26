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
    "clipboard_transfers_a_symbol_with_embedded_pixels_and_reuses_the_assets_after_undo",
    "clipboard_embeds_only_verified_permitted_links_and_does_not_grant_file_access",
    "clipboard_matches_referenced_cmyk_profiles_by_bytes_without_blocking_rgb",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.clipboard.get",
        version: 2,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Copy artwork on one page into a versioned editable payload. Returns page coordinates, shared definitions and asset hashes. Only explicit native copies bundle image bytes for transfer. No system clipboard access.",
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
        version: 2,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Paste a recent editable payload issued by this app as one undo step. Cross-document paste merges symbols, styles and swatches, requires matching CMYK profiles and needs a bundle for referenced images. Returns fresh root IDs in drawing order. No system clipboard access.",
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
                "Unmodified payload from art.clipboard.get or native Copy, up to 16 MiB.",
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
