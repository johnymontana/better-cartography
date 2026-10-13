//! Previews and render diagnostics: #506.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "render.png.render",
        version: 1,
        domain: Domain::Render,
        kind: Kind::Inspect,
        summary: "Render the current view, or an extent, to PNG without changing the document; optionally through the GPU path.",
        arguments: &[
            arg("width", ValueType::Integer, Unit::Pixels, "Image width."),
            arg("height", ValueType::Integer, Unit::Pixels, "Image height."),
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
                "Draw with Skia's Metal backend, as the canvas does.",
            ),
        ],
        result: ValueType::Bytes,
        availability: pending("#506"),
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#506",
        tests: &[
            "render_png_is_the_png_export",
            "rasters_render_and_nodata_is_transparent",
            "natural_earth_on_another_datum_renders_like_wgs84",
        ],
        bindings: Bindings {
            session: &[
                "Session.render_png",
                "Session.prepare_render_png",
                "Session.render_png_gpu",
            ],
            ffi: &["Engine.render_png"],
            cli: &["render"],
            native: &[],
        },
    },
    Capability {
        id: "render.svg.render",
        version: 1,
        domain: Domain::Render,
        kind: Kind::Inspect,
        summary: "The current view, or an extent, as structured SVG text: one group per layer, feature ids, real text.",
        arguments: &[
            arg("width", ValueType::Integer, Unit::Points, "Page width."),
            arg("height", ValueType::Integer, Unit::Points, "Page height."),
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
                ValueType::Object {
                    doc: "precision, unit, illustrator, outline_text",
                },
                Unit::None,
                "SVG writer options.",
            ),
        ],
        result: ValueType::String,
        availability: pending("#506"),
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#506",
        tests: &["svg_render_and_export_through_the_engine"],
        bindings: Bindings {
            session: &["Session.render_svg"],
            ffi: &["Engine.render_svg"],
            cli: &[],
            native: &["MapDocument"],
        },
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
        availability: pending("#506"),
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#506",
        tests: &[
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
