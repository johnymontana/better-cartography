use crate::{ExportSize, SessionError};
use carto_core::Bbox;
use carto_render::{Viewport, terrain_scene::TerrainOutputGrid};

/// Physical page and map footprint resolved before rounding the pixel counts.
/// Independent axis spacings preserve this footprint at every requested DPI.
/// A tile retains the global origin plus integer offsets: it never rebases the
/// floating-point origin, so odd/reversed partitions sample identical positions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExportLayout {
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    pub page_points: [f64; 2],
    pub extent: Bbox,
}

impl ExportLayout {
    pub fn new(size: ExportSize, requested: Bbox) -> Result<Self, SessionError> {
        let invalid = || SessionError::Other("invalid or unrepresentable export layout".into());
        let (width, height) = size.pixels()?;
        let dpi = size.dpi();
        let page_points = match size {
            ExportSize::Pixels { .. } => {
                [f64::from(width) * 72. / dpi, f64::from(height) * 72. / dpi]
            }
            ExportSize::Page {
                width_mm,
                height_mm,
                ..
            } => [width_mm * 72. / 25.4, height_mm * 72. / 25.4],
        };
        if [
            requested.min_x,
            requested.min_y,
            requested.max_x,
            requested.max_y,
        ]
        .iter()
        .any(|n| !n.is_finite())
            || !requested.width().is_finite()
            || requested.width() <= 0.
            || !requested.height().is_finite()
            || requested.height() <= 0.
            || page_points
                .iter()
                .any(|v| !v.is_finite() || *v <= 0. || *v > f64::from(u32::MAX))
        {
            return Err(invalid());
        }
        let extent = requested.fit_aspect(page_points[0] / page_points[1]);
        if !extent.is_valid() {
            return Err(invalid());
        }
        let layout = Self {
            width,
            height,
            dpi,
            page_points,
            extent,
        };
        layout.grid(0, 0, width, height)?;
        Ok(layout)
    }

    pub fn pixel_size(&self) -> [f64; 2] {
        [
            self.extent.width() / f64::from(self.width),
            self.extent.height() / f64::from(self.height),
        ]
    }

    pub fn pixels_per_point(&self) -> [f64; 2] {
        [
            f64::from(self.width) / self.page_points[0],
            f64::from(self.height) / self.page_points[1],
        ]
    }

    pub fn geo_transform(&self) -> [f64; 6] {
        let [x, y] = self.pixel_size();
        [self.extent.min_x, x, 0., self.extent.max_y, 0., -y]
    }

    pub fn grid(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<TerrainOutputGrid, SessionError> {
        if width == 0
            || height == 0
            || x.checked_add(width).is_none_or(|end| end > self.width)
            || y.checked_add(height).is_none_or(|end| end > self.height)
        {
            return Err(SessionError::Other(
                "export tile lies outside the global pixel lattice".into(),
            ));
        }
        let points = [
            self.page_points[0] / f64::from(self.width),
            self.page_points[1] / f64::from(self.height),
        ];
        let grid = TerrainOutputGrid {
            width,
            height,
            origin: [self.extent.min_x, self.extent.max_y],
            step: self.pixel_size(),
            offset: [x, y],
            dest: [
                f64::from(x) * points[0],
                f64::from(y) * points[1],
                f64::from(width) * points[0],
                f64::from(height) * points[1],
            ],
        };
        grid.validate()?;
        Ok(grid)
    }

    /// Existing vector/label IR uses integral point viewport dimensions. Extend
    /// only its query/layout margin to the next point while preserving the exact
    /// physical scale. Writers clip to page_points, never refit this viewport.
    pub fn viewport(&self) -> Viewport {
        let width_px = self.page_points[0].ceil() as u32;
        let height_px = self.page_points[1].ceil() as u32;
        let unit = self.extent.width() / self.page_points[0];
        Viewport {
            extent: Bbox::new(
                self.extent.min_x,
                self.extent.max_y - f64::from(height_px) * unit,
                self.extent.min_x + f64::from(width_px) * unit,
                self.extent.max_y,
            ),
            width_px,
            height_px,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finite_source_bounds_with_overflowing_aspect_fit_are_refused() {
        let source = Bbox::new(0.0, 0.0, 1.0, 1e308);
        assert!(source.is_valid());
        assert!(
            ExportLayout::new(
                ExportSize::Pixels {
                    width: 2,
                    height: 1,
                    dpi: 72.0
                },
                source,
            )
            .is_err()
        );
    }

    #[test]
    fn physical_extent_precedes_dpi_rounding_and_both_axis_spacings_are_georeferenced() {
        let extent = Bbox::new(2_600_000.125, 1_100_000.375, 2_602_000.125, 1_101_000.375);
        for (dpi, dimensions) in [
            (150., (591, 295)),
            (300., (1181, 591)),
            (600., (2362, 1181)),
        ] {
            let layout = ExportLayout::new(
                ExportSize::Page {
                    width_mm: 100.,
                    height_mm: 50.,
                    dpi,
                },
                extent,
            )
            .unwrap();
            assert_eq!((layout.width, layout.height), dimensions);
            assert_eq!(layout.extent, extent);
            let grid = layout.grid(0, 0, layout.width, layout.height).unwrap();
            assert_eq!(
                grid.corner(layout.width, layout.height),
                [extent.max_x, extent.min_y]
            );
            let gt = layout.geo_transform();
            assert_eq!(
                grid.center(0, 0),
                [gt[0] + gt[1] * 0.5, gt[3] + gt[5] * 0.5]
            );
            if dpi == 300. {
                assert_ne!(
                    gt[1], -gt[5],
                    "rounding does not refit the physical footprint"
                );
            }
            assert!(
                (layout.viewport().scale() - layout.page_points[0] / extent.width()).abs() < 1e-10
            );
        }
    }

    #[test]
    fn global_coordinates_are_bit_identical_across_odd_reverse_partitions() {
        let layout = ExportLayout::new(
            ExportSize::Page {
                width_mm: 100.25,
                height_mm: 50.125,
                dpi: 300.,
            },
            Bbox::new(1e9 + 0.1, 2e9 + 0.2, 1e9 + 600.7, 2e9 + 300.5),
        )
        .unwrap();
        let full = layout.grid(0, 0, layout.width, layout.height).unwrap();
        for y in (0..layout.height).step_by(127).rev() {
            for x in (0..layout.width).step_by(113).rev() {
                let tile = layout
                    .grid(x, y, 113.min(layout.width - x), 127.min(layout.height - y))
                    .unwrap();
                for row in 0..tile.height {
                    for column in 0..tile.width {
                        assert_eq!(
                            tile.center(column, row).map(f64::to_bits),
                            full.center(x + column, y + row).map(f64::to_bits)
                        );
                    }
                }
            }
        }
        assert!(layout.grid(layout.width, 0, 1, 1).is_err());
        assert!(layout.grid(u32::MAX, 0, 1, 1).is_err());
    }
}
