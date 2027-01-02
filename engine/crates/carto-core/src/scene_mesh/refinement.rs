//! A native focus patch replaces complete overview cells. Keep every other
//! coarse cell in the same visibility solve, including foreground occluders.
//! One rectangular patch means at most one subdivided edge per exterior cell.
use super::{
    MAX_CANDIDATES, Projection, ResolvedSurface, SceneCamera, SurfaceGrid, Vertex, Work, light,
};
use std::ops::Range;

/// The patch starts on an overview sample. Its outermost coarse cell on
/// each side is a support ring, except at the outer boundary of the scene.
/// Both inputs must come from the same verified physical mosaic.
#[derive(Clone, Copy, Debug)]
pub struct FocusPatch<'a> {
    pub grid: SurfaceGrid<'a>,
    /// Column and row of the first patch sample in overview coordinates.
    pub start: [u32; 2],
    /// Number of fine intervals per overview interval.
    pub stride: u32,
}

struct Mesh<'a> {
    overview: SurfaceGrid<'a>,
    patch: FocusPatch<'a>,
    // Ranges of coarse cells to replace (both endpoints are vertices).
    x: Range<u32>,
    y: Range<u32>,
    // A native gap also invalidates a coarse cell that would span it.
    blocked: Vec<bool>,
}

impl FocusPatch<'_> {
    /// Additional scratch in the mixed solver. The ordinary preview already
    /// budgets its own inputs, projection, colour and normal storage. Per
    /// fine sample allow 25 B of planes, 12 B for crop/visibility copies,
    /// 24 B each for projection and normals, 4 B colour and padding. No
    /// face list is materialized. The gap mask uses at most 1 B/coarse cell.
    pub fn scratch_bytes(&self, overview: SurfaceGrid<'_>) -> Result<u64, String> {
        overview.validate()?;
        self.grid.validate()?;
        Ok(96 * u64::from(self.grid.width * self.grid.height)
            + u64::from(overview.width * overview.height))
    }
}

fn check(cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        Err("Scene preview cancelled.".into())
    } else {
        Ok(())
    }
}

impl<'a> Mesh<'a> {
    fn new(
        overview: SurfaceGrid<'a>,
        patch: FocusPatch<'a>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, String> {
        check(cancelled)?;
        overview.validate()?;
        let g = patch.grid;
        g.validate()?;
        let [x0, y0] = patch.start;
        let s = patch.stride;
        let invalid = "Use a native patch aligned to the verified overview, with a support ring.";
        if s < 2 || g.step_m * f64::from(s) != overview.step_m || g.baked != overview.baked {
            return Err(invalid.into());
        }
        let axis = |start: u32, length: u32, limit: u32| {
            let intervals = length - 1;
            let end = start.checked_add(intervals / s)?;
            if !intervals.is_multiple_of(s) || intervals / s < 3 || end >= limit {
                return None;
            }
            Some(start + u32::from(start > 0)..end - u32::from(end < limit - 1))
        };
        let x = axis(x0, g.width, overview.width).ok_or(invalid)?;
        let y = axis(y0, g.height, overview.height).ok_or(invalid)?;
        // Grid centres may have been formed with a different grouping of
        // f64 additions. Permit only rounding noise, never a shifted sample.
        let aligned = |actual: f64, origin: f64, offset: f64| {
            let scale = origin.abs().max(offset.abs()).max(actual.abs()).max(1.);
            (actual - (origin + offset)).abs() <= (16. * f64::EPSILON * scale).min(g.step_m * 0.001)
        };
        if !aligned(g.west_m, overview.west_m, f64::from(x0) * overview.step_m)
            || !aligned(
                g.north_m,
                overview.north_m,
                -f64::from(y0) * overview.step_m,
            )
        {
            return Err(invalid.into());
        }
        let mut blocked = vec![false; overview.elevations_m.len()];
        for row in 0..g.height {
            check(cancelled)?;
            for col in 0..g.width {
                let z = g.elevations_m[(row * g.width + col) as usize];
                let i = x0 + col / s;
                let j = y0 + row / s;
                let on_x = col.is_multiple_of(s);
                let on_y = row.is_multiple_of(s);
                if on_x && on_y && overview.elevations_m[(j * overview.width + i) as usize] != z {
                    return Err("The patch disagrees with the overview. Refresh terrain.".into());
                }
                if z.is_none() {
                    // On a grid line block both sides, even just outside the
                    // support ring. Fine cells apply their own four-corner rule.
                    for b in j.saturating_sub(u32::from(on_y))..=j {
                        for a in i.saturating_sub(u32::from(on_x))..=i {
                            blocked[(b * overview.width + a) as usize] = true;
                        }
                    }
                }
            }
        }
        Ok(Self {
            overview,
            patch,
            x,
            y,
            blocked,
        })
    }

