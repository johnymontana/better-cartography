//! Orthographic camera and bounded, depth-resolved heightfield compiler.
//! A camera lives in projected grid metres. No viewport pixels are persisted.
pub mod features;
mod light;
mod plate;
pub use plate::PreparedPlate;
mod refinement;
pub use refinement::{FocusPatch, resolve_refined_surface};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneCamera {
    pub target_e_m: f64,
    pub target_n_m: f64,
    pub target_h_m: f64,
    /// Direction of sight clockwise from grid north, including in plan.
    #[schemars(extend("minimum" = 0, "exclusiveMaximum" = 360))]
    pub heading_deg: f64,
    #[schemars(range(min = 10, max = 90))]
    pub depression_deg: f64,
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub width_m: f64,
    pub pivot_m: f64,
    #[schemars(range(min = 0.5, max = 4.0))]
    pub exaggeration: f64,
}

impl SceneCamera {
    /// Pan uses drag displacement divided by viewport width on both axes.
    /// Invert the ground-plane projection at the current heading and pitch.
    /// Orbit and zoom leave the physical pivot and target unchanged.
    pub fn navigate(
        &self,
        pan_right: f64,
        pan_down: f64,
        orbit_deg: f64,
        pitch_deg: f64,
        zoom: f64,
    ) -> Result<Self, String> {
        self.validate()?;
        if ![pan_right, pan_down, orbit_deg, pitch_deg, zoom]
            .iter()
            .all(|v| v.is_finite())
            || zoom <= 0.
        {
            return Err("Use finite movement and a positive zoom.".into());
        }
        let (s, c) = self.heading_deg.to_radians().sin_cos();
        let right = -self.width_m * pan_right;
        let forward = self.width_m * pan_down / self.depression_deg.to_radians().sin();
        let mut heading = (self.heading_deg + orbit_deg).rem_euclid(360.);
        if heading == 360. {
            heading = 0.;
        }
        let next = Self {
            heading_deg: heading,
            depression_deg: (self.depression_deg + pitch_deg).clamp(10., 90.),
            width_m: self.width_m / zoom,
            target_e_m: self.target_e_m + right * c + forward * s,
            target_n_m: self.target_n_m - right * s + forward * c,
            ..*self
        };
        next.validate()?;
        Ok(next)
    }

    pub fn validate(&self) -> Result<(), String> {
        if ![
            self.target_e_m,
            self.target_n_m,
            self.target_h_m,
            self.pivot_m,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return Err("Camera target and pivot must be finite grid metres.".into());
        }
        if !(0.0..360.0).contains(&self.heading_deg) {
            return Err("Use a heading from 0° up to, but excluding, 360°.".into());
        }
        if !(10.0..=90.0).contains(&self.depression_deg) {
            return Err("Use a depression of 10° through 90°.".into());
        }
        if !(0.5..=4.0).contains(&self.exaggeration) {
            return Err("Use a vertical exaggeration of 0.5× through 4×.".into());
        }
        if !self.width_m.is_finite() || self.width_m <= 0. {
            return Err("Camera width must be positive and finite in metres.".into());
        }
        Ok(())
    }
}

const MAX_GRID_SIDE: u32 = 257;
const MAX_VIEW_SIDE: u32 = 2048;
const MAX_PIXELS: u32 = 2_097_152;
const MAX_CANDIDATES: u64 = 64 * 1024 * 1024;

/// One immutable, registered lattice. Coordinates identify sample centres.
/// Rows run south from the north-west sample. Color is sRGB RGBA8 and is
/// already lit if the chosen terrain appearance includes shading.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceGrid<'a> {
    pub width: u32,
    pub height: u32,
    pub west_m: f64,
    pub north_m: f64,
    pub step_m: f64,
    pub elevations_m: &'a [Option<f32>],
    pub rgba: &'a [u8],
    /// A shaded texture or orthophoto must never be lit a second time.
    pub baked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SceneHit {
    pub east_m: f64,
    pub north_m: f64,
    pub height_m: f64,
    pub depth_m: f64,
    /// Local to the displayed mesh. Uniform spans use the row-major cell
    /// times two plus the NW–SE half. Detail and transition IDs follow them.
    pub triangle_id: u32,
}

fn validate_view(width: u32, height: u32) -> Result<(), String> {
    if !(1..=MAX_VIEW_SIDE).contains(&width)
        || !(1..=MAX_VIEW_SIDE).contains(&height)
        || width * height > MAX_PIXELS
    {
        return Err(
            "Reduce the scene preview to at most 2048 per side and 2,097,152 pixels.".into(),
        );
    }
    Ok(())
}

