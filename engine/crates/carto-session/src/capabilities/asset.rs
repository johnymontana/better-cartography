//! Package assets (SVG markers): #505.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "asset.file.import",
        version: 1,
        domain: Domain::Asset,
        kind: Kind::Action,
        summary: "Copy a file (an SVG marker) into the package assets under a unique name, and, for a saved document, writes <package>/assets/<name> at once; not an undo step.",
        arguments: &[arg("path", ValueType::Path, Unit::None, "The file.")],
        result: ValueType::String,
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: false,
        undoable: false,
        owner: "#505",
        tests: &[
            "assets_import_list_and_read_back",
            "asset_rows_match_session",
            "path_arguments_refuse_remote_locations",
        ],
        bindings: Bindings {
            session: &[
                "Session.import_asset",
                "Session.import_asset_job",
                "Session.add_asset",
            ],
            ffi: &["Engine.import_asset"],
            cli: &["asset add"],
            native: &["MapDocument"],
        },
    },
    Capability {
        id: "asset.file.list",
        version: 1,
        domain: Domain::Asset,
        kind: Kind::Inspect,
        summary: "The package's assets: name, kind and size.",
        arguments: &[],
        result: ValueType::Object {
            doc: "An array of {name, kind, bytes}.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#505",
        tests: &[
            "assets_import_list_and_read_back",
            "asset_rows_match_session",
        ],
        bindings: Bindings {
            session: &["Session.list_assets"],
            ffi: &["Engine.list_assets"],
            cli: &["asset list"],
            native: &[],
        },
    },
];
