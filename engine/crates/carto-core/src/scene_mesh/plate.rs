//! CPU print surface. Project one complete native lattice, then reuse the
//! exact preview triangle kernel at global sample centres in any window.
//! The page compiler owns rotation, clipping, vectors and text.
use super::{
    MAX_CANDIDATES, Projection, ResolvedSurface, SceneCamera, SurfaceGrid, Vertex, Work,
    features::FeatureOverlay, project_vertices, validate_view,
};
use crate::{Bbox, Color, feature_override::SourcePath, scene_feature::SceneHeight};
use std::{borrow::Cow, ops::Range};

#[cfg(test)]
mod tests;

const GRID_SIDE: u32 = 2048;
const FILM_SIDE: u32 = 32768;
const BLOCK: u32 = 16;
const MAX_RADIUS: u32 = 16;
const MAX_VERTICES: usize = 65_536;

/// One index per intact cell, grouped into fixed source blocks. A tall
/// foreground fold cannot multiply the index size by the number of windows.
#[derive(Debug)]
struct Block {
    cells: Range<usize>,
    min: [f64; 2],
    max: [f64; 2],
}

impl Block {
    fn overlaps(&self, [x, y, w, h]: [u32; 4]) -> bool {
        self.max[0] >= f64::from(x) + 0.5
            && self.min[0] <= f64::from(x + w) - 0.5
            && self.max[1] >= f64::from(y) + 0.5
            && self.min[1] <= f64::from(y + h) - 0.5
    }
}

#[derive(Debug)]
struct Marker {
    vertex: Vertex,
    color: Color,
    ground: bool,
}

/// Immutable projected scene. No unbounded film-sized color or depth storage.
#[derive(Debug)]
pub struct PreparedPlate {
    film: [u32; 2],
    projection: Projection,
    columns: u32,
    vertices: Vec<Vertex>,
    colors: Vec<u8>,
    cells: Vec<u32>,
    blocks: Vec<Block>,
    markers: Vec<Marker>,
    radius: u32,
}

fn check(cancel: &dyn Fn() -> bool) -> Result<(), String> {
    if cancel() {
        Err("Terrain plate cancelled.".into())
    } else {
        Ok(())
    }
}

impl PreparedPlate {
    /// Reserve before preparation and keep the lease until the last tile
    /// is dropped. Caller also owns the input, spool, IR and writer budgets.
    /// Per sample: cropped height 8, drape 4, colors 4, *either* a 24-byte
    /// normal or a 24-byte vertex, 4 for the cell and spare index space.
    /// The fixed allowance covers markers, scanline crossings and headers.
    /// One guarded tile has RGBA8, f64 depth and u32 primitive IDs.
    pub fn scratch_bytes(samples: u64, [w, h]: [u32; 2]) -> Result<u64, String> {
        if !(4..=u64::from(GRID_SIDE * GRID_SIDE)).contains(&samples) {
            return Err("Choose a complete native crop with at most 2048 samples per side.".into());
        }
        let size_error = |_| "Choose a smaller print tile including the marker guard.".to_string();
        validate_view(w, h).map_err(size_error)?;
        let guarded = [w + 2 * MAX_RADIUS, h + 2 * MAX_RADIUS];
        validate_view(guarded[0], guarded[1]).map_err(size_error)?;
        Ok(64 * samples + (4 << 20) + 16 * u64::from(guarded[0] * guarded[1]))
    }

