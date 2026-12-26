//! Reusable artwork, graphic styles and impact review (#890).
use super::prelude::*;

const TESTS: &[&str] = &[
    "library_adapters_match_native_edits_and_undo",
    "library_instance_rendering_follows_definition_and_overrides",
];
const EDIT: ValueType = ValueType::Json {
    schema: "art-library.schema.json#/$defs/LibraryEdit",
};

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.library.list",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "List reusable symbols and graphic styles in the open document with their versions, linked instances, affected pages and dependent definitions.",
        arguments: &[],
        result: ValueType::Json {
            schema: "art-library.schema.json#/$defs/ArtworkLibrary",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#890",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_library_list"],
            ffi: &["Engine.art_library_list"],
            cli: &[],
            native: &[
                "LayoutWorkspaceModel.artworkLibrary",
                "MapWindowController.showSymbols",
                "LayoutSymbolLibrary",
            ],
        },
    },
    Capability {
        id: "art.library.preview",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Validate a proposed artwork library edit and report the affected pages at this revision. No document changes.",
        arguments: &[arg(
            "edit",
            EDIT,
            Unit::None,
            "The proposed definition, style or instance edit. Positions are page points, y down.",
        )],
        result: ValueType::Json {
            schema: "art-library.schema.json#/$defs/LibraryPreview",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#890",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_library_preview"],
            ffi: &["Engine.art_library_preview"],
            cli: &[],
            native: &["LayoutWorkspaceModel.previewLibraryEdit"],
        },
    },
    Capability {
        id: "art.library.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Create a symbol from selected roots, place or override instances, link or copy a graphic style, rename, duplicate, relink, redefine, detach or delete with replacement. One undo step. Nest up to eight symbols.",
        arguments: &[arg(
            "edit",
            EDIT,
            Unit::None,
            "Definition or instance edit. Place at [x,y] in page points, y down. Deleting a used definition requires replacement or detach.",
        )],
        result: ValueType::Json {
            schema: "art-library.schema.json#/$defs/LibraryResult",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#890",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.art_library_apply"],
            ffi: &["Engine.art_library_apply"],
            cli: &[],
            native: &["LayoutWorkspaceModel.applyLibraryEdit"],
        },
    },
];
