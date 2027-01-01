//! Immutable, bounded map export shared by the CLI and native application.
mod capture;
mod context;
mod control;
mod layout;
mod publication;
mod raster;
mod render_preview;
mod svg;
mod timing;
pub use capture::{MapExportCapture, MapExportJob, PreparedMapExport};
pub(crate) use capture::{MapPreviewSource, SceneMemory};
pub use context::{
    MapExportAllLayersBounds, MapExportBoundsCapture, MapExportBoundsVerification,
    MapExportCoordinateContext, MapExportExtentMode,
};
pub use control::MapExportControl;
pub use layout::ExportLayout;
pub(crate) use publication::StagedExport;
pub use publication::{ExportCommitState, ExportPublication};
pub use raster::MapExportResult;
pub(crate) use raster::record_outcome_with_result;
#[cfg(test)]
pub(crate) use raster::{record_outcome, recovery_required_result};
pub use render_preview::{MAX_PREVIEW_SIDE, MapPreview};
pub(crate) use render_preview::{PreviewSvgOptions, preview_schema_file_contents};
pub use timing::MapExportTimings;

use crate::{ExportSize, RasterExportOptions, RasterFormat, SessionError, SvgExportOptions};
pub use carto_core::LayerId;
use carto_core::{Bbox, style::Color};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MapExportFormat {
    Raster {
        format: RasterFormat,
        bits: u8,
        background: Option<Color>,
        world_file: bool,
    },
    Svg(SvgExportOptions),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapExportOptions {
    pub size: ExportSize,
    pub extent: Option<Bbox>,
    pub format: MapExportFormat,
    /// None exports the map. Some exports only the pipeline's color relief,
    /// with opacity 1/normal blend and no inherited group effects or backdrop.
    pub terrain_layer: Option<LayerId>,
}

impl From<RasterExportOptions> for MapExportOptions {
    fn from(o: RasterExportOptions) -> Self {
        Self {
            size: o.size,
            extent: o.extent,
            terrain_layer: None,
            format: MapExportFormat::Raster {
                format: o.format,
                bits: o.bits,
                background: o.background,
                world_file: o.world_file,
            },
        }
    }
}

impl crate::Session {
    /// The bounded terrain export path is additive. Terrain-free M1 maps retain
    /// their existing asset/vector-tile exporter capabilities unless a caller
    /// explicitly requests the new physical SVG page API.
    pub fn has_terrain_layers(&self) -> bool {
        fn contains(layers: &[carto_core::Layer]) -> bool {
            layers.iter().any(|layer| match &layer.kind {
                carto_core::LayerKind::Terrain { .. } => true,
                carto_core::LayerKind::Group { children } => contains(children),
                _ => false,
            })
        }
        contains(&self.project.layers)
    }
}

impl MapExportOptions {
    /// Resolve a legacy SVG scene-size request to a physical page. CSS pixels
    /// are 1/96 inch; pt/mm output has historically interpreted scene lengths as
    /// 1/72-inch points. Embedded raster DPI never changes this physical size.
    pub fn svg_scene_size(width: u32, height: u32, dpi: f64, unit: crate::SvgUnit) -> ExportSize {
        let units_per_inch = if unit == crate::SvgUnit::Px { 96. } else { 72. };
        ExportSize::Page {
            width_mm: f64::from(width) * 25.4 / units_per_inch,
            height_mm: f64::from(height) * 25.4 / units_per_inch,
            dpi,
        }
    }

    pub fn validate(&self) -> Result<(), SessionError> {
        let dimensions = self.size.pixels()?;
        match self.format {
            MapExportFormat::Raster {
                format,
                bits,
                background,
                world_file,
            } => {
                if let Some(problem) = (RasterExportOptions {
                    format,
                    bits,
                    background,
                    world_file,
                    size: self.size,
                    extent: self.extent,
                })
                .problem(dimensions)
                {
                    return Err(SessionError::Other(problem));
                }
            }
            MapExportFormat::Svg(options) => options.check_page(dimensions.0, dimensions.1)?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod metadata_tests;

#[cfg(test)]
mod dpi_tests;

#[cfg(test)]
mod shoreline_tests;

#[cfg(test)]
mod tint_dpi_tests;

#[cfg(test)]
mod timing_tests;

#[cfg(test)]
mod row_admission_tests;

#[cfg(test)]
mod cancel_tests;

#[cfg(test)]
mod s7;
