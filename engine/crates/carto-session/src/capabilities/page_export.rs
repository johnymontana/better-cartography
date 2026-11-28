//! Page export (#840): a page's artwork to PNG, SVG or PDF (#848) at its
//! physical size; several pages into one PDF with optional content per
//! frame layer (#863).

use super::prelude::*;

/// `pdfx` (#899): the PDF/X standard, on both rows.
const PDFX: Parameter = opt(
    "pdfx",
    ValueType::Enum {
        values: &["none", "x4"],
    },
    Unit::None,
    "PDF only: x4 writes PDF/X-4 (ISO 15930-7:2010) — the output intent's ICC profile embedded, XMP metadata, GTS_PDFXVersion and Trapped, a file identifier, RGB as ICCBased sRGB, CMYK and spot inks and transparency kept live; none (the default) a plain PDF. Refused before any job or file at /pdfx: for PNG or SVG, or a spot ink or DeviceCMYK under an RGB output intent (code pdfx_incompatible), or without an output intent that resolves to an output ('prtr') CMYK or RGB ICC profile (code pdfx_output_intent).",
);

/// `output_intent` (#899): the PDF/X output intent's profile.
const OUTPUT_INTENT: Parameter = opt(
    "output_intent",
    ValueType::String,
    Unit::None,
    "With pdfx x4: the output intent's profile, asset:<name>.icc, an output ('prtr') ICC profile of the press among the package's assets; the document's working CMYK profile when absent. Refused without pdfx x4 (code pdfx_incompatible).",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "export.frame_raster.run",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Job,
        summary: "Export a rotated map frame or a single-frame page as PNG or GeoTIFF with its frame CRS and affine transform.",
        arguments: &[
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "Absolute image destination. Optional world and projection sidecars share the stem.",
            ),
            arg(
                "options",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FrameRasterOptions",
                },
                Unit::None,
                "Choose a frame alone (excluding parent placement, other artwork and page bleed), or a complete page containing exactly one visible frame and no other frames. Set format, DPI and whether to write pixel-centre world and projection sidecars. Georeferenced PNG includes GDAL .png.aux.xml metadata. The result reports all four outer pixel corners.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/FrameRasterExport",
        },
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileWrite],
        cancellable: true,
        undoable: false,
        owner: "#898",
        tests: &[
            "rotated_frame_samples_and_scoped_page_georeferencing",
            "frame_raster_registry_reads_every_argument",
        ],
        bindings: Bindings {
            session: &[
                "Session.prepare_frame_raster",
                "Session.frame_raster_targets",
            ],
            ffi: &[
                "Engine.prepare_frame_raster",
                "Engine.frame_raster_targets",
                "FrameRasterJob.run",
            ],
            cli: &["page export"],
            native: &["PageExportSheet", "PageExportRunner"],
        },
    },
    Capability {
        id: "export.page.run",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Job,
        summary: "Export one page (its artwork, bottom first; hidden items left out) to PNG, SVG or PDF at its physical size: a PNG is round(size_pt × dpi / 72) pixels a side with the DPI in its pHYs chunk; an SVG has its viewBox in points and its width and height in mm (or pt), whatever the DPI; a PDF is one page in points with MediaBox/BleedBox the exported box and TrimBox the trim box, DeviceRGB, transparency groups for opacity, blend and clips; artwork painted in CMYK is ICCBased in the CMYK profile it is read in (DeviceCMYK without one), a spot ink a Separation named after the ink with its alternate and a tint transform, an overprinting slot an ExtGState with op/OP and OPM 1, and a page with any of them blends in DeviceCMYK (#868); text is set from the shaped glyphs in embedded subset fonts with a ToUnicode map, so it can be searched and copied, a halo as stroked outlines (#857); images (raster layers, a map frame's terrain rendered at 300 dpi) are image XObjects at their own pixel size with their alpha as a soft mask, and each layer a map frame draws is an optional content group named \"<frame> / <layer>\", on by default (#863); linear and radial gradients are axial and radial shadings with their stop alphas as a soft mask, and image patterns coloured tiling patterns sampled as the PNG samples them (#875); a font whose licence forbids embedding (unless fonts is outline_all, #862) or whose glyphs are colour images, such as emoji, is refused naming it (code font_not_embeddable), and for good a spot ink under a gradient, a pattern or a blend mode other than normal, or named as a colorant PDF reserves (All, None, Cyan, Magenta, Yellow, Black), naming the artwork (code unsupported), each a validation problem at /format with nothing written. A blank page exports its blank trim box; include_bleed exports the media box. Runs as an export.page.run job and publishes the file only when complete: Cancel or a failure leaves no new file and an existing one untouched. A page id that does not exist is missing_target. The result's warnings name what was drawn other than as asked, such as a text font that is not installed and was set in the fallback face, an sRGB slot set to overprint, or an overprint inside a group with a blend mode other than normal, which PDF knocks out, or a spot ink painted with two alternates. With pdfx x4 the PDF is PDF/X-4 (#899, ADR 0016) for the output intent output_intent names, or the document's working CMYK profile: refused before any job or file at /pdfx when that is missing or no output ('prtr') CMYK or RGB ICC profile (code pdfx_output_intent), for PNG or SVG, or when a spot ink or DeviceCMYK meets an RGB output intent (code pdfx_incompatible); the result's pdfx names the standard and output intent.",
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
                "PNG output resolution (default 150) or localized PDF effect resolution (default 300), above 0 and at most 2400 dots per inch. SVG uses its physical size.",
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
            PDFX,
            OUTPUT_INTENT,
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
            "export_page_run_writes_pdfx_and_refuses_incompatible_presets",
            "a_pdfx_page_export_meets_the_checklist_and_reports_its_output_intent",
            "an_rgb_output_intent_with_a_spot_is_refused_and_writes_nothing",
            "a_cmyk_pdfx_page_with_spots_transparency_text_and_layers_meets_the_checklist",
            "broken_files_fail_the_checklist_for_the_intended_reason",
            "the_font_policy_outlines_or_refuses_the_substitution_fixture",
            "page_ranges_resolve_numbers_ids_reversed_ranges_all_and_en_dash",
        ],
        bindings: Bindings {
            session: &[
                "Session.prepare_page_export",
                "Session.export_page",
                "Session.prepare_page_export_pdfx",
                "Session.export_page_pdfx",
                "Session.resolve_page",
            ],
            ffi: &["Engine.prepare_page_export", "PageExportJob.run"],
            cli: &["page export"],
            native: &["PageExportRunner"],
        },
    },
    Capability {
        id: "export.pages.run",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Job,
        summary: "Export several pages, or all of them, into one PDF, in the order given: each page at its own size in points with its own MediaBox and BleedBox (the exported box) and TrimBox (the trim box), so an A2 and an A4 page share a file; drawn as export.page.run draws a PDF page (vector paths, embedded subset fonts, transparency groups and blend modes, gradients as shadings and image patterns as tiling patterns, CMYK and spot inks as process colour and Separations with overprint, #868). Images (raster layers, a map frame's terrain rendered at 300 dpi, or the highest resolution within 16,777,216 pixels for a larger frame) are image XObjects at their own pixel size with their alpha as a soft mask. Each layer a visible map frame draws is an optional content group named \"<frame> / <layer>\", its labels in it, on by default; hidden layers are not drawn and have none, and the Layers panel nests each frame's layers under its name. Each page lists its size, layers and rasterized effect regions with physical bounds and DPI. Vector soft masks preserve ordered knockouts. What the PDF cannot encode on any page is refused before any job or file, naming the page: a font that forbids embedding (unless fonts is outline_all, #862) or a colour font (code font_not_embeddable), a spot ink under a gradient, a pattern or a blend mode other than normal, or named as a colorant PDF reserves (All, None, Cyan, Magenta, Yellow, Black) (code unsupported), each at /format; under fonts refuse, text not set as asked at /fonts (#862). Runs as an export.pages.run job and publishes the file only when complete: Cancel or a failure leaves no new file and an existing one untouched. A page id that does not exist is missing_target; an empty list or a page listed twice is range at /page_ids. With pdfx x4 the file is PDF/X-4 (#899) as export.page.run writes it, a page whose paint the output intent cannot carry refused naming the page.",
        arguments: &[
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "The output PDF, an absolute path ending in .pdf.",
            ),
            opt(
                "dpi",
                ValueType::Number,
                Unit::Dpi,
                "Resolution in dots per inch for localized effect regions. Default 300.",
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
            PDFX,
            OUTPUT_INTENT,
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
            "export_pages_run_writes_pdfx_and_names_a_refused_page",
            "a_cmyk_pdfx_page_with_spots_transparency_text_and_layers_meets_the_checklist",
            "several_pages_follow_the_font_policy",
            "page_ranges_resolve_numbers_ids_reversed_ranges_all_and_en_dash",
            "page_ranges_refuse_out_of_range_empty_items_and_pass_duplicates_to_prepare",
            "pages_export_runs_off_the_engine_and_cancel_keeps_an_existing_pdf_byte_identical",
            "a_held_pages_export_is_cancelled_through_its_listener",
        ],
        bindings: Bindings {
            session: &[
                "Session.prepare_pages_export",
                "Session.export_pages",
                "Session.prepare_pages_export_pdfx",
                "Session.export_pages_pdfx",
                "Session.resolve_page_range",
            ],
            ffi: &[
                "Engine.prepare_pages_export",
                "Engine.prepare_pages_export_at_dpi",
                "PagesExportJob.run",
                "Engine.resolve_page_range",
            ],
            cli: &["page export"],
            native: &[
                "MapWindowController.exportPages",
                "PageExportSheet",
                "PageExportRunner",
            ],
        },
    },
];