impl SurfaceGrid<'_> {
    fn cell(&self, row: u32, col: u32) -> [usize; 4] {
        let nw = (row * self.width + col) as usize;
        let sw = nw + self.width as usize;
        [nw, nw + 1, sw, sw + 1]
    }

    fn validate(&self) -> Result<(), String> {
        self.validate_grid(MAX_GRID_SIDE)
    }

    fn validate_grid(&self, limit: u32) -> Result<(), String> {
        if !(2..=limit).contains(&self.width)
            || !(2..=limit).contains(&self.height)
            || self.elevations_m.len() != (self.width * self.height) as usize
            || self.rgba.len() != 4 * self.elevations_m.len()
            || !self.west_m.is_finite()
            || !self.north_m.is_finite()
            || !self.step_m.is_finite()
            || self.step_m <= 0.
            || self.elevations_m.iter().flatten().any(|z| !z.is_finite())
        {
            return Err(format!(
                "Use a registered grid of 2–{limit} samples per side with finite metre heights or gaps."
            ));
        }
        Ok(())
    }

    /// A conservative north-facing fit, leaving space for the corners of
    /// the entire valid vertical interval even on an asymmetric surface.
    pub fn fit_camera(
        &self,
        width: u32,
        height: u32,
        depression_deg: f64,
    ) -> Result<SceneCamera, String> {
        self.validate()?;
        validate_view(width, height)?;
        let mut z = self.elevations_m.iter().flatten().map(|h| f64::from(*h));
        let first = z.next().ok_or("The surface contains only gaps.")?;
        let (min, max) = z.fold((first, first), |(a, b), v| (a.min(v), b.max(v)));
        let target_h_m = (min + max) * 0.5;
        let (sin, cos) = depression_deg.to_radians().sin_cos();
        let span_e = f64::from(self.width - 1) * self.step_m;
        let span_n = f64::from(self.height - 1) * self.step_m;
        let vertical = span_n * sin + (max - min) * cos;
        let camera = SceneCamera {
            target_e_m: self.west_m + span_e * 0.5,
            target_n_m: self.north_m - span_n * 0.5,
            target_h_m,
            heading_deg: 0.,
            depression_deg,
            width_m: span_e.max(vertical * f64::from(width) / f64::from(height)) / 0.92,
            pivot_m: target_h_m,
            exaggeration: 1.,
        };
        camera.validate()?;
        Ok(camera)
    }

    /// Conservative byte allowance for the projection, physical picking,
    /// CPU output, retained display list and presentation/readback copies.
    pub fn preview_bytes(&self, width: u32, height: u32) -> Result<u64, String> {
        self.validate()?;
        validate_view(width, height)?;
        // 12 B depth + primitive, 4 B CPU color, eight RGBA buffers for
        // upload, texture, readback and host copies. Include source, crop,
        // normals, colors and projected vertices in the per-sample allowance.
        Ok(u64::from(width * height) * 48 + u64::from(self.width * self.height) * 96)
    }
}

/// Shared orthographic film for rendering, picking and exact anchor queries.
#[derive(Debug, Clone, Copy)]
pub struct Projection {
    camera: SceneCamera,
    scale: f64,
    center: [f64; 2],
    sin: f64,
    cos: f64,
    down: f64,
    forward: f64,
}

#[derive(Debug, Clone, Copy)]
struct Vertex {
    x: f64,
    y: f64,
    depth: f64,
}

impl Projection {
    fn new(camera: SceneCamera, width: u32, height: u32) -> Result<Self, String> {
        Self::for_film(camera, [f64::from(width), f64::from(height)])
    }

    pub fn for_film(camera: SceneCamera, [width, height]: [f64; 2]) -> Result<Self, String> {
        camera.validate()?;
        if ![width, height].iter().all(|x| x.is_finite() && *x > 0.) {
            return Err("Use a finite positive camera frame.".into());
        }
        let (sin, cos) = camera.heading_deg.to_radians().sin_cos();
        let (down, forward) = if camera.depression_deg == 90. {
            (1., 0.)
        } else {
            camera.depression_deg.to_radians().sin_cos()
        };
        let scale = width / camera.width_m;
        if !scale.is_finite() || scale == 0. {
            return Err("Unsupported preview scale.".into());
        }
        Ok(Self {
            camera,
            scale,
            center: [width * 0.5, height * 0.5],
            sin,
            cos,
            down,
            forward,
        })
    }

