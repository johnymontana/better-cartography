//! Editable SVG import (#907): read an SVG file's paths and groups into
//! page artwork, with a per-element compatibility report. The issue names
//! the steps prepare and apply; ADR 0012's verbs have neither, so they are
//! `art.svg.preview` (the report, nothing inserted) and `art.svg.import`
//! (one undo step). Text, images, masks, patterns and clips of more than
//! one shape are reported for #909, gradients drawn in their average
//! colour for #877; no asset is staged, since no image is imported.

use super::prelude::*;

const PATH: Parameter = arg(
    "path",
    ValueType::Path,
    Unit::None,
    "The SVG file, an absolute local path of at most 16 MiB (not SVGZ).",
);

const TESTS: &[&str] = &[
    "art_svg_adapters_match_session_and_one_history_step",
    "art_svg_rows_refuse_bad_files_without_a_change",
    "an_icon_imports_as_editable_paths_and_groups_in_one_undo_step",
    "malformed_oversized_and_expanding_files_are_refused_without_a_change",
    "external_references_are_reported_and_never_read",
    "filters_are_listed_by_primitive_and_scripts_foreign_content_and_text_skipped",
    "a_page_exported_as_svg_imports_back_with_the_same_geometry",
    "svgs_import_through_engine_json_and_undo_exactly",
    "an_svg_is_imported_edited_and_refused_from_the_cli",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.svg.preview",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "What importing an SVG file would make, with nothing inserted: its canvas size in points (CSS pixels at 96 per inch), viewBox and unit, its sha256, each path and group it would import (editable, or partial with what is drawn differently), what it would leave out or simplify (filters by primitive, masks, clips of more than one shape, gradients and patterns drawn in an average colour, text, images, scripts, event handlers, foreign content, animation), every reference outside the file (href, url(), @import, external entities: listed, never read or fetched) and the art and path node counts. The XML is bounded before it is converted: at most 16 MiB, no SVGZ, entity expansion, element count, nesting and <use> expansion limited; a file past a bound, malformed or not an SVG is refused at path.",
        arguments: &[PATH],
        result: ValueType::Json {
            schema: "art-svg.schema.json#/$defs/SvgImportReport",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: false,
        undoable: false,
        owner: "#907",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.svg_import_preview",
                "Session.svg_import_preview_bytes",
            ],
            ffi: &["Engine.art_svg_preview"],
            cli: &["art import-svg"],
            native: &[],
        },
    },
    Capability {
        id: "art.svg.import",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Import an SVG file onto a page as one undo step: one group named after the file holds its groups (with their transforms) and its paths (shapes, arcs and markers as cubic Bézier nodes, editable with art.path.set), with solid fills and strokes as appearance slots; every node gets a fresh id. The group maps SVG user units to points (0.75 pt per CSS pixel, the viewBox folded in) with the SVG's top-left at at_pt. A clip-path of one shape makes a clipping group; what cannot be imported as it draws is in the report (see art.svg.preview), never claimed editable. Returns the page, the group's id and the report. Refused, with nothing changed, for a file art.svg.preview refuses, a file with nothing to import, a missing page, or an import that would pass the 100000 nodes a page holds.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            PATH,
            opt(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] of the SVG's top-left corner from the trim box's top-left, y down; [0, 0] when omitted.",
            ),
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The group's name; the file's stem when omitted.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the page's items, bottom first; on top when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art-svg.schema.json#/$defs/SvgImportResult",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: false,
        undoable: true,
        owner: "#907",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.import_svg",
                "Session.import_svg_bytes",
                "Session.insert_svg",
            ],
            ffi: &["Engine.art_svg_import"],
            cli: &["art import-svg"],
            native: &[],
        },
    },
];
