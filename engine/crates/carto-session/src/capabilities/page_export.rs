//! Page export (#840): a page's artwork to PNG, SVG or PDF (#848) at its
//! physical size; several pages into one PDF with optional content per
//! frame layer (#863).

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "export.page.run",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Job,
        summary: "Export one page (its artwork, bottom first; hidden items left out) to PNG, SVG or PDF at its physical size: a PNG is round(size_pt × dpi / 72) pixels a side with the DPI in its pHYs chunk; an SVG has its viewBox in points and its width and height in mm (or pt), whatever the DPI; a PDF is one page in points with MediaBox/BleedBox the exported box and TrimBox the trim box, DeviceRGB, transparency groups for opacity, blend and clips; text is set from the shaped glyphs in embedded subset fonts with a ToUnicode map, so it can be searched and copied, a halo as stroked outlines (#857); images (raster layers, a map frame's terrain rendered at 300 dpi) are image XObjects at their own pixel size with their alpha as a soft mask, and each layer a map frame draws is an optional content group named \"<frame> / <layer>\", on by default (#863); linear and radial gradients are axial and radial shadings with their stop alphas as a soft mask, and image patterns coloured tiling patterns sampled as the PNG samples them (#875); a font whose licence forbids embedding (unless fonts is outline_all, #862) or whose glyphs are colour images, such as emoji, is refused naming it (code font_not_embeddable), a validation problem at /format with nothing written. A blank page exports its blank trim box; include_bleed exports the media box. Runs as an export.page.run job and publishes the file only when complete: Cancel or a failure leaves no new file and an existing one untouched. A page id that does not exist is missing_target. The result's warnings name what was drawn other than as asked, such as a text font that is not installed and was set in the fallback face.",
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
            opt(
                "fonts",
                ValueType::Enum {
                    values: &["embed", "outline_all", "refuse"],
                },
                Unit::None,
                "PDF (#862): embed subsets of the text's fonts (the default); outline_all, every glyph a filled outline and no font in the file, so a font whose licence forbids embedding exports; or refuse, which refuses (at /fonts, code font_substituted or missing_glyphs) text whose family is not installed or with characters no installed font has, before anything is written. A PNG or an SVG takes only embed (it draws the glyphs).",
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
            "a_page_with_a_raster_layer_exports_to_pdf_with_its_image_and_layers",
            "a_font_that_forbids_embedding_refuses_pdf_naming_it",
            "the_font_policy_outlines_or_refuses_the_substitution_fixture",
        ],
        bindings: Bindings {
            session: &["Session.prepare_page_export", "Session.export_page"],
            ffi: &["Engine.prepare_page_export", "PageExportJob.run"],
            cli: &["page export"],
            native: &[],
        },
    },
    Capability {
        id: "export.pages.run",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Job,
        summary: "Export several pages, or all of them, into one PDF, in the order given: each page at its own size in points with its own MediaBox and BleedBox (the exported box) and TrimBox (the trim box), so an A2 and an A4 page share a file; drawn as export.page.run draws a PDF page (vector paths, embedded subset fonts, transparency groups and blend modes, gradients as shadings and image patterns as tiling patterns). Images (raster layers, a map frame's terrain rendered at 300 dpi, or the highest resolution within 16,777,216 pixels for a larger frame) are image XObjects at their own pixel size with their alpha as a soft mask. Each layer a visible map frame draws is an optional content group named \"<frame> / <layer>\", its labels in it, on by default; hidden layers are not drawn and have none, and the Layers panel nests each frame's layers under its name. The result lists each page's size and its layers. What the PDF cannot encode on any page is refused before any job or file, naming the page: a font that forbids embedding (unless fonts is outline_all, #862) or a colour font (code font_not_embeddable), CMYK or spot colours (code unsupported), each at /format; under fonts refuse, text not set as asked at /fonts (#862). Runs as an export.pages.run job and publishes the file only when complete: Cancel or a failure leaves no new file and an existing one untouched. A page id that does not exist is missing_target; an empty list or a page listed twice is range at /page_ids.",
        arguments: &[
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "The output PDF, an absolute path ending in .pdf.",
            ),
            opt(
                "page_ids",
                ValueType::Array {
                    of: &ValueType::String,
                },
                Unit::None,
                "The pages' ids (UUIDs, as page.tree.list reports them), in the file's order; every page in page order when absent.",
            ),
            opt(
                "include_bleed",
                ValueType::Boolean,
                Unit::None,
                "Export each page's media box (its trim box grown by its bleed on every side); false by default.",
            ),
            opt(
                "fonts",
                ValueType::Enum {
                    values: &["embed", "outline_all", "refuse"],
                },
                Unit::None,
                "Every page's text (#862), as export.page.run's fonts: embed subsets of its fonts (the default); outline_all, every glyph a filled outline and no font in the file; or refuse text whose family is not installed or with characters no installed font has (at /fonts, code font_substituted or missing_glyphs, naming the page), before anything is written.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/PagesExport",
        },
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileWrite],
        cancellable: true,
        undoable: false,
        owner: "#863",
        tests: &[
            "export_pages_run_matches_session_and_reads_every_argument",
            "export_pages_run_refuses_missing_pages_and_bad_arguments",
            "pages_export_one_pdf_with_each_page_its_size_and_frame_layers",
            "the_two_page_fixture_exports_one_pdf_with_its_layers_and_terrain",
            "a_refused_page_names_itself_and_cancel_leaves_no_file",
            "several_pages_follow_the_font_policy",
        ],
        bindings: Bindings {
            session: &["Session.prepare_pages_export", "Session.export_pages"],
            ffi: &[],
            cli: &["page export"],
            native: &[],
        },
    },
];
