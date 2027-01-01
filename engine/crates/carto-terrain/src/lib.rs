//! DEM processing and relief shading.
//!
//! CPU reference implementations live here. The Metal compute kernels added
//! in M2 must match these within a documented tolerance; the CPU path is also
//! what exports use when GPU memory is tight.

pub mod classes;
pub mod color_sampling;
pub mod contours;
pub mod executor;
pub mod fill;
pub mod gaussian;
pub mod generalization;
pub mod hillshade;
pub mod illumination;
pub mod mosaic;
pub mod provider;
pub mod sampling;
pub mod shading;
pub mod tint;
pub mod tone;

pub use provider::{
    BudgetedTerrainTile, ElevationProvider, TerrainMemoryBudget, TerrainMemoryReservation,
    TerrainReadControl, TerrainReadError, physical_memory_bytes, process_terrain_budget,
};

mod process;
pub use process::{ProcessResourceProfile, configure_process_resources, process_resources};
mod resources;
pub use resources::{
    NativeResourceAdmission, NativeResourceCapacityListener, NativeResourceCapacityNotifier,
    NativeResourceContext, NativeResourceGrant, NativeResourceKind, NativeResourcePriority,
    NativeResourceRequest, install_process_native_resources, mark_native_runtime_started,
    native_resources_installed,
};

pub use hillshade::{HillshadeParams, hillshade, multidirectional};

/// A north-up, row-major elevation grid. `NaN` marks no-data.
#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    pub width: usize,
    pub height: usize,
    /// Cell size in the same units as the elevation values (after z-factor).
    pub cell_size: f64,
    pub data: Vec<f32>,
}

impl Grid {
    pub fn new(width: usize, height: usize, cell_size: f64, data: Vec<f32>) -> Self {
        assert_eq!(data.len(), width * height, "grid data must be width*height");
        Grid {
            width,
            height,
            cell_size,
            data,
        }
    }

    pub fn filled(width: usize, height: usize, cell_size: f64, value: f32) -> Self {
        Self::new(width, height, cell_size, vec![value; width * height])
    }

    /// Elevation at (x, y) with edge clamping, so kernels need no bounds checks.
    #[inline]
    pub fn get_clamped(&self, x: isize, y: isize) -> f32 {
        let x = x.clamp(0, self.width as isize - 1) as usize;
        let y = y.clamp(0, self.height as isize - 1) as usize;
        self.data[y * self.width + x]
    }

    /// Build a grid from a function of (x, y), handy for tests.
    pub fn from_fn(
        width: usize,
        height: usize,
        cell_size: f64,
        f: impl Fn(usize, usize) -> f32,
    ) -> Self {
        let mut data = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                data.push(f(x, y));
            }
        }
        Self::new(width, height, cell_size, data)
    }
}

pub mod masks;

#[cfg(test)]
mod resource_tests;
