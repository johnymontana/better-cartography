//! Page export (#840): a page's artwork to PNG, SVG or PDF (#848) at its
//! physical size.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[Capability {
    id: "export.page.run",
    version: 1,
    domain: Domain::Export,
    kind: Kind::Job,
    summary: "Export one page (its artwork, bottom first; hidden items left out) to PNG, SVG or PDF at its physical size: a PNG is round(size_pt × dpi / 72) pixels a side with the DPI in its pHYs chunk; an SVG has its viewBox in points and its width and height in mm (or pt), whatever the DPI; a PDF is one page in points with MediaBox/BleedBox the exported box and TrimBox the trim box, DeviceRGB, transparency groups for opacity, blend and clips; text is set from the shaped glyphs in embedded subset fonts with a ToUnicode map, so it can be searched and copied, a halo as stroked outlines (#857); a font whose licence forbids embedding (naming #862) or whose glyphs are colour images, such as emoji, is refused naming it (code font_not_embeddable), and images, gradients and patterns naming #863 and #875 (code unsupported), each a validation problem at /format with nothing written. A blank page exports its blank trim box; include_bleed exports the media box. Runs as an export.page.run job and publishes the file only when complete: Cancel or a failure leaves no new file and an existing one untouched. A page id that does not exist is missing_target. The result's warnings name what was drawn other than as asked, such as a text font that is not installed and was set in the fallback face.",
    arguments: &[
        arg(
            "page_id",
            ValueType::String,
            Unit::None,
            "The page's id (a UUID), as page.tree.list reports it.",
        ),
        arg(
            "path",
            ValueType::Path,
            Unit::None,
            "The output file, an absolute path.",
        ),
        arg(
            "format",
            ValueType::Enum {
                values: &["png", "svg", "pdf"],
            },
            Unit::None,
            "Output format.",
        ),
        opt(
            "dpi",
            ValueType::Number,
            Unit::Dpi,
            "PNG resolution, more than 0 and at most 2400; 150 by default. An SVG or a PDF has none and ignores it.",
        ),
        opt(
            "include_bleed",
            ValueType::Boolean,
            Unit::None,
            "Export the media box (the trim box grown by the page's bleed on every side); false by default.",
        ),
        opt(
            "size_attribute_unit",
            ValueType::Enum {
                values: &["mm", "pt"],
            },
            Unit::None,
            "SVG: the unit of the file's width and height attributes (mm by default); the viewBox is in points either way.",
        ),
    ],
    result: ValueType::Json {
        schema: "art.schema.json#/$defs/PageExport",
    },
    availability: Availability::Implemented,
    effect: Effect::FileOverwrite,
    prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileWrite],
    cancellable: true,
    undoable: false,
    owner: "#840",
    tests: &[
        "export_page_run_matches_session_and_reads_every_argument",
        "export_page_run_refuses_a_missing_page_and_bad_arguments",
        "the_rectangle_exports_at_its_physical_size_and_position_at_every_dpi",
        "the_svg_is_in_points_with_a_physical_size_and_ignores_the_dpi",
        "cancel_leaves_no_file_and_an_existing_file_untouched",
        "the_pdf_matches_the_png_export_and_has_its_boxes",
        "a_page_with_text_exports_to_pdf_with_selectable_text_in_embedded_subset_fonts",
        "a_page_with_an_image_refuses_pdf_and_writes_nothing",
        "a_font_that_forbids_embedding_refuses_pdf_naming_it",
    ],
    bindings: Bindings {
        session: &["Session.prepare_page_export", "Session.export_page"],
        ffi: &["Engine.prepare_page_export", "PageExportJob.run"],
        cli: &["page export"],
        native: &[],
    },
}];
