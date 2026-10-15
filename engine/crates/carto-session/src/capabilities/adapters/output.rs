//! Output parameters are translated once into the established map exporter.
use crate::capabilities::registry::{Arguments, Handler, Reply};
use crate::map_export::{ExportLayout, MapExportExtentMode, MapExportFormat, MapExportOptions};
use crate::{Bbox, ExportSize, RasterFormat, Session, SessionError, SvgExportOptions, SvgUnit};
use serde_json::{Value, json};
use std::path::PathBuf;

pub(crate) struct OutputOptions {
    pub path: PathBuf,
    pub options: MapExportOptions,
    pub mode: MapExportExtentMode,
    pub legacy_svg_size: Option<(u32, u32)>,
}
fn positive(a: &mut Arguments, name: &str, value: f64) -> Result<f64, SessionError> {
    if value.is_finite() && value > 0. {
        Ok(value)
    } else {
        Err(a.refuse(name, "range", "must be finite and greater than zero".into()))
    }
}
fn side(a: &mut Arguments, name: &str, value: Option<u32>) -> Result<u32, SessionError> {
    let value =
        value.ok_or_else(|| a.refuse(name, "required", "both dimensions are required".into()))?;
    if value == 0 {
        return Err(a.refuse(name, "range", "must be greater than zero".into()));
    }
    Ok(value)
}
pub(crate) fn size(a: &mut Arguments, svg: Option<SvgUnit>) -> Result<ExportSize, SessionError> {
    let width: Option<u32> = a.opt("width")?;
    let height: Option<u32> = a.opt("height")?;
    let page_width = a.opt_f64("page_width")?;
    let page_height = a.opt_f64("page_height")?;
    let dpi = a.opt_f64("dpi")?.unwrap_or(72.);
    let dpi = positive(a, "dpi", dpi)?;
    if page_width.is_some() || page_height.is_some() {
        if width.is_some() || height.is_some() {
            return Err(a.refuse(
                "page_width",
                "exclusive",
                "choose pixel/scene dimensions or physical page dimensions".into(),
            ));
        }
        let w = page_width.ok_or_else(|| {
            a.refuse(
                "page_width",
                "required",
                "both page dimensions are required".into(),
            )
        })?;
        let h = page_height.ok_or_else(|| {
            a.refuse(
                "page_height",
                "required",
                "both page dimensions are required".into(),
            )
        })?;
        return Ok(ExportSize::Page {
            width_mm: positive(a, "page_width", w)?,
            height_mm: positive(a, "page_height", h)?,
            dpi,
        });
    }
    let width = side(a, "width", width)?;
    let height = side(a, "height", height)?;
    Ok(match svg {
        Some(unit) => MapExportOptions::svg_scene_size(width, height, dpi, unit),
        None => ExportSize::Pixels { width, height, dpi },
    })
}
pub(crate) fn extent(
    a: &mut Arguments,
) -> Result<(MapExportExtentMode, Option<Bbox>), SessionError> {
    let mode = match a
        .opt_str("extent_mode")?
        .as_deref()
        .unwrap_or("current_view")
    {
        "current_view" => MapExportExtentMode::CurrentView,
        "all_layers" => MapExportExtentMode::AllLayers,
        "custom" => MapExportExtentMode::Custom,
        _ => unreachable!("schema checked"),
    };
    let extent: Option<Bbox> = a.opt("extent")?;
    if mode == MapExportExtentMode::Custom && extent.is_none() {
        return Err(a.refuse(
            "extent",
            "required",
            "custom mode requires an extent".into(),
        ));
    }
    if mode != MapExportExtentMode::Custom && extent.is_some() {
        return Err(a.refuse(
            "extent",
            "exclusive",
            "an explicit extent requires custom mode".into(),
        ));
    }
    if extent.is_some_and(|e| !e.is_valid() || !e.width().is_finite() || !e.height().is_finite()) {
        return Err(a.refuse(
            "extent",
            "range",
            "finite increasing bounds are required".into(),
        ));
    }
    Ok((mode, extent))
}
pub(crate) fn options(a: &mut Arguments, id: &str) -> Result<OutputOptions, SessionError> {
    let path = PathBuf::from(a.str("path")?);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(a.refuse(
            "path",
            "destination",
            "choose an absolute output file path".into(),
        ));
    }
    let format = if id.starts_with("export.svg") {
        let precision: usize = a.opt("precision")?.unwrap_or(2);
        if precision > 6 {
            return Err(a.refuse("precision", "range", "must be 0 to 6".into()));
        }
        MapExportFormat::Svg(SvgExportOptions {
            precision,
            unit: match a.opt_str("size_attribute_unit")?.as_deref().unwrap_or("px") {
                "px" => SvgUnit::Px,
                "pt" => SvgUnit::Pt,
                "mm" => SvgUnit::Mm,
                _ => unreachable!(),
            },
            illustrator: a.opt_bool("illustrator")?.unwrap_or(false),
            link_images: a.opt_bool("link_images")?.unwrap_or(false),
            outline_text: a.opt_bool("outline_text")?.unwrap_or(false),
            extent: None,
        })
    } else {
        let format = a.str("format")?;
        let compression = a.opt_str("compression")?;
        let bits: u8 = a.opt("bits")?.unwrap_or(8);
        let quality: Option<u8> = a.opt("quality")?;
        let transparent = a.opt_bool("transparent")?.unwrap_or(false);
        let world_file = a.opt_bool("world_file")?.unwrap_or(false);
        if format != "tiff" && (compression.is_some() || bits != 8) {
            return Err(a.refuse(
                "bits",
                "format",
                "bit depth and compression apply only to TIFF".into(),
            ));
        }
        if format != "jpeg" && quality.is_some() {
            return Err(a.refuse("quality", "format", "quality applies only to JPEG".into()));
        }
        if format == "jpeg" && transparent {
            return Err(a.refuse("transparent", "format", "JPEG requires opaque paper".into()));
        }
        if ![8, 16].contains(&bits) {
            return Err(a.refuse("bits", "range", "TIFF supports 8 or 16 bits".into()));
        }
        let format = match format.as_str() {
            "png" => RasterFormat::Png,
            "tiff" => RasterFormat::Tiff {
                compression: match compression.as_deref().unwrap_or("lzw") {
                    "lzw" => crate::TiffCompression::Lzw,
                    "deflate" => crate::TiffCompression::Deflate,
                    "none" => crate::TiffCompression::None,
                    _ => unreachable!(),
                },
            },
            "jpeg" => {
                let quality = quality.unwrap_or(85);
                if !(1..=100).contains(&quality) {
                    return Err(a.refuse("quality", "range", "must be 1 to 100".into()));
                }
                RasterFormat::Jpeg { quality }
            }
            _ => unreachable!(),
        };
        MapExportFormat::Raster {
            format,
            bits,
            background: (!transparent).then_some(carto_core::style::Color::WHITE),
            world_file,
        }
    };
    let terrain_layer: Option<carto_core::LayerId> = a.opt("terrain_layer")?;
    let size = size(
        a,
        match format {
            MapExportFormat::Svg(o) => Some(o.unit),
            _ => None,
        },
    )?;
    let (mode, extent) = extent(a)?;
    let options = MapExportOptions {
        size,
        extent,
        format,
        terrain_layer,
    };
    options.validate()?;
    let legacy_svg_size = if id.starts_with("export.svg") && a.opt_f64("page_width")?.is_none() {
        Some((a.get("width")?, a.get("height")?))
    } else {
        None
    };
    Ok(OutputOptions {
        path,
        options,
        mode,
        legacy_svg_size,
    })
}
fn run(s: &mut Session, a: &mut Arguments, id: &'static str) -> Result<Reply, SessionError> {
    let invocation = crate::output::prepare(s, id, a)?;
    Ok(Reply::Outcome(
        s.complete_output_inline(invocation).into_outcome(),
    ))
}
fn raster(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "export.raster.run")
}
fn svg(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "export.svg.run")
}
fn terrain(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        json!(s.has_terrain_layers()),
        "Whether terrain is present",
    ))
}
fn extent_check_for(
    s: &mut Session,
    a: &mut Arguments,
    operation: &'static str,
) -> Result<Reply, SessionError> {
    let invocation = crate::output::prepare_extent(s, operation, a)?;
    Ok(Reply::Outcome(
        s.complete_extent_inline(invocation).into_outcome(),
    ))
}
fn extent_check(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    extent_check_for(s, a, "export.extent.check")
}
fn extent_remote(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    extent_check_for(s, a, "export.extent_remote.check")
}
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum SizeInput {
    Pixels {
        #[schemars(range(min = 1))]
        width: u32,
        #[schemars(range(min = 1))]
        height: u32,
        #[schemars(range(min = 0.))]
        dpi: f64,
    },
    Page {
        #[schemars(range(min = 0.))]
        width_mm: f64,
        #[schemars(range(min = 0.))]
        height_mm: f64,
        #[schemars(range(min = 0.))]
        dpi: f64,
    },
}
fn layout(_: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let size = match a.get::<SizeInput>("size")? {
        SizeInput::Pixels { width, height, dpi } => ExportSize::Pixels { width, height, dpi },
        SizeInput::Page {
            width_mm,
            height_mm,
            dpi,
        } => ExportSize::Page {
            width_mm,
            height_mm,
            dpi,
        },
    };
    size.pixels()
        .map_err(|e| a.refuse("size", "range", e.to_string()))?;
    let layout = ExportLayout::new(size, a.get("extent")?)
        .map_err(|e| a.refuse("extent", "range", e.to_string()))?;
    Ok(Reply::value(
        layout_value(&layout),
        "Physical export lattice; map unchanged",
    ))
}
pub(crate) fn layout_value(l: &ExportLayout) -> Value {
    json!({"width":l.width,"height":l.height,"dpi":l.dpi,"page_points":l.page_points,"extent":l.extent,"pixel_size":l.pixel_size(),"geo_transform":l.geo_transform()})
}
fn timing(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let job_id = a.str("job_id")?;
    let record = s
        .job_record(&job_id)
        .ok_or_else(|| a.refuse("job_id", "missing_target", "unknown job".into()))?;
    let value = record
        .result
        .as_ref()
        .and_then(|r| r.get("timings"))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(Reply::value(
        value,
        "Recorded export timings; null when not enabled or not settled",
    ))
}
fn raster_remote(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "export.raster_remote.run")
}
fn svg_remote(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a, "export.svg_remote.run")
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("export.raster.run", raster),
    ("export.raster_remote.run", raster_remote),
    ("export.svg_remote.run", svg_remote),
    ("export.svg.run", svg),
    ("export.terrain.check", terrain),
    ("export.extent.check", extent_check),
    ("export.extent_remote.check", extent_remote),
    ("export.layout.get", layout),
    ("export.timing.get", timing),
];

pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<SizeInput>();
    let mut text = serde_json::to_string_pretty(&schema).expect("output size schema serializes");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests;
