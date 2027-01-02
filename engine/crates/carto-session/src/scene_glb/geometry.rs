//! Indexed terrain primitives in local metres. Geographic coordinates,
//! profile, camera and source identifiers never enter the distributed GLB.
mod materials;
mod ribbons;
use super::{GlbComponents, GlbMaterial, GlbMetrics};
use crate::scene_surface::SceneSurface;
use carto_core::scene_profile::{ProfileSettings, PublishTarget, PublishUnits};
use serde_json::{Value, json};

const STRIDE: u64 = 32; // FLOAT position, normal, texel-centre UV
const FACE_BYTES: u64 = 12; // three UNSIGNED_INT indices
const LIMIT: &str = "Reduce the model clip to at most 512,000 native samples.";
const MEMORY: &str = "Not enough memory for the model. Reduce the clip and retry.";
const PRECISION: &str =
    "Model precision exceeds 1 cm. Reduce the clip or move the height pivot closer to the terrain.";

#[derive(Default, Clone, Copy)]
struct Vertex {
    position: [f32; 3],
    normal: [f64; 3],
    index: u32,
}

/// Reserve before reading or allocating. In addition to the separate source
/// grant, allow for one state record and reverse index per sample, one output
/// file, an independent decoded mesh, and fixed GLB/JSON framing scratch.
/// Each sample can start at most two triangles. No triangle list is retained.
pub(super) fn scratch_bytes(samples: u64) -> Result<u64, String> {
    if !(4..=512_000).contains(&samples) {
        return Err(LIMIT.into());
    }
    let per_sample = size_of::<Vertex>() as u64 + 4 + 2 * (STRIDE + 2 * FACE_BYTES);
    samples
        .checked_mul(per_sample)
        .and_then(|bytes| bytes.checked_add(64 << 10))
        .ok_or_else(|| LIMIT.into())
}

fn check(cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        Err("Terrain model export cancelled.".into())
    } else {
        Ok(())
    }
}

pub(super) fn encode(
    s: &SceneSurface,
    settings: &ProfileSettings,
    cancelled: impl Fn() -> bool,
) -> Result<(Vec<u8>, GlbMetrics), String> {
    native(s)?.write(settings, &cancelled)
}

pub(super) fn textured_scratch_bytes(
    samples: u64,
    water: bool,
    routes: bool,
) -> Result<u64, String> {
    let base = scratch_bytes(samples)?;
    // Per plane: decoded RGBA, staged and final PNG (bounded to 6 B per
    // sample + framing), plus filtered rows and codec workspace. Routes
    // budget a bounded temporary, staging, final and decoded copy each.
    Ok(base
        + (8 << 20)
        + samples * (16 * (1 + u64::from(water)) + 8)
        + if routes { 24 << 20 } else { 0 })
}

pub(super) fn encode_textured(
    s: &SceneSurface,
    settings: &ProfileSettings,
    material: GlbMaterial,
    cancelled: impl Fn() -> bool,
) -> Result<(Vec<u8>, GlbMetrics, GlbComponents), String> {
    let grid = native(s)?;
    let textures = s
        .textures
        .as_ref()
        .ok_or("Missing required land texture.")?;
    if textures.color_space != "sRGB" {
        return Err("Use sRGB terrain textures.".into());
    }
    let land = match material {
        GlbMaterial::Relightable => &textures.land_albedo_rgba,
        GlbMaterial::Baked => &textures.shaded_rgba,
    };
    let water = textures
        .water_fingerprint
        .as_ref()
        .map(|_| textures.water_mask.as_slice());
    materials::Layers {
        material,
        land,
        water,
        routes: &s.features,
    }
    .encode(&grid, settings, &cancelled)
}

fn native(s: &SceneSurface) -> Result<Grid<'_>, String> {
    if s.stride != 1 {
        return Err("Rebuild the model from native elevation samples.".into());
    }
    Ok(Grid {
        width: s.width,
        height: s.height,
        west: s.easting_m,
        north: s.northing_m,
        step: s.resolution_m,
        heights: &s.heights_m,
    })
}

