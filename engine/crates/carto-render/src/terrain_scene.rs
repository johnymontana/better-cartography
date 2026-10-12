//! Renderer-facing terrain requests. Session owns source preparation and jobs;
//! scene assembly only requests an immutable, georeferenced image.
use std::{collections::HashSet, sync::Arc};

use carto_core::{Layer, LayerId, Project, display_list::ImageItem};
use carto_data::Database;

use crate::{RenderError, SceneObserver, Viewport};

/// One north-up device-pixel lattice in the map CRS. `origin` is the upper-left
/// global pixel corner; positive axis `step` advances x east and y south. `offset`
/// selects a subwindow without rebasing that global origin. The lattice follows
/// the actual point-to-device transform, including fractional backing scales.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainOutputGrid {
    pub width: u32,
    pub height: u32,
    pub origin: [f64; 2],
    pub step: [f64; 2],
    pub offset: [u32; 2],
    /// Display-list destination `[x, y, width, height]` in point coordinates.
    pub dest: [f64; 4],
}
impl TerrainOutputGrid {
    pub fn from_viewport(
        viewport: &Viewport,
        width: u32,
        height: u32,
        device_scale: f64,
    ) -> Result<Self, RenderError> {
        let pixels_per_unit = viewport.scale() * device_scale;
        let origin = [viewport.extent.min_x, viewport.extent.max_y];
        if width == 0
            || height == 0
            || !device_scale.is_finite()
            || device_scale <= 0.
            || !pixels_per_unit.is_finite()
            || pixels_per_unit <= 0.
            || !origin.iter().all(|v| v.is_finite())
        {
            return Err(RenderError::Build("invalid terrain image lattice".into()));
        }
        let step = 1. / pixels_per_unit;
        let far = [
            origin[0] + width as f64 * step,
            origin[1] - height as f64 * step,
        ];
        let dest = [
            0.,
            0.,
            width as f64 / device_scale,
            height as f64 / device_scale,
        ];
        if !step.is_finite()
            || step <= 0.
            || !far.iter().chain(&dest).all(|v| v.is_finite())
            || far[0] <= origin[0]
            || far[1] >= origin[1]
        {
            return Err(RenderError::Build(
                "unrepresentable terrain image lattice".into(),
            ));
        }
        Ok(Self {
            width,
            height,
            origin,
            step: [step; 2],
            offset: [0, 0],
            dest,
        })
    }

    /// Validate caller-constructed lattices before native work or allocation.
    pub fn validate(&self) -> Result<(), RenderError> {
        let far = self.corner(self.width, self.height);
        let near = self.corner(0, 0);
        if self.width == 0
            || self.height == 0
            || self.step.iter().any(|v| !v.is_finite() || *v <= 0.)
            || self.offset[0].checked_add(self.width).is_none()
            || self.offset[1].checked_add(self.height).is_none()
            || !self
                .origin
                .iter()
                .chain(&self.dest)
                .chain(&far)
                .all(|v| v.is_finite())
            || far[0] <= near[0]
            || far[1] >= near[1]
            || self.dest.iter().any(|&v| !(v as f32).is_finite())
            || self.dest[2] <= 0.
            || self.dest[3] <= 0.
            || !(self.dest[0] + self.dest[2]).is_finite()
            || !(self.dest[1] + self.dest[3]).is_finite()
            || !((self.dest[0] + self.dest[2]) as f32).is_finite()
            || !((self.dest[1] + self.dest[3]) as f32).is_finite()
            || self.dest[0] + self.dest[2] <= self.dest[0]
            || self.dest[1] + self.dest[3] <= self.dest[1]
        {
            return Err(RenderError::Build("invalid terrain output lattice".into()));
        }
        Ok(())
    }

    pub fn center(&self, x: u32, y: u32) -> [f64; 2] {
        [
            self.origin[0] + (f64::from(self.offset[0]) + f64::from(x) + 0.5) * self.step[0],
            self.origin[1] - (f64::from(self.offset[1]) + f64::from(y) + 0.5) * self.step[1],
        ]
    }

    pub fn corner(&self, x: u32, y: u32) -> [f64; 2] {
        [
            self.origin[0] + (f64::from(self.offset[0]) + f64::from(x)) * self.step[0],
            self.origin[1] - (f64::from(self.offset[1]) + f64::from(y)) * self.step[1],
        ]
    }

    pub(crate) fn key(&self) -> [u64; 12] {
        [
            self.width as u64,
            self.height as u64,
            self.origin[0].to_bits(),
            self.origin[1].to_bits(),
            self.step[0].to_bits(),
            self.step[1].to_bits(),
            self.offset[0].into(),
            self.offset[1].into(),
            self.dest[0].to_bits(),
            self.dest[1].to_bits(),
            self.dest[2].to_bits(),
            self.dest[3].to_bits(),
        ]
    }
}