    fn fine(&self, x: u32, y: u32) -> usize {
        self.overview.elevations_m.len() + (y * self.patch.grid.width + x) as usize
    }

    fn corner(&self, x: u32, y: u32) -> usize {
        // Every incident triangle references the fine vertex at a seam,
        // including the coarse cells touching only a corner of the patch.
        if x >= self.x.start && x <= self.x.end && y >= self.y.start && y <= self.y.end {
            let [x0, y0] = self.patch.start;
            self.fine((x - x0) * self.patch.stride, (y - y0) * self.patch.stride)
        } else {
            (y * self.overview.width + x) as usize
        }
    }

    // Integer offsets in native intervals keep mixed cells registered even
    // when the metre coordinates themselves have a large common offset.
    fn point(&self, index: usize) -> [f64; 3] {
        let n = self.overview.elevations_m.len();
        let s = self.patch.stride;
        let (g, i, x0, y0, stride) = if index < n {
            (self.overview, index as u32, 0, 0, s)
        } else {
            let [x, y] = self.patch.start;
            (self.patch.grid, (index - n) as u32, x * s, y * s, 1)
        };
        [
            f64::from(x0 + i % g.width * stride),
            f64::from(y0 + i / g.width * stride),
            f64::from(g.elevations_m[i as usize].unwrap_or_default()),
        ]
    }

    /// At most two 256×256 cell lattices plus four split edges of at
    /// most 256 intervals each. A hole never changes other primitive IDs.
    fn faces(
        &self,
        cancelled: &dyn Fn() -> bool,
        mut emit: impl FnMut([usize; 3], u32) -> Result<(), String>,
    ) -> Result<(), String> {
        let g = self.overview;
        let fine = self.patch.grid;
        let s = self.patch.stride;
        let base = 2 * (g.width - 1) * (g.height - 1);
        let mut transition = base + 2 * (fine.width - 1) * (fine.height - 1);
        for y in 0..g.height - 1 {
            for x in 0..g.width - 1 {
                check(cancelled)?;
                let in_x = self.x.contains(&x);
                let in_y = self.y.contains(&y);
                if in_x && in_y {
                    continue;
                }
                let top = in_x && y == self.y.end;
                let right = in_y && x + 1 == self.x.start;
                let bottom = in_x && y + 1 == self.y.start;
                let left = in_y && x == self.x.end;
                let fan = transition;
                if top || right || bottom || left {
                    transition += s;
                }
                let cell = g.cell(y, x);
                if self.blocked[cell[0]] || cell.iter().any(|&i| g.elevations_m[i].is_none()) {
                    continue;
                }
                let nw = self.corner(x, y);
                let ne = self.corner(x + 1, y);
                let sw = self.corner(x, y + 1);
                let se = self.corner(x + 1, y + 1);
                let id = 2 * (y * (g.width - 1) + x);
                if !top && !right {
                    emit([nw, ne, se], id)?;
                }
                if !bottom && !left {
                    emit([nw, se, sw], id + 1)?;
                }
                let (a, b, tip) = if top {
                    (nw, ne, se)
                } else if right {
                    (ne, se, nw)
                } else if bottom {
                    (se, sw, nw)
                } else if left {
                    (sw, nw, se)
                } else {
                    continue;
                };
                // The two endpoints belong to one fine row or column. Walk
                // exactly its indices in winding order. Only the touched
                // half is split, so the original NW–SE diagonal survives.
                let edge = |i: u32| (a * (s - i) as usize + b * i as usize) / s as usize;
                for i in 0..s {
                    emit([edge(i), edge(i + 1), tip], fan + i)?;
                }
            }
        }
        let [x0, y0] = self.patch.start;
        for y in (self.y.start - y0) * s..(self.y.end - y0) * s {
            for x in (self.x.start - x0) * s..(self.x.end - x0) * s {
                check(cancelled)?;
                let cell = fine.cell(y, x);
                if cell.iter().any(|&i| fine.elevations_m[i].is_none()) {
                    continue;
                }
                let [nw, ne, sw, se] = cell.map(|i| i + g.elevations_m.len());
                let id = base + 2 * (y * (fine.width - 1) + x);
                emit([nw, ne, se], id)?;
                emit([nw, se, sw], id + 1)?;
            }
        }
        Ok(())
    }

