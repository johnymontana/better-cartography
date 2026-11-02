//! Pages (#837): list, add, set up and remove the pages artwork goes on.

use super::prelude::*;

/// The `page_id` argument of the page rows.
const PAGE: Parameter = arg(
    "page_id",
    ValueType::String,
    Unit::None,
    "The page's id (a UUID), as page.tree.list reports it.",
);

const TESTS: &[&str] = &[
    "page_adapters_match_session_and_one_history_step",
    "page_and_art_rows_report_missing_targets_and_locks",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "page.tree.list",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Inspect,
        summary: "The document's pages in page order: id, index, name, trim size, margins and bleed in points, guides and how many artwork items each holds.",
        arguments: &[],
        result: ValueType::Array {
            of: &ValueType::Json {
                schema: "art.schema.json#/$defs/PageSummary",
            },
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#837",
        tests: &["page_tree_list_and_art_reads_match_session"],
        bindings: Bindings {
            session: &["Session.page_list"],
            ffi: &["Engine.page_list"],
            cli: &["page list"],
            native: &["LayoutPagesSidebar", "LayoutPageCanvas"],
        },
    },
    Capability {
        id: "page.tree.add",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Add a page of a preset paper size or of size_pt, with optional name, margins, bleed and position among the pages.",
        arguments: &[
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The page's name; \"Page <n>\" when omitted.",
            ),
            opt(
                "size",
                ValueType::Enum {
                    values: &[
                        "A0", "A1", "A2", "A3", "A4", "A5", "Letter", "Tabloid", "Legal",
                    ],
                },
                Unit::None,
                "A preset paper size, portrait unless landscape; give this or size_pt.",
            ),
            opt(
                "landscape",
                ValueType::Boolean,
                Unit::None,
                "Turn the preset size to landscape (the longer side across).",
            ),
            opt(
                "size_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[width, height] of the trim box; give this or size.",
            ),
            opt(
                "margins_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[top, right, bottom, left] margins; none when omitted.",
            ),
            opt(
                "bleed_pt",
                ValueType::Number,
                Unit::Points,
                "Bleed past the trim box on every side; none when omitted.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the pages; the end when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/PageSummary",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#837",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_page"],
            ffi: &["Engine.page_add"],
            cli: &["page add"],
            native: &["LayoutWorkspaceModel.addPage", "LayoutAddPageMenu"],
        },
    },
    Capability {
        id: "page.setup.set",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Change a page's name, trim size, margins, bleed or guides; its artwork stays where it is. Unchanged when the patch changes nothing.",
        arguments: &[
            PAGE,
            arg(
                "patch",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/PagePatch",
                },
                Unit::None,
                "PagePatch: name, size_pt [w, h], margins_pt [top, right, bottom, left], bleed_pt, guides [{axis: horizontal|vertical, position_pt}]; omitted fields stay.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#837",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_page"],
            ffi: &["Engine.page_set"],
            cli: &["page set"],
            native: &["LayoutWorkspaceModel.apply", "LayoutPageInspector"],
        },
    },
    Capability {
        id: "page.tree.add_copy",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Copy a page, its artwork, internal frame links and frame-specific feature edits.",
        arguments: &[
            PAGE,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "A name for the copy.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/PageSummary",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#878",
        tests: &["page_lifecycle_dispatch_remaps_and_reorders"],
        bindings: Bindings {
            session: &["Session.duplicate_page"],
            ffi: &["Engine.page_duplicate_native"],
            cli: &["page duplicate"],
            native: &["LayoutWorkspaceModel.duplicatePage"],
        },
    },
    Capability {
        id: "page.tree.move",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Move a page to a final position in the document.",
        arguments: &[
            PAGE,
            arg(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based final page index.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#878",
        tests: &["page_lifecycle_dispatch_remaps_and_reorders"],
        bindings: Bindings {
            session: &["Session.move_page", "Session.check_page_snapshot"],
            ffi: &["Engine.page_move_native"],
            cli: &["page move"],
            native: &["LayoutWorkspaceModel.movePage"],
        },
    },
    Capability {
        id: "page.tree.list_dependencies",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Inspect,
        summary: "Inspect external references and compatible targets before removing a page.",
        arguments: &[PAGE],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/PageDependencies",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#878",
        tests: &["page_lifecycle_dispatch_remaps_and_reorders"],
        bindings: Bindings {
            session: &["Session.page_dependencies"],
            ffi: &["Engine.page_dependencies"],
            cli: &["page dependencies"],
            native: &["LayoutWorkspaceModel.pageDependencies"],
        },
    },
    Capability {
        id: "page.tree.remove",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Remove a page with all its artwork, as one undo step. Inspect external dependencies and explicitly retarget or remove them. Locked artwork or affected locked layers refuse deletion.",
        arguments: &[
            PAGE,
            opt(
                "disposition",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/PageDisposition",
                },
                Unit::None,
                "Remove dependent edits, or supply one surviving replacement UUID per assignment in page.tree.list_dependencies.",
            ),
        ],
        result: ValueType::Object {
            doc: "Nothing; success or an error.",
        },
        availability: Availability::Implemented,
        effect: Effect::StagedDestructiveEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#837",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.remove_page", "Session.remove_page_with"],
            ffi: &["Engine.page_remove", "Engine.page_remove_native"],
            cli: &["page remove"],
            native: &["LayoutWorkspaceModel.removePage"],
        },
    },
];