    pub fn new(
        grid: SurfaceGrid<'_>,
        camera: SceneCamera,
        film: [u32; 2],
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, String> {
        Self::new_with_features(grid, camera, film, &[], None, cancelled)
    }

    /// The full, frame-local film stays fixed across crops. Supply neutral
    /// unbaked input for a view without terrain color. Routes must go to the
    /// page's depth-clipped vector pass rather than the draft point sampler.
    pub fn new_with_features(
        grid: SurfaceGrid<'_>,
        camera: SceneCamera,
        film: [u32; 2],
        features: &[FeatureOverlay],
        crop: Option<Bbox>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, String> {
        check(&cancelled)?;
        if film.iter().any(|n| !(1..=FILM_SIDE).contains(n)) || crop.is_some_and(|b| !b.is_valid())
        {
            return Err(
                "Use a valid crop and a positive print film up to 32768 pixels per side.".into(),
            );
        }
        grid.validate_grid(GRID_SIDE)?;
        let projection = Projection::new(camera, film[0], film[1])?;
        let mut total = 0;
        let mut marker_count = 0;
        for item in features {
            check(&cancelled)?;
            item.path.validate()?;
            item.height.validate()?;
            let count = item.path.vertex_count();
            total += count;
            if total > MAX_VERTICES {
                return Err("Limit plate overlays to 65,536 vertices.".into());
            }
            match item.path {
                SourcePath::Point(_) | SourcePath::MultiPoint(_) => marker_count += count,
                SourcePath::Polygon(_) | SourcePath::MultiPolygon(_)
                    if item.height == SceneHeight::Ground => {}
                _ => {
                    return Err("Use draped areas and markers. Draw routes as page vectors.".into());
                }
            }
        }
        let mut heights = Cow::Borrowed(grid.elevations_m);
        if let Some(b) = crop {
            for (row, line) in heights
                .to_mut()
                .chunks_exact_mut(grid.width as usize)
                .enumerate()
            {
                check(&cancelled)?;
                let n = grid.north_m - row as f64 * grid.step_m;
                for (col, z) in line.iter_mut().enumerate() {
                    let e = grid.west_m + col as f64 * grid.step_m;
                    if e < b.min_x || e > b.max_x || n < b.min_y || n > b.max_y {
                        *z = None;
                    }
                }
            }
        }
        let grid = SurfaceGrid {
            elevations_m: &heights,
            ..grid
        };
        let drape;
        let grid = if total == marker_count {
            grid
        } else {
            drape =
                grid.validated_drape(features, &cancelled, MAX_VERTICES * GRID_SIDE as usize)?;
            SurfaceGrid {
                rgba: &drape,
                ..grid
            }
        };
        let colors = grid.validated_colors(&cancelled)?.into_owned();
        let vertices = project_vertices(grid, projection, &cancelled)?;
        let mut plate = Self {
            film,
            projection,
            columns: grid.width,
            vertices,
            colors,
            cells: Vec::with_capacity(((grid.width - 1) * (grid.height - 1)) as usize),
            blocks: Vec::with_capacity(
                ((grid.width - 1).div_ceil(BLOCK) * (grid.height - 1).div_ceil(BLOCK)) as usize,
            ),
            markers: Vec::with_capacity(marker_count),
            radius: 5,
        };
        plate.index(grid, &cancelled)?;
        for item in features {
            let points = match &item.path {
                SourcePath::Point(p) => std::slice::from_ref(p),
                SourcePath::MultiPoint(points) => points.as_slice(),
                _ => continue,
            };
            for &p in points {
                check(&cancelled)?;
                // An absolute marker may span an interior elevation void.
                // A saved view crop still excludes the marker altogether.
                if crop.is_some_and(|b| !b.contains_point(p)) {
                    continue;
                }
                if let Some(z) = grid.feature_height(p, item.height) {
                    plate.markers.push(Marker {
                        vertex: projection.project(
                            p[0] - camera.target_e_m,
                            p[1] - camera.target_n_m,
                            z,
                        )?,
                        color: item.color,
                        ground: item.height == SceneHeight::Ground,
                    });
                }
            }
        }
        check(&cancelled)?;
        Ok(plate)
    }

    /// Defaults to the existing five-pixel symbol. A physical page caller
    /// can choose a radius at its output resolution before resolving tiles.
    pub fn with_marker_radius(mut self, radius_px: u32) -> Result<Self, String> {
        if !(1..=MAX_RADIUS).contains(&radius_px) {
            return Err("Use a marker radius of 1–16 output pixels.".into());
        }
        self.radius = radius_px;
        Ok(self)
    }

    pub fn triangles(&self) -> u32 {
        self.cells.len() as u32 * 2
    }

    fn index(&mut self, grid: SurfaceGrid<'_>, cancel: &dyn Fn() -> bool) -> Result<(), String> {
        for y in (0..grid.height - 1).step_by(BLOCK as usize) {
            for x in (0..grid.width - 1).step_by(BLOCK as usize) {
                check(cancel)?;
                let start = self.cells.len();
                let mut min = [f64::INFINITY; 2];
                let mut max = [f64::NEG_INFINITY; 2];
                for row in y..(y + BLOCK).min(grid.height - 1) {
                    for col in x..(x + BLOCK).min(grid.width - 1) {
                        let ids = grid.cell(row, col);
                        if ids.iter().any(|&i| !self.vertices[i].depth.is_finite()) {
                            continue;
                        }
                        self.cells.push(ids[0] as u32);
                        for i in ids {
                            let v = self.vertices[i];
                            min[0] = min[0].min(v.x);
                            max[0] = max[0].max(v.x);
                            min[1] = min[1].min(v.y);
                            max[1] = max[1].max(v.y);
                        }
                    }
                }
                if self.cells.len() > start {
                    self.blocks.push(Block {
                        cells: start..self.cells.len(),
                        min,
                        max,
                    });
                }
            }
        }
        if self.cells.is_empty() {
            return Err("No complete terrain cells in the selected crop.".into());
        }
        Ok(())
    }

    /// Resolve a bounded [x,y,width,height] window. A marker centre can
    /// lie outside the requested tile. Resolve its depth in a private guard,
    /// then compact in place, keeping global coordinates for subsequent picks.
    pub fn resolve(
        &self,
        tile: [u32; 4],
        cancelled: impl Fn() -> bool,
    ) -> Result<ResolvedSurface, String> {
        check(&cancelled)?;
        let [x, y, w, h] = tile;
        Self::scratch_bytes(self.vertices.len() as u64, [w, h])?;
        if x.checked_add(w).is_none_or(|v| v > self.film[0])
            || y.checked_add(h).is_none_or(|v| v > self.film[1])
        {
            return Err("Choose a tile inside the full print film.".into());
        }
        let guard = if self.markers.is_empty() {
            0
        } else {
            self.radius
        };
        let (left, top) = (x.saturating_sub(guard), y.saturating_sub(guard));
        let rect = [
            left,
            top,
            (x + w + guard).min(self.film[0]) - left,
            (y + h + guard).min(self.film[1]) - top,
        ];
        let mut out = ResolvedSurface::blank(self.projection, rect);
        let mut work = Work {
            remaining: MAX_CANDIDATES,
            cancelled: &cancelled,
        };
        for block in &self.blocks {
            check(&cancelled)?;
            if !block.overlaps(rect) {
                continue;
            }
            for &base in &self.cells[block.cells.clone()] {
                let nw = base as usize;
                let sw = nw + self.columns as usize;
                // Row-major primitive IDs are independent of block traversal.
                let id = 2 * (base - base / self.columns);
                out.triangle(
                    &self.vertices,
                    &self.colors,
                    [nw, nw + 1, sw + 1],
                    id,
                    &mut work,
                )?;
                out.triangle(
                    &self.vertices,
                    &self.colors,
                    [nw, sw + 1, sw],
                    id + 1,
                    &mut work,
                )?;
            }
        }
        out.triangles = self.triangles();
        for marker in &self.markers {
            check(&cancelled)?;
            out.plot(
                marker.vertex,
                marker.color,
                marker.ground,
                self.radius as i32,
            );
        }
        if rect != tile {
            out.trim(tile);
        }
        check(&cancelled)?;
        Ok(out)
    }
}

impl ResolvedSurface {
    fn trim(&mut self, [x, y, w, h]: [u32; 4]) {
        for row in 0..h {
            let start = ((row + y - self.origin[1]) * self.width + x - self.origin[0]) as usize;
            let end = start + w as usize;
            let dst = (row * w) as usize;
            self.rgba.copy_within(start * 4..end * 4, dst * 4);
            self.ids.copy_within(start..end, dst);
            self.depth.copy_within(start..end, dst);
        }
        self.origin = [x, y];
        self.width = w;
        self.height = h;
        let count = (w * h) as usize;
        self.rgba.truncate(4 * count);
        self.depth.truncate(count);
        self.ids.truncate(count);
    }
}
