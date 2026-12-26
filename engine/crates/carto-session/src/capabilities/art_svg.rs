//! Editable SVG import (#907, #909). Preview reports what can be
//! converted. The native review holds the exact prepared artwork and
//! assets privately until the user applies them in one undo step.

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
    "filters_and_active_content_are_reported_but_text_stays_editable",
    "a_single_shape_clips_and_multiple_shapes_form_an_editable_union",
    "spans_keep_utf8_positions_and_report_substitution_and_mixed_path_styles",
    "poster_survives_svg_export_and_reimport_as_editable_artwork",
    "preview_refusal_save_undo_and_redo_keep_asset_ownership_atomic",
    "foreign_image_payloads_are_inert_and_repeated_text_is_bounded",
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
        summary: "Report the file's canvas size in points, viewBox, unit, SHA-256, art and path node counts, editable elements and approximations without inserting anything. Reports missing fonts, unsupported paint and effects, skipped content and external references. External URLs and files are never resolved. Only bounded local SVG files up to 16 MiB are accepted. SVGZ is refused. XML size, nesting, entity and reference expansion and image decoding are bounded.",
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
            ffi: &[
                "Engine.art_svg_preview",
                "Engine.art_svg_prepare",
                "Engine.art_svg_prepare_paste",
                "PreparedSvgReview.report_json",
            ],
            cli: &["art import-svg"],
            native: &["LayoutSVGReport.review"],
        },
    },
    Capability {
        id: "art.svg.import",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Import SVG artwork onto a page in one undo step. The group maps the viewBox into points at at_pt (0.75 pt per CSS pixel). Paths, text and runs, path text, clips, masks, simple patterns and embedded PNG and JPEG images use fresh artwork IDs and managed assets. Linked images are skipped. Mixed path text uses the first style. Unsupported paints including gradients use an average colour. Returns the page, group ID and compatibility report. A refused file, empty import, invalid page, node limit or package size limit leaves artwork and assets unchanged.",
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
            ffi: &["Engine.art_svg_import", "Engine.art_svg_apply"],
            cli: &["art import-svg"],
            native: &[
                "MapWindowController.importEditableSVG",
                "LayoutWorkspaceModel.importSVG",
                "LayoutWorkspaceModel.reviewSVG",
            ],
        },
    },
];