    /// Input is absolute easting, northing and physical elevation in metres.
    /// Return unrounded film coordinates and signed depth (smaller is nearer).
    pub fn frame_point(&self, [e, n, h]: [f64; 3]) -> Result<[f64; 3], String> {
        let p = self.project(e - self.camera.target_e_m, n - self.camera.target_n_m, h)?;
        Ok([p.x, p.y, p.depth])
    }

    fn project(&self, east: f64, north: f64, height: f64) -> Result<Vertex, String> {
        // Subtract the target (local origin) before rotation. Applying
        // pivot + factor*(z-pivot) to both heights cancels the pivot exactly.
        let h = (height - self.camera.target_h_m) * self.camera.exaggeration;
        let r = east * self.cos - north * self.sin;
        let f = east * self.sin + north * self.cos;
        let x = self.center[0] + self.scale * r;
        let y = self.center[1] - self.scale * (f * self.down + h * self.forward);
        let depth = f * self.forward - h * self.down;
        if !x.is_finite() || !y.is_finite() || !depth.is_finite() || x.abs() > 1e9 || y.abs() > 1e9
        {
            return Err("Camera projection is out of range. Reset or zoom out.".into());
        }
        Ok(Vertex { x, y, depth })
    }

    fn inverse(&self, x: f64, y: f64, depth_m: f64, triangle_id: u32) -> SceneHit {
        let r = (x - self.center[0]) / self.scale;
        let u = (self.center[1] - y) / self.scale;
        let f = u * self.down + depth_m * self.forward;
        let h = u * self.forward - depth_m * self.down;
        SceneHit {
            east_m: self.camera.target_e_m + r * self.cos + f * self.sin,
            north_m: self.camera.target_n_m - r * self.sin + f * self.cos,
            height_m: self.camera.target_h_m + h / self.camera.exaggeration,
            depth_m,
            triangle_id,
        }
    }
}

/// Geometry and appearance are resolved together once. Picks refer to exactly
/// these sample centres even if the host has already staged another camera.
#[derive(Debug)]
pub struct ResolvedSurface {
    projection: Projection,
    origin: [u32; 2],
    width: u32,
    height: u32,
    depth: Vec<f64>,
    ids: Vec<u32>,
    pub triangles: u32,
    pub rgba: Vec<u8>,
}

impl ResolvedSurface {
    /// Caller validates the window against the output budget before allocating.
    fn blank(projection: Projection, [x, y, width, height]: [u32; 4]) -> Self {
        let count = (width * height) as usize;
        Self {
            projection,
            origin: [x, y],
            width,
            height,
            depth: vec![f64::INFINITY; count],
            ids: vec![u32::MAX; count],
            triangles: 0,
            rgba: vec![0; count * 4],
        }
    }

    pub fn dimensions(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    /// Attach a completed, bounded preview to its own inverse projection.
    /// Gaps use the same depth and primitive sentinels as the reference.
    pub fn from_preview(
        camera: SceneCamera,
        width: u32,
        height: u32,
        triangles: u32,
        rgba: Vec<u8>,
        mut hits: impl ExactSizeIterator<Item = (u32, f64)>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, String> {
        validate_view(width, height)?;
        let projection = Projection::new(camera, width, height)?;
        let count = (width * height) as usize;
        let max_faces = 2 * (MAX_GRID_SIDE - 1).pow(2);
        if hits.len() != count || rgba.len() != 4 * count || !(1..=max_faces).contains(&triangles) {
            return Err("Invalid terrain preview buffers.".into());
        }
        // Validate each entry as it leaves device storage. A separate scan of
        // both pick arrays would touch another 24 MiB for each HD frame.
        let mut depth = Vec::with_capacity(count);
        let mut ids = Vec::with_capacity(count);
        for index in 0..count {
            if index.is_multiple_of(16384) && cancelled() {
                return Err("Scene preview cancelled.".into());
            }
            let (id, z) = hits.next().ok_or("Incomplete terrain pick map.")?;
            if id == u32::MAX - 1 {
                return Err("A near-edge-on face requires higher depth precision.".into());
            }
            let valid = if id == u32::MAX {
                z == f64::INFINITY
            } else {
                id < max_faces && z.is_finite()
            };
            if !valid {
                return Err("Invalid terrain preview hit.".into());
            }
            ids.push(id);
            depth.push(z);
        }
        Ok(Self {
            projection,
            origin: [0, 0],
            width,
            height,
            depth,
            ids,
            triangles,
            rgba,
        })
    }

    pub fn pick(&self, x: u32, y: u32) -> Option<SceneHit> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y * self.width + x) as usize;
        let id = self.ids[i];
        (id != u32::MAX).then(|| {
            self.projection.inverse(
                f64::from(self.origin[0] + x) + 0.5,
                f64::from(self.origin[1] + y) + 0.5,
                self.depth[i],
                id,
            )
        })
    }
}

