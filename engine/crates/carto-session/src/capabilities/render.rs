//! Previews and render diagnostics: #506.

use super::prelude::*;

const PNG: Capability = Capability {
    id: "render.png.render",
    version: 1,
    domain: Domain::Render,
    kind: Kind::Inspect,
    summary: "Render the current view, or an extent, to PNG with prepared Final terrain without changing the document; optionally through the GPU path. Legacy Session.render_png, Engine.render_png and carto render refuse visible terrain; carto export and this capability prepare it.",
    arguments: &[
        arg(
            "width",
            ValueType::Json {
                schema: "render-preview.schema.json#/$defs/PreviewSide",
            },
            Unit::Pixels,
            "Requested preview width, 1 to 1024 pixels; use export for larger output.",
        ),
        arg(
            "height",
            ValueType::Json {
                schema: "render-preview.schema.json#/$defs/PreviewSide",
            },
            Unit::Pixels,
            "Requested preview height, 1 to 1024 pixels.",
        ),
        opt(
            "extent",
            ValueType::Json {
                schema: "project.schema.json#/$defs/Bbox",
            },
            Unit::MapUnits,
            "Render this extent instead of the view, widened to the aspect ratio.",
        ),
        opt(
            "gpu",
            ValueType::Boolean,
            Unit::None,
            "Draw with Skia's Metal backend when this build includes offscreen rendering; an unavailable backend never falls back to CPU.",
        ),
    ],
    result: ValueType::Bytes,
    availability: Availability::Implemented,
    effect: Effect::Inspect,
    prerequisites: &[Prerequisite::OpenDocument],
    cancellable: false,
    undoable: false,
    owner: "#506",
    tests: &[
        "render_preview_adapters_match_shared_ir_without_mutation",
        "render_preview_bounds_and_closed_options_are_field_errors",
        "terrain_gpu_preview_uses_actual_final_ir_and_releases_completed_owners",
        "render_png_is_the_png_export",
        "rasters_render_and_nodata_is_transparent",
        "natural_earth_on_another_datum_renders_like_wgs84",
    ],
    bindings: Bindings {
        session: &[
            "Session.render_png",
            "Session.prepare_render_png",
            "Session.capture_map_preview",
            "Session.finish_map_preview",
            "Session.render_png_gpu",
        ],
        ffi: &["Engine.render_png", "Engine.render_map_png"],
        cli: &["render"],
        native: &["MapWindowController.chooseStudioMode", "StudioReview"],
    },
};
const SVG: Capability = Capability {
    id: "render.svg.render",
    version: 1,
    domain: Domain::Render,
    kind: Kind::Inspect,
    summary: "The current view, or an extent, as structured SVG text: one group per layer, feature ids, real text.",
    arguments: &[
        arg(
            "width",
            ValueType::Json {
                schema: "render-preview.schema.json#/$defs/PreviewSide",
            },
            Unit::Points,
            "Requested page width, 1 to 1024 points; use export for larger output.",
        ),
        arg(
            "height",
            ValueType::Json {
                schema: "render-preview.schema.json#/$defs/PreviewSide",
            },
            Unit::Points,
            "Requested page height, 1 to 1024 points.",
        ),
        opt(
            "extent",
            ValueType::Json {
                schema: "project.schema.json#/$defs/Bbox",
            },
            Unit::MapUnits,
            "Render this extent instead of the view.",
        ),
        opt(
            "options",
            ValueType::Json {
                schema: "render-preview.schema.json#/$defs/PreviewSvgOptions",
            },
            Unit::None,
            "SVG writer options.",
        ),
    ],
    result: ValueType::String,
    availability: Availability::Implemented,
    effect: Effect::Inspect,
    prerequisites: &[Prerequisite::OpenDocument],
    cancellable: false,
    undoable: false,
    owner: "#506",
    tests: &[
        "render_preview_adapters_match_shared_ir_without_mutation",
        "render_preview_bounds_and_closed_options_are_field_errors",
        "svg_render_and_export_through_the_engine",
    ],
    bindings: Bindings {
        session: &[
            "Session.render_svg",
            "Session.capture_map_preview",
            "Session.finish_map_preview",
        ],
        ffi: &["Engine.render_svg", "Engine.render_map_svg"],
        cli: &[],
        native: &["MapDocument"],
    },
};

pub(super) const ROWS: &[Capability] = &[
    PNG,
    SVG,
    Capability {
        id: "render.png_remote.render",
        summary: "Render a bounded PNG preview with explicit network authorization; may read remote linked or unrestricted GDAL raster sources, changes no document and writes no files.",
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
        tests: &[
            "render_remote_preview_requires_its_own_network_approval",
            "output_vector_tiles_require_network_authority_and_preserve_cached_compatibility",
        ],
        bindings: Bindings {
            session: &["Session.invoke"],
            ffi: &["Engine.invoke"],
            cli: &["capability invoke"],
            native: &[],
        },
        ..PNG
    },
    Capability {
        id: "render.svg_remote.render",
        summary: "Render a bounded embedded SVG preview with explicit network authorization; may read remote linked or unrestricted GDAL raster sources, changes no document and writes no files.",
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
        tests: &["render_remote_preview_requires_its_own_network_approval"],
        bindings: Bindings {
            session: &["Session.invoke"],
            ffi: &["Engine.invoke"],
            cli: &["capability invoke"],
            native: &[],
        },
        ..SVG
    },
    Capability {
        id: "render.warnings.list",
        version: 1,
        domain: Domain::Render,
        kind: Kind::Inspect,
        summary: "Problems in the last scene drawn that did not stop it, one line each (e.g. style SQL DuckDB rejected).",
        arguments: &[],
        result: ValueType::Array {
            of: &ValueType::String,
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#506",
        tests: &[
            "render_preview_warnings_are_actual_shared_scene_warnings",
            "export_extent_and_warnings",
            "style_sql_warnings_carry_duckdbs_message",
            "style_sql_warnings_carry_duckdbs_message_through_the_engine",
        ],
        bindings: Bindings {
            session: &["Session.last_render_warnings"],
            ffi: &["Engine.last_render_warnings"],
            cli: &[],
            native: &["RenderWarnings", "ExportRunner"],
        },
    },
];