    fn colors(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
        let g = self.patch.grid;
        let mut rgba = [self.overview.rgba, g.rgba].concat();
        if !g.baked {
            let mut normals = vec![[0.; 3]; rgba.len() / 4];
            self.faces(cancelled, |ids, _| {
                let [a, b, c] = ids.map(|i| self.point(i));
                let [x, y, z] = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let [u, v, w] = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                // Cross product in east, north, up. Row numbers run south.
                // Scale out the common native spacing as in light.rs.
                for i in ids {
                    normals[i][0] += y * w - z * v;
                    normals[i][1] += x * w - z * u;
                    normals[i][2] += x * v - y * u;
                }
                Ok(())
            })?;
            light::illuminate(&mut rgba, normals, g.step_m, cancelled)?;
        }
        Ok(rgba)
    }
}

/// One global depth map, projection, colour plane and pixel-test budget for
/// both resolutions. Never crop away the overview to make a partial patch fit.
pub fn resolve_refined_surface(
    overview: SurfaceGrid<'_>,
    patch: FocusPatch<'_>,
    camera: SceneCamera,
    width: u32,
    height: u32,
    cancelled: impl Fn() -> bool,
) -> Result<ResolvedSurface, String> {
    super::validate_view(width, height)?;
    let projection = Projection::new(camera, width, height)?;
    let mesh = Mesh::new(overview, patch, &cancelled)?;
    let colors = mesh.colors(&cancelled)?;
    let step = patch.grid.step_m;
    let east = overview.west_m - camera.target_e_m;
    let north = overview.north_m - camera.target_n_m;
    let mut vertices = Vec::with_capacity(colors.len() / 4);
    for (i, z) in overview
        .elevations_m
        .iter()
        .chain(patch.grid.elevations_m)
        .enumerate()
    {
        if i.is_multiple_of(256) {
            check(&cancelled)?;
        }
        let [x, y, h] = mesh.point(i);
        vertices.push(if z.is_some() {
            projection.project(east + x * step, north - y * step, h)?
        } else {
            Vertex {
                x: 0.,
                y: 0.,
                depth: 0.,
            }
        });
    }
    let mut result = ResolvedSurface::blank(projection, [0, 0, width, height]);
    let mut budget = Work {
        remaining: MAX_CANDIDATES,
        cancelled: &cancelled,
    };
    mesh.faces(&cancelled, |indices, id| {
        result.triangle(&vertices, &colors, indices, id, &mut budget)
    })?;
    check(&cancelled)?;
    if result.triangles == 0 {
        return Err("No unbroken terrain cells in this crop. Choose a wider extent.".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