/// The canonical lower-index endpoint anchors both evaluations of a
/// shared edge. Opposite traversal then negates exactly the same value.
fn edge(vertices: &[Vertex], i: usize, j: usize, x: f64, y: f64) -> f64 {
    let (a, b, sign) = if i < j {
        (vertices[i], vertices[j], 1.)
    } else {
        (vertices[j], vertices[i], -1.)
    };
    sign * ((b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x))
}

// Quantize the bounds in film space before translating integer addresses.
// Translating floating-point vertices can change coverage along shared edges.
fn span(a: f64, b: f64, c: f64, origin: u32, limit: u32) -> std::ops::Range<u32> {
    let first = (a.min(b).min(c) - 0.5).ceil() as u32;
    let last = ((a.max(b).max(c) - 0.5).floor() + 1.) as u32;
    first.saturating_sub(origin).min(limit)..last.saturating_sub(origin).min(limit)
}

/// Equivalent to `value.round() as u8`, including just below a half-byte
/// boundary. Guard the predecessor of 0.5 explicitly: adding 0.5 there
/// would round up to 1.0 before truncation. Above 0.5, the predecessor of
/// each half-integer stays strictly below the next integer after addition.
fn color_byte(value: f64) -> u8 {
    if value < 0.5 { 0 } else { (value + 0.5) as u8 }
}

#[test]
fn byte_conversion_matches_rounding_on_either_side_of_every_transition() {
    for i in 0..=255 {
        let boundary = f64::from(i) + 0.5;
        for value in [boundary.next_down(), boundary, boundary.next_up()] {
            assert_eq!(color_byte(value), value.round() as u8);
        }
    }
}

struct Work<'a> {
    remaining: u64,
    cancelled: &'a dyn Fn() -> bool,
}

impl ResolvedSurface {
    fn triangle(
        &mut self,
        vertices: &[Vertex],
        colors: &[u8],
        indices: [usize; 3],
        id: u32,
        budget: &mut Work<'_>,
    ) -> Result<(), String> {
        self.triangles += 1;
        let [a, b, c] = indices.map(|i| vertices[i]);
        let [ia, ib, ic] = indices;
        let area = edge(vertices, ia, ib, c.x, c.y);
        if area == 0. {
            return Ok(());
        }
        let sign = area.signum();
        let [x0, y0] = self.origin;
        let xs = span(a.x, b.x, c.x, x0, self.width);
        let ys = span(a.y, b.y, c.y, y0, self.height);
        if xs.is_empty() || ys.is_empty() {
            return Ok(());
        }
        budget.remaining = budget
            .remaining
            .checked_sub((xs.len() * ys.len()) as u64)
            .ok_or("This tilt exceeds the preview work budget. Reduce preview size or height.")?;
        // Decode each vertex once per triangle. A pixel is one packed
        // write and transparent surfaces still interpolate their alpha.
        let pixels = colors.as_chunks::<4>().0;
        let [ca, cb, cc] = indices.map(|v| pixels[v].map(f64::from));
        let opaque = ca[3] == 255. && cb[3] == 255. && cc[3] == 255.;
        let output = self.rgba.as_chunks_mut::<4>().0;
        for row in ys {
            if row.is_multiple_of(16) && (budget.cancelled)() {
                return Err("Scene preview cancelled.".into());
            }
            let y = f64::from(y0 + row) + 0.5;
            for col in xs.clone() {
                let x = f64::from(x0 + col) + 0.5;
                let wa = sign * edge(vertices, ib, ic, x, y);
                let wb = sign * edge(vertices, ic, ia, x, y);
                let wc = sign * edge(vertices, ia, ib, x, y);
                if wa < 0. || wb < 0. || wc < 0. {
                    continue;
                }
                let total = wa + wb + wc;
                if total == 0. {
                    continue;
                }
                // Stable interpolation for constant planes and ties between
                // adjacent coplanar triangles. The lower primitive ID wins.
                let blend = |a: f64, b: f64, c: f64| a + ((b - a) * wb + (c - a) * wc) / total;
                let depth = blend(a.depth, b.depth, c.depth);
                let i = (row * self.width + col) as usize;
                if !depth.is_finite()
                    || depth > self.depth[i]
                    || (depth == self.depth[i] && id >= self.ids[i])
                {
                    continue;
                }
                self.depth[i] = depth;
                self.ids[i] = id;
                let channel = |j: usize| color_byte(blend(ca[j], cb[j], cc[j]));
                output[i] = [
                    channel(0),
                    channel(1),
                    channel(2),
                    if opaque { 255 } else { channel(3) },
                ];
            }
        }
        Ok(())
    }
}