/// Creating the connection may load native extensions; call only from a worker.
/// No database is required when a graph has no referenced vector mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainDatabaseVersion {
    pub database_id: u64,
    pub revision: u64,
}
#[derive(Clone)]
pub struct TerrainDatabaseFactory {
    pub version: Option<TerrainDatabaseVersion>,
    open: Arc<dyn Fn() -> Result<Database, RenderError> + Send + Sync>,
}
impl TerrainDatabaseFactory {
    pub fn new(
        version: Option<TerrainDatabaseVersion>,
        open: Arc<dyn Fn() -> Result<Database, RenderError> + Send + Sync>,
    ) -> Self {
        Self { version, open }
    }
    pub fn open(&self) -> Result<Database, RenderError> {
        let db = (self.open)()?;
        if self
            .version
            .is_some_and(|version| version.database_id != db.id())
        {
            return Err(RenderError::Build(
                "terrain database reader belongs to an obsolete database".into(),
            ));
        }
        Ok(db)
    }
}

#[derive(Debug, Clone, Default)]
pub struct TerrainSceneReply {
    pub image: Option<ImageItem>,
    /// A compatible old image can accompany pending=true. Its own destination
    /// must place its world coordinates in the new scene without stretching.
    pub pending: bool,
    pub warnings: Vec<String>,
}

/// A session-specific controller. Requests are nonblocking and never perform
/// source I/O, native transforms, execution or color conversion on the caller.
/// Completion observers are invoked only after every internal lock is released.
pub trait TerrainSceneSource: Send + Sync {
    /// Changes when any ready/pending/failed state changes, to reassemble scenes.
    fn version(&self) -> u64;
    fn layer_version(&self, layer: LayerId) -> u64;
    /// Changes only for incompatible semantic/source/mask state, not a pan or
    /// ordinary result arrival. Whole-scene stale drawing checks this identity.
    fn compatibility(&self) -> u64;
    fn request(
        &self,
        project: &Project,
        layer: &Layer,
        grid: TerrainOutputGrid,
        database: Option<TerrainDatabaseFactory>,
    ) -> TerrainSceneReply;
    fn retain_visible(&self, layers: &HashSet<LayerId>);
    /// Offscreen/settled only. Returns after queued work and its notification.
    fn wait(&self);
    fn set_observer(&self, observer: Option<SceneObserver>);
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Bbox;

    #[test]
    fn odd_pixels_at_fractional_backing_scale_follow_actual_canvas_transform() {
        let scale = 1.5;
        let (width, height) = (701, 389);
        let points = |pixels: u32| (pixels as f64 / scale).round() as u32;
        let view = Viewport::fit(
            Bbox::new(-42., 12., 208., 150.),
            points(width),
            points(height),
        );
        let grid = TerrainOutputGrid::from_viewport(&view, width, height, scale).unwrap();
        for (x, y) in [(0, 0), (350, 194), (700, 388)] {
            let world = grid.center(x, y);
            let px = [
                (world[0] - view.extent.min_x) * view.scale() * scale,
                (view.extent.max_y - world[1]) * view.scale() * scale,
            ];
            assert!((px[0] - (x as f64 + 0.5)).abs() < 1e-10);
            assert!((px[1] - (y as f64 + 0.5)).abs() < 1e-10);
        }
        assert_eq!(
            grid.dest,
            [0., 0., width as f64 / scale, height as f64 / scale]
        );
        assert_ne!(
            grid.dest[2], view.width_px as f64,
            "rounded point dimensions must not stretch the pixel image"
        );
    }

    #[test]
    fn invalid_or_unrepresentable_lattices_fail_before_allocating_pixels() {
        let view = Viewport::fit(Bbox::new(0., 0., 10., 10.), 100, 100);
        for scale in [0., -1., f64::NAN, f64::INFINITY, f64::MIN_POSITIVE] {
            assert!(TerrainOutputGrid::from_viewport(&view, 100, 100, scale).is_err());
        }
        assert!(TerrainOutputGrid::from_viewport(&view, 0, 1, 1.).is_err());
        let collapsed = Viewport {
            extent: Bbox::new(1e20, 0., 1e20 + 1e5, 1e5),
            ..view
        };
        assert!(TerrainOutputGrid::from_viewport(&collapsed, 1, 1, 1e20).is_err());
    }
    #[test]
    fn positively_offset_destination_is_xy_width_height() {
        let grid = TerrainOutputGrid {
            width: 2,
            height: 2,
            origin: [0., 2.],
            step: [1.; 2],
            offset: [0, 0],
            dest: [100., 200., 4., 8.],
        };
        grid.validate().unwrap();
        for dest in [
            [100., 200., 0., 8.],
            [100., 200., 4., -8.],
            [1e30, 200., 1e-30, 8.],
        ] {
            assert!(TerrainOutputGrid { dest, ..grid }.validate().is_err());
        }
    }
}