/// The input window is already clipped by the session using the original
/// processing grid's f64 sample centres. Only complete cells are authorized.
struct Grid<'a> {
    width: u32,
    height: u32,
    west: f64,
    north: f64,
    step: f64,
    heights: &'a [Option<f32>],
}

/// Recheck registration against the authorized clip on both export and reopen.
pub(super) fn model_origin(
    settings: &ProfileSettings,
    [west, north]: [f64; 2],
    [width, height]: [u32; 2],
    step: f64,
) -> Result<[f64; 3], String> {
    scratch_bytes(u64::from(width) * u64::from(height))?;
    if width < 2 || height < 2 {
        return Err("Choose a clip containing at least two complete rows and columns.".into());
    }
    let clip = settings.clip;
    if settings.target != PublishTarget::Model
        || settings.units != PublishUnits::Metres
        || !(0.5..=4.).contains(&settings.height_factor)
        || !settings.pivot_m.is_finite()
        || !step.is_finite()
        || step <= 0.
        || !clip.is_valid()
    {
        return Err("Use a valid metre model profile, finite pivot and native grid.".into());
    }
    let dx = f64::from(width - 1) * step;
    let dz = f64::from(height - 1) * step;
    let east = west + dx;
    let south = north - dz;
    // The last sample can differ by a few ulps from grid.origin +
    // (grid.index + 0.5) * step after regrouping the additions.
    let axis = |lo: f64, hi: f64, low: f64, high: f64| {
        let eps = 8. * f64::EPSILON * lo.abs().max(hi.abs()).max(1.);
        lo.is_finite()
            && hi.is_finite()
            && lo < hi
            && eps < step.min(0.001)
            && lo >= low - eps
            && hi <= high + eps
    };
    if !axis(west, east, clip.min_x, clip.max_x) || !axis(south, north, clip.min_y, clip.max_y) {
        return Err(
            "The native model grid is outside the clip or cannot resolve its sample spacing."
                .into(),
        );
    }
    Ok([west + dx * 0.5, north - dz * 0.5, settings.pivot_m])
}

