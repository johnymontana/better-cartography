//! Sidecars of the just-encoded relightable model. The GLB's texel-centre
//! UVs select the exact occupied samples, including translucent ground.
//! All planes are north first with column/row centres at (i+.5,j+.5).
//! Only the opt-in GeoTIFF contains projected coordinates.
use super::{GlbComponents, GlbMaterial, GlbMetrics, KitOptions, invalid};
use crate::{SessionError, scene_surface::SceneSurface};
use carto_terrain::TerrainReadControl;
use serde::Deserialize;
use std::io::Write;

mod routes;
#[cfg(test)]
mod tests;

type Files = Vec<(&'static str, Vec<u8>)>;
const MIB: u64 = 1 << 20;
const ALIGN: &str = "Rebuild the registered relightable model before exporting the artist kit.";

/// Extra grant held through staging. Per sample allow 6 bytes of embedded
/// PNG, two grey PNGs at 2 each, validity and a grey scratch plane. A normal
/// PNG and its RGBA plane need another 10. That plane is released before
/// occlusion. The fixed grant covers codec rows, framing and GLB metadata.
/// Height has a separate bounded GDAL workspace. Routes include JSON and
/// the clipped line coordinates. The caller bounds native samples first.
pub(super) fn scratch_bytes(samples: u64, routes: bool, options: KitOptions) -> u64 {
    let maps = options.normals || options.occlusion;
    let fixed = 6 + 16 * u64::from(options.height) + 12 * u64::from(routes);
    (fixed * MIB).saturating_add(samples.saturating_mul(12 + 10 * u64::from(maps)))
}

pub(super) fn encode(
    s: &SceneSurface,
    glb: &[u8],
    geometry: &GlbMetrics,
    parts: &GlbComponents,
    options: KitOptions,
    control: &TerrainReadControl,
) -> Result<Files, SessionError> {
    control.check_cancelled()?;
    if options.height && !options.geographic {
        return Err(invalid("Enable geographic sharing to include height.tif."));
    }
    let n = s.heights_m.len();
    if s.stride != 1
        || s.width < 2
        || s.height < 2
        || n > 512_000
        || u64::from(s.width) * u64::from(s.height) != n as u64
        || parts.material != GlbMaterial::Relightable
        || parts.routes as usize != s.features.len()
    {
        return Err(invalid(ALIGN));
    }

    let (vertices, tint) = planes(glb, geometry.vertices as usize, n)?;
    let mut valid = vec![0; n];
    let mut normals = options.normals.then(|| vec![0; n * 4]);
    let mut occlusion = options.occlusion.then(|| vec![0; n]);
    for (j, vertex) in vertices.chunks_exact(32).enumerate() {
        if j.is_multiple_of(512) {
            control.check_cancelled()?;
        }
        let component =
            |at: usize| f64::from(f32::from_le_bytes(std::array::from_fn(|i| vertex[at + i])));
        let col = (component(24) * f64::from(s.width)).floor();
        let row = (component(28) * f64::from(s.height)).floor();
        if !(0.0..f64::from(s.width)).contains(&col) || !(0.0..f64::from(s.height)).contains(&row) {
            return Err(invalid(ALIGN));
        }
        let i = row as usize * s.width as usize + col as usize;
        let Some(h) = s.heights_m[i] else {
            return Err(invalid(ALIGN));
        };
        if valid[i] != 0 {
            return Err(invalid(ALIGN));
        }
        valid[i] = 255;
        let normal = [component(12), component(16), component(20)];
        if let Some(map) = &mut normals {
            // Linear object space. RGB = [+east,+up,+south] * .5 + .5.
            let [x, y, z] = normal.map(|c| ((c + 1.) * 127.5).round() as u8);
            map[4 * i..4 * i + 4].copy_from_slice(&[x, y, z, 255]);
        }
        if let Some(map) = &mut occlusion {
            map[i] = visibility(s, i, h, geometry.height_factor, normal);
        }
    }
    let mut files = vec![
        ("tint.png", tint.to_vec()),
        ("validity.png", png(s, &valid, control)?),
    ];
    if let Some(map) = normals {
        files.push(("normals.png", png(s, &map, control)?));
    }
    if let Some(map) = occlusion {
        files.push(("occlusion.png", png(s, &map, control)?));
    }
    if parts.water {
        // Same unassociated linear alpha as Water. Do not infer a shoreline
        // from the colour of the lake, or copy water from unsupported samples.
        let texture = s
            .textures
            .as_ref()
            .filter(|t| t.water_fingerprint.is_some() && t.water_mask.len() == n)
            .ok_or_else(|| invalid("Missing registered water.png mask."))?;
        let mask: Vec<_> = texture
            .water_mask
            .iter()
            .zip(&valid)
            .map(|(a, b)| a & b)
            .collect();
        files.push(("water.png", png(s, &mask, control)?));
    }
    if options.height {
        files.push(("height.tif", height(s, &valid, control)?));
    }
    if parts.routes != 0 {
        routes::append(&mut files, s, geometry, options.annotations, control)?;
    } else if options.annotations {
        return Err(invalid(
            "Select a ground route before including its annotation.",
        ));
    }
    control.check_cancelled()?;
    Ok(files)
}

// Read only the two required views of our own, in-memory G02 product.
// A moved file or an external GLB never enters this writer.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    buffer_views: Vec<View>,
    images: Vec<Image>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct View {
    #[serde(default)]
    byte_offset: usize,
    byte_length: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    name: String,
    buffer_view: usize,
}

fn planes(glb: &[u8], vertices: usize, samples: usize) -> Result<(&[u8], &[u8]), SessionError> {
    let error = || invalid(ALIGN);
    let length = glb
        .get(12..16)
        .and_then(|a| a.try_into().ok())
        .map(u32::from_le_bytes)
        .filter(|&n| n <= 256 << 10)
        .ok_or_else(error)? as usize;
    let end = 20 + length;
    let header: Header =
        serde_json::from_slice(glb.get(20..end).ok_or_else(error)?).map_err(|_| error())?;
    let bin = glb.get(end + 8..).ok_or_else(error)?;
    let view = |index: usize| {
        let v = header.buffer_views.get(index)?;
        bin.get(v.byte_offset..)?.get(..v.byte_length)
    };
    let positions = view(0)
        .filter(|v| v.len() == 32 * vertices)
        .ok_or_else(error)?;
    let image = header
        .images
        .first()
        .filter(|v| v.name == "Land")
        .ok_or_else(error)?;
    let tint = view(image.buffer_view)
        .filter(|v| v.starts_with(b"\x89PNG\r\n\x1a\n") && v.len() <= 6 * samples + 4096)
        .ok_or_else(error)?;
    Ok((positions, tint))
}

fn png(
    s: &SceneSurface,
    pixels: &[u8],
    control: &TerrainReadControl,
) -> Result<Vec<u8>, SessionError> {
    // Numeric data, never sRGB. Limit the stream even for incompressible rows.
    let rgba = pixels.len() == s.heights_m.len() * 4;
    let stride = s.width as usize * if rgba { 4 } else { 1 };
    let cap = 4096 + s.heights_m.len() * if rgba { 6 } else { 2 };
    let mut bytes = vec![0; cap];
    let mut destination = bytes.as_mut_slice();
    let error = |_: png::EncodingError| invalid("Could not encode an artist kit data map.");
    {
        let mut encoder = png::Encoder::new(&mut destination, s.width, s.height);
        encoder.set_color(if rgba {
            png::ColorType::Rgba
        } else {
            png::ColorType::Grayscale
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(error)?;
        let mut stream = writer.stream_writer().map_err(error)?;
        for row in pixels.chunks_exact(stride) {
            control.check_cancelled()?;
            stream
                .write_all(row)
                .map_err(|_| invalid("Could not write an artist kit data row."))?;
        }
        stream.finish().map_err(error)?;
        writer.finish().map_err(error)?;
    }
    let len = cap - destination.len();
    bytes.truncate(len);
    Ok(bytes)
}

/// An inexpensive one-cell visibility estimate. The positive projection onto
/// the mesh normal measures how far a neighbour rises above the tangent plane.
/// Missing directions are open, and no sample contributes across a void.
fn visibility(s: &SceneSurface, i: usize, h: f32, factor: f64, n: [f64; 3]) -> u8 {
    let w = s.width as usize;
    let (x, y) = ((i % w) as i32, (i / w) as i32);
    let mut blocked = 0.;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (col, row) = (x + dx, y + dy);
            if (dx == 0 && dy == 0)
                || col < 0
                || row < 0
                || col >= s.width as i32
                || row >= s.height as i32
            {
                continue;
            }
            let supported = (y.max(row) - 1..=y.min(row))
                .any(|r| (x.max(col) - 1..=x.min(col)).any(|c| cell(s, c, r).is_some()));
            if !supported {
                continue;
            }
            let Some(other) = s.heights_m[row as usize * w + col as usize] else {
                continue;
            };
            let v = [
                f64::from(dx) * s.resolution_m,
                (f64::from(other) - f64::from(h)) * factor,
                f64::from(dy) * s.resolution_m,
            ];
            let dot = v[0] * n[0] + v[1] * n[1] + v[2] * n[2];
            blocked += (dot / v[0].hypot(v[1]).hypot(v[2])).clamp(0., 1.);
        }
    }
    (255. * (1. - blocked / 8.)).round() as u8
}

fn cell(s: &SceneSurface, col: i32, row: i32) -> Option<[f64; 4]> {
    if col < 0 || row < 0 || col >= s.width as i32 - 1 || row >= s.height as i32 - 1 {
        return None;
    }
    let w = s.width as usize;
    let i = row as usize * w + col as usize;
    let h = &s.heights_m;
    Some([h[i]?, h[i + 1]?, h[i + w]?, h[i + w + 1]?].map(f64::from))
}

fn height(
    s: &SceneSurface,
    valid: &[u8],
    control: &TerrainReadControl,
) -> Result<Vec<u8>, SessionError> {
    use carto_data::raster::{crs_wkt, write_float32_geotiff};
    use std::os::unix::fs::PermissionsExt;
    control.check_cancelled()?;
    // GDAL allocates whole 256² tiles even for extremely narrow clips.
    if s.width.div_ceil(256) * s.height.div_ceil(256) > 16 {
        return Err(invalid(
            "Reduce the long edge of the height.tif clip or omit heights.",
        ));
    }
    let error = || invalid("Could not write the registered height.tif.");
    let step = s.resolution_m;
    let transform = [
        s.easting_m - step / 2.,
        step,
        0.,
        s.northing_m + step / 2.,
        0.,
        -step,
    ];
    let wkt = crs_wkt(&s.grid_crs).map_err(|_| error())?;
    let data: Vec<_> = s
        .heights_m
        .iter()
        .zip(valid)
        .map(|(&h, &v)| h.filter(|_| v != 0).unwrap_or(f32::NAN))
        .collect();
    // Keep the location private even with a shared system temp directory.
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| error())?;
    let path = dir.path().join("height.tif");
    write_float32_geotiff(
        &path,
        s.width as usize,
        s.height as usize,
        transform,
        &wkt,
        &data,
        f32::NAN,
    )
    .map_err(|_| error())?;
    control.check_cancelled()?;
    if path.metadata().map_err(|_| error())?.len() > 5 * MIB {
        return Err(error());
    }
    let bytes = std::fs::read(path).map_err(|_| error())?;
    dir.close().map_err(|_| error())?;
    Ok(bytes)
}
