//! Local feasibility probe, deliberately independent of the package and UI.
//! This module may see only the bounded, authorized lattice, never source paths.
use carto_core::scene_mesh::{SceneCamera, SurfaceGrid, resolve_scene_tile};
use serde_json::json;
use std::{io::Write, time::Instant};

#[cfg(test)]
mod tests;

const W: u32 = 3600;
const H: u32 = 2400;
const BAND: u32 = 256;
const TILE: u32 = 900;
pub(super) const RESERVED: u64 = 112 * 1024 * 1024;

pub(super) struct Pair {
    pub glb: Vec<u8>,
    pub proof: Vec<u8>,
    pub measurement: Vec<u8>,
}

fn check(cancel: &impl Fn() -> bool) -> Result<(), String> {
    if cancel() {
        Err("Scene probe stopped.".into())
    } else {
        Ok(())
    }
}
fn pad(bytes: &mut Vec<u8>, v: u8) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(v);
    }
}

fn png_header(
    dst: &mut Vec<u8>,
    width: u32,
    height: u32,
) -> Result<png::Writer<&mut Vec<u8>>, String> {
    let mut encoder = png::Encoder::new(dst, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_pixel_dims(Some(png::PixelDimensions {
        xppu: 11811,
        yppu: 11811,
        unit: png::Unit::Meter,
    }));
    encoder.write_header().map_err(|e| e.to_string())
}

struct Geometry {
    bytes: Vec<u8>,
    vertices: u32,
    triangles: u32,
    max_error_m: f64,
    origin: [f64; 3],
}

fn geometry(
    grid: SurfaceGrid<'_>,
    albedo: &[u8],
    limit: u32,
    cancel: &impl Fn() -> bool,
) -> Result<Geometry, String> {
    grid.preview_bytes(TILE, BAND)?;
    if albedo.len() != grid.rgba.len() {
        return Err("Color and terrain dimensions differ.".into());
    }
    let width = grid.width as usize;
    let mut used = vec![u32::MAX; grid.elevations_m.len()];
    let mut indices = Vec::new();
    let mut points = Vec::new();
    let mid_x = f64::from(grid.width - 1) * 0.5;
    let mid_y = f64::from(grid.height - 1) * 0.5;
    let origin = [
        grid.west_m + mid_x * grid.step_m,
        grid.north_m - mid_y * grid.step_m,
        0.,
    ];
    if !origin.iter().all(|v| v.is_finite()) {
        return Err("Invalid model origin.".into());
    }
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    let mut max_error_m = 0_f64;
    let mut triangles = 0_u32;
    let mut vertices = 0_u32;
    let mut opaque = true;
    let mut texture = vec![0u8; albedo.len()];
    for row in 0..grid.height - 1 {
        check(cancel)?;
        for col in 0..grid.width - 1 {
            let a = (row * grid.width + col) as usize;
            let [b, c, d] = [a + 1, a + width, a + width + 1];
            if [a, b, c, d].iter().any(|&i| grid.elevations_m[i].is_none()) {
                continue;
            }
            triangles += 2;
            if triangles > limit {
                return Err("Increase the profile triangle limit or narrow its clip.".into());
            }
            // Same NW–SE split as the depth pass. +Y is up, +Z is south.
            for i in [a, d, b, a, c, d] {
                if used[i] == u32::MAX {
                    used[i] = vertices;
                    vertices += 1;
                    let x = (i % width) as f64;
                    let y = (i / width) as f64;
                    let xyz = [
                        (x - mid_x) * grid.step_m,
                        f64::from(grid.elevations_m[i].ok_or("Missing vertex")?),
                        (y - mid_y) * grid.step_m,
                    ];
                    let mut error = 0.;
                    for (k, value) in xyz.iter().enumerate() {
                        let v = *value as f32;
                        if !v.is_finite() {
                            return Err("Vertex outside the local metre range.".into());
                        }
                        error += (*value - f64::from(v)).powi(2);
                        points.extend_from_slice(&v.to_le_bytes());
                        low[k] = low[k].min(v);
                        high[k] = high[k].max(v);
                    }
                    max_error_m = max_error_m.max(error.sqrt());
                    for uv in [
                        (x + 0.5) / f64::from(grid.width),
                        (y + 0.5) / f64::from(grid.height),
                    ] {
                        points.extend_from_slice(&(uv as f32).to_le_bytes());
                    }
                    opaque &= albedo[4 * i + 3] == 255;
                    texture[4 * i..4 * i + 4].copy_from_slice(&albedo[4 * i..4 * i + 4]);
                }
                indices.extend_from_slice(&used[i].to_le_bytes());
            }
        }
    }
    if triangles == 0 || max_error_m > 0.01 {
        return Err("No continuous cells or more than 1 cm of conversion error.".into());
    }
    let mut png = Vec::new();
    png_header(&mut png, grid.width, grid.height)?
        .write_image_data(&texture)
        .map_err(|e| e.to_string())?;
    let offsets = [points.len(), points.len() + indices.len()];
    points.append(&mut indices);
    points.extend_from_slice(&png);
    pad(&mut points, 0);
    let alpha_mode = if opaque { "OPAQUE" } else { "BLEND" };
    let doc = json!({
        "asset":{"version":"2.0","generator":"Better Cartography development probe"},
        "scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0,"name":"Terrain"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1},"indices":2,"material":0}]}],
        "materials":[{"name":"Terrain albedo","pbrMetallicRoughness":{"baseColorTexture":{"index":0},"metallicFactor":0.0,"roughnessFactor":1.0},"alphaMode":alpha_mode}],
        "images":[{"bufferView":2,"mimeType":"image/png"}],
        "textures":[{"source":0,"sampler":0}],"samplers":[{"wrapS":33071,"wrapT":33071,"minFilter":9729,"magFilter":9729}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":vertices,"type":"VEC3","min":low,"max":high},
            {"bufferView":0,"byteOffset":12,"componentType":5126,"count":vertices,"type":"VEC2"},
            {"bufferView":1,"componentType":5125,"count":triangles*3,"type":"SCALAR"}],
        "bufferViews":[
            {"buffer":0,"byteLength":offsets[0],"byteStride":20,"target":34962},
            {"buffer":0,"byteOffset":offsets[0],"byteLength":offsets[1]-offsets[0],"target":34963},
            {"buffer":0,"byteOffset":offsets[1],"byteLength":png.len()}],
        "buffers":[{"byteLength":points.len()}]
    });
    let mut description = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    pad(&mut description, b' ');
    let mut bytes = b"glTF".to_vec();
    for n in [
        2,
        28 + (description.len() + points.len()) as u32,
        description.len() as u32,
    ] {
        bytes.extend_from_slice(&n.to_le_bytes());
    }
    bytes.extend_from_slice(b"JSON");
    bytes.append(&mut description);
    bytes.extend_from_slice(&(points.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"BIN\0");
    bytes.append(&mut points);
    Ok(Geometry {
        bytes,
        vertices,
        triangles,
        max_error_m,
        origin,
    })
}

/// The reference plate never assembles a full depth, ID or RGBA image.
/// The encoded pair remains private until the common staging gate succeeds.
pub(super) fn pair(
    grid: SurfaceGrid<'_>,
    albedo: &[u8],
    camera: SceneCamera,
    triangle_limit: u32,
    byte_limit: u64,
    cancel: impl Fn() -> bool,
    progress: impl Fn(&str) -> bool,
) -> Result<Pair, String> {
    check(&cancel)?;
    camera.validate()?;
    let start = Instant::now();
    check(&|| !progress("terrain model"))?;
    let model = geometry(grid, albedo, triangle_limit, &cancel)?;
    if model.bytes.len() as u64 > byte_limit {
        return Err("The model exceeds this profile’s output limit.".into());
    }
    let model_ms = start.elapsed().as_millis();
    check(&|| !progress("guide proof"))?;
    let mut proof = Vec::new();
    let mut controls = 0u64;
    let mut depth_controls = Vec::new();
    let mut error = 0_f64;
    let (s, c) = camera.heading_deg.to_radians().sin_cos();
    let (down, forward) = camera.depression_deg.to_radians().sin_cos();
    let scale = f64::from(W) / camera.width_m;
    {
        let mut writer = png_header(&mut proof, W, H)?;
        let mut stream = writer.stream_writer().map_err(|e| e.to_string())?;
        for y0 in (0..H).step_by(BAND as usize) {
            let rows = (H - y0).min(BAND);
            let mut band = vec![0; (rows * W * 4) as usize];
            for x0 in (0..W).step_by(TILE as usize) {
                check(&cancel)?;
                let cols = (W - x0).min(TILE);
                let tile = resolve_scene_tile(grid, camera, [W, H], [x0, y0, cols, rows], &cancel)?;
                for (row, data) in tile.rgba.chunks_exact((cols * 4) as usize).enumerate() {
                    let offset = (row * W as usize + x0 as usize) * 4;
                    band[offset..offset + data.len()].copy_from_slice(data);
                }
                // Reproject visible, depth-resolved world hits with the full
                // film equations, independently of the crop projection.
                for y in (0..rows).step_by(17) {
                    for x in (0..cols).step_by(17) {
                        if let Some(hit) = tile.pick(x, y) {
                            // A sparse subset of the actual winning samples for independent
                            // ray and GPU comparisons. At most 7 × 2 per tile, 40 tiles.
                            if x.is_multiple_of(17 * 8) && y.is_multiple_of(17 * 8) {
                                depth_controls.push(json!({
                                    "x": x0 + x, "y": y0 + y, "depth_m": hit.depth_m,
                                    "east_m": hit.east_m, "north_m": hit.north_m, "height_m": hit.height_m
                                }));
                            }
                            let east = hit.east_m - camera.target_e_m;
                            let north = hit.north_m - camera.target_n_m;
                            let h = (hit.height_m - camera.target_h_m) * camera.exaggeration;
                            let px = f64::from(W) * 0.5 + scale * (east * c - north * s);
                            let py = f64::from(H) * 0.5
                                - scale * ((east * s + north * c) * down + h * forward);
                            error = error.max(
                                (px - f64::from(x + x0) - 0.5).hypot(py - f64::from(y + y0) - 0.5),
                            );
                            controls += 1;
                        }
                    }
                }
            }
            check(&cancel)?;
            stream.write_all(&band).map_err(|e| e.to_string())?;
        }
        stream.finish().map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
    }
    if controls == 0 || error > 0.25 {
        return Err("Choose a view with visible terrain and verified control points.".into());
    }
    let measurement=serde_json::to_vec_pretty(&json!({
        "probe_version":1,"camera":camera,"plate_px":[W,H],"ppi":300,
        "film_band_rows":BAND,"tile_columns":TILE,"cpu_controls":controls,
        "depth_controls":depth_controls,
        "max_reprojection_error_px":error, "reserved_bytes":RESERVED,
        "model_local_origin_east_north_height_m":model.origin,"model_height_factor":1,
        "model_vertices":model.vertices,"triangles":model.triangles,"max_coordinate_error_m":model.max_error_m,
        "model_ms":model_ms,"proof_ms":start.elapsed().as_millis()-model_ms,
        "model_bytes":model.bytes.len(),"proof_bytes":proof.len(),
        "qualification":"Development only. CPU reference, no native GPU comparison."
    })).map_err(|e|e.to_string())?;
    if (measurement.len() + model.bytes.len() + proof.len()) as u64 > byte_limit {
        return Err("The probe pair exceeds this profile’s output limit.".into());
    }
    check(&cancel)?;
    Ok(Pair {
        glb: model.bytes,
        proof,
        measurement,
    })
}