/// Compile indexed triangles upstream of the display list. The same point
/// index is used by all incident triangles, with one NW–SE diagonal per cell.
/// A gap suppresses the entire cell, including its otherwise valid half.
pub fn resolve_surface(
    grid: SurfaceGrid<'_>,
    camera: SceneCamera,
    width: u32,
    height: u32,
    cancelled: impl Fn() -> bool,
) -> Result<ResolvedSurface, String> {
    resolve_scene_tile(
        grid,
        camera,
        [width, height],
        [0, 0, width, height],
        cancelled,
    )
}

/// Resolve a bounded crop of one orthographic plate. Width and centre of the
/// virtual film stay fixed across all bands, including the short final band.
/// Each band sees every primitive, including peaks beyond the target plane.
pub fn resolve_scene_tile(
    grid: SurfaceGrid<'_>,
    camera: SceneCamera,
    plate: [u32; 2],
    tile: [u32; 4],
    cancelled: impl Fn() -> bool,
) -> Result<ResolvedSurface, String> {
    let [full_w, full_h] = plate;
    let [x0, y0, width, height] = tile;
    if full_w > 32768
        || full_h > 32768
        || x0.checked_add(width).is_none_or(|x| x > full_w)
        || y0.checked_add(height).is_none_or(|y| y > full_h)
    {
        return Err("Choose a crop inside the virtual film, at most 32768 pixels per side.".into());
    }
    grid.validate()?;
    validate_view(width, height)?;
    let projection = Projection::new(camera, full_w, full_h)?;
    let colors = grid.colors(&cancelled)?;
    let vertices = project_vertices(grid, projection, &cancelled)?;
    let mut result = ResolvedSurface::blank(projection, tile);
    let mut budget = Work {
        remaining: MAX_CANDIDATES,
        cancelled: &cancelled,
    };
    for row in 0..grid.height - 1 {
        for col in 0..grid.width - 1 {
            if cancelled() {
                return Err("Scene preview cancelled.".into());
            }
            let [nw, ne, sw, se] = grid.cell(row, col);
            if [nw, ne, sw, se]
                .iter()
                .any(|&i| grid.elevations_m[i].is_none())
            {
                continue;
            }
            let id = 2 * (row * (grid.width - 1) + col);
            result.triangle(&vertices, &colors, [nw, ne, se], id, &mut budget)?;
            result.triangle(&vertices, &colors, [nw, se, sw], id + 1, &mut budget)?;
        }
    }
    if result.triangles == 0 {
        return Err("No unbroken terrain cells in this crop. Choose a wider extent.".into());
    }
    Ok(result)
}

fn project_vertices(
    grid: SurfaceGrid<'_>,
    projection: Projection,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Vertex>, String> {
    let first_e = grid.west_m - projection.camera.target_e_m;
    let first_n = grid.north_m - projection.camera.target_n_m;
    let mut vertices = Vec::with_capacity(grid.elevations_m.len());
    for row in 0..grid.height {
        if cancelled() {
            return Err("Scene projection cancelled.".into());
        }
        for col in 0..grid.width {
            let z = grid.elevations_m[(row * grid.width + col) as usize];
            // Finite depths identify valid samples. A gap cannot form a face.
            vertices.push(match z {
                Some(z) => projection.project(
                    first_e + f64::from(col) * grid.step_m,
                    first_n - f64::from(row) * grid.step_m,
                    f64::from(z),
                )?,
                None => Vertex {
                    x: 0.,
                    y: 0.,
                    depth: f64::INFINITY,
                },
            });
        }
    }
    Ok(vertices)
}

#[cfg(test)]
mod tests;