impl Grid<'_> {
    fn origin(&self, settings: &ProfileSettings) -> Result<[f64; 3], String> {
        if u64::from(self.width) * u64::from(self.height) != self.heights.len() as u64 {
            return Err("The elevation samples do not match the model grid.".into());
        }
        model_origin(
            settings,
            [self.west, self.north],
            [self.width, self.height],
            self.step,
        )
    }

    fn sample(&self, i: usize) -> [f64; 2] {
        let w = self.width as usize;
        [(i % w) as f64, (i / w) as f64]
    }

    /// Traverse all sides regardless of camera. NW–SE is the scene diagonal.
    /// In east/up/south axes both windings have a positive Y cross product.
    fn faces(
        &self,
        cancelled: &dyn Fn() -> bool,
        mut emit: impl FnMut([usize; 3]) -> Result<(), String>,
    ) -> Result<(), String> {
        let w = self.width as usize;
        for row in 0..self.height as usize - 1 {
            for col in 0..w - 1 {
                if col.is_multiple_of(1024) {
                    check(cancelled)?;
                }
                let a = row * w + col;
                let [b, c, d] = [a + 1, a + w, a + w + 1];
                if [a, b, c, d].iter().all(|&i| self.heights[i].is_some()) {
                    emit([a, d, b])?;
                    emit([a, c, d])?;
                }
            }
        }
        Ok(())
    }

    fn write(
        &self,
        settings: &ProfileSettings,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<u8>, GlbMetrics), String> {
        self.write_with(settings, cancelled, |_, _, _| Ok(Vec::new()))
    }

    fn write_with(
        &self,
        settings: &ProfileSettings,
        cancelled: &dyn Fn() -> bool,
        components: impl FnOnce(&mut Value, &[u32], u32) -> Result<Vec<u8>, String>,
    ) -> Result<(Vec<u8>, GlbMetrics), String> {
        check(cancelled)?;
        let origin = self.origin(settings)?;
        let factor = settings.height_factor;
        let pivot = settings.pivot_m;
        let w = f64::from(self.width);
        let h = f64::from(self.height);
        let mut points = Vec::new();
        points
            .try_reserve_exact(self.heights.len())
            .map_err(|_| MEMORY)?;
        for (i, height) in self.heights.iter().enumerate() {
            if i.is_multiple_of(1024) {
                check(cancelled)?;
            }
            let mut vertex = Vertex::default();
            if let Some(z) = height {
                let [x, y] = self.sample(i);
                // Applying pivot + factor*(z-pivot) and then subtracting
                // origin[2] cancels the pivot term exactly.
                vertex.position = [
                    (x - (w - 1.) * 0.5) * self.step,
                    (f64::from(*z) - pivot) * factor,
                    (y - (h - 1.) * 0.5) * self.step,
                ]
                .map(|v| v as f32);
                if !vertex.position.iter().all(|v| v.is_finite()) {
                    return Err(
                        "Nonfinite model vertex. Check the elevation and height pivot.".into(),
                    );
                }
            }
            points.push(vertex);
        }
        let mut triangles = 0;
        self.faces(cancelled, |face| {
            triangles += 1;
            if triangles > settings.triangle_limit {
                return Err("Increase the profile triangle limit or reduce the model clip.".into());
            }
            accumulate(&mut points, face)
        })?;
        if triangles == 0 {
            return Err("No complete cells in the model clip. Choose continuous terrain.".into());
        }

        // Positive normal Y identifies referenced points. A void, or an
        // isolated sample adjacent only to voids, has no bounds or vertex.
        let mut source = Vec::new();
        source.try_reserve_exact(points.len()).map_err(|_| MEMORY)?;
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let mut error = 0_f64;
        for (i, point) in points.iter_mut().enumerate() {
            if i.is_multiple_of(1024) {
                check(cancelled)?;
            }
            if point.normal[1] == 0. {
                continue;
            }
            point.index = source.len() as u32;
            source.push(i as u32);
            for k in 0..3 {
                min[k] = min[k].min(point.position[k]);
                max[k] = max[k].max(point.position[k]);
            }
            // Decode the exact f32 coordinates and apply the private inverse
            // in f64. Measure in physical metres even on an exaggerated model.
            let [x, y, z] = point.position.map(f64::from);
            let [c, r] = self.sample(i);
            let height = f64::from(self.heights[i].ok_or("Missing height")?);
            let de = (origin[0] + x) - (self.west + c * self.step);
            let dn = (origin[1] - z) - (self.north - r * self.step);
            let dh = (pivot + y / factor) - height;
            let distance = de.hypot(dn).hypot(dh);
            // An illustrated height can magnify rounding in the delivered
            // model. Enforce the same threshold in its own local frame.
            let local = (x - (c - (w - 1.) * 0.5) * self.step)
                .hypot(z - (r - (h - 1.) * 0.5) * self.step)
                .hypot(y - (height - pivot) * factor);
            if !distance.is_finite() || distance > 0.01 || local > 0.01 {
                return Err(PRECISION.into());
            }
            error = error.max(distance);
        }
        let vertices = source.len() as u32;
        let decoded = u64::from(vertices) * STRIDE + u64::from(triangles) * FACE_BYTES;
        let mut doc = terrain_document(vertices, triangles, min, max, decoded);
        let extra = components(&mut doc, &source, triangles)?;
        let bin_bytes = decoded + extra.len() as u64;
        doc["buffers"][0]["byteLength"] = json!(bin_bytes);
        let mut bytes = header(&doc, bin_bytes, settings.byte_limit)?;
        let expected = bytes.len() as u64 + bin_bytes;
        for (index, &i) in source.iter().enumerate() {
            if index.is_multiple_of(1024) {
                check(cancelled)?;
            }
            let point = points[i as usize];
            let [x, y, z] = point.normal;
            let length = x.hypot(y).hypot(z);
            let normal = point.normal.map(|v| (v / length) as f32);
            let [col, row] = self.sample(i as usize);
            let uv = [((col + 0.5) / w) as f32, ((row + 0.5) / h) as f32];
            for component in point.position.into_iter().chain(normal).chain(uv) {
                bytes.extend_from_slice(&component.to_le_bytes());
            }
        }
        // No simplification. Verify every source face through the compact
        // remap in its original precision. Include all three dimensions so a
        // wrong index cannot pass just because two heights happen to match.
        let mut deviation = 0_f64;
        self.faces(cancelled, |face| {
            for i in face {
                let index = points[i].index;
                let j = source[index as usize] as usize;
                let [x, y] = self.sample(i);
                let [u, v] = self.sample(j);
                let a = f64::from(self.heights[i].ok_or("Missing source control")?);
                let b = f64::from(self.heights[j].ok_or("Missing model control")?);
                let delta = ((x - u) * self.step)
                    .hypot((y - v) * self.step)
                    .hypot(a - b);
                deviation = deviation.max(delta);
                bytes.extend_from_slice(&index.to_le_bytes());
            }
            Ok(())
        })?;
        for piece in extra.chunks(64 << 10) {
            check(cancelled)?;
            bytes.extend_from_slice(piece);
        }
        check(cancelled)?;
        if bytes.len() as u64 != expected || deviation != 0. {
            return Err("The model did not preserve all source faces.".into());
        }
        Ok((
            bytes,
            GlbMetrics {
                vertices,
                triangles,
                decoded_bytes: decoded,
                max_coordinate_error_m: error,
                max_simplification_error_m: deviation,
                origin_m: origin,
                height_factor: factor,
                pivot_m: pivot,
            },
        ))
    }
}

// Area-weighted normals from the actual delivered positions. Use f64
// differences and products to avoid underflow in narrow or steep cells.
fn accumulate(points: &mut [Vertex], face: [usize; 3]) -> Result<(), String> {
    let [a, b, c] = face.map(|i| points[i].position.map(f64::from));
    let [x, y, z] = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let [u, v, w] = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let normal = [y * w - z * v, z * u - x * w, x * v - y * u];
    if normal[1] <= 0. {
        return Err("Model spacing collapsed. Use a valid metre grid.".into());
    }
    for i in face {
        for (sum, n) in points[i].normal.iter_mut().zip(normal) {
            *sum += n;
        }
    }
    Ok(())
}

fn terrain_document(
    vertices: u32,
    triangles: u32,
    min: [f32; 3],
    max: [f32; 3],
    decoded: u64,
) -> Value {
    let vertex_bytes = u64::from(vertices) * STRIDE;
    json!({
        "asset":{"version":"2.0"},
        "scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0,"name":"Terrain"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2},"indices":3}]}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":vertices,"type":"VEC3","min":min,"max":max},
            {"bufferView":0,"byteOffset":12,"componentType":5126,"count":vertices,"type":"VEC3"},
            {"bufferView":0,"byteOffset":24,"componentType":5126,"count":vertices,"type":"VEC2"},
            {"bufferView":1,"componentType":5125,"count":triangles*3,"type":"SCALAR"}],
        "bufferViews":[
            {"buffer":0,"byteLength":vertex_bytes,"byteStride":STRIDE,"target":34962},
            {"buffer":0,"byteOffset":vertex_bytes,"byteLength":decoded-vertex_bytes,"target":34963}],
        "buffers":[{"byteLength":decoded}]
    })
}

fn header(doc: &Value, decoded: u64, limit: u64) -> Result<Vec<u8>, String> {
    let mut json = serde_json::to_vec(doc).map_err(|e| e.to_string())?;
    json.resize(json.len().next_multiple_of(4), b' ');
    // All lengths are now exact. Reserve once and write directly into
    // the final GLB. The binary payload is already four-byte aligned.
    let length = u32::try_from(28 + json.len() as u64 + decoded).map_err(|_| LIMIT)?;
    if u64::from(length) > limit {
        return Err("Increase the profile byte limit or reduce the model clip.".into());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length as usize)
        .map_err(|_| MEMORY)?;
    bytes.extend_from_slice(b"glTF");
    for word in [2, length, json.len() as u32] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(b"JSON");
    bytes.extend_from_slice(&json);
    bytes.extend_from_slice(&(decoded as u32).to_le_bytes());
    bytes.extend_from_slice(b"BIN\0");
    Ok(bytes)
}

#[cfg(test)]
mod tests;
