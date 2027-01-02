//! glTF base-colour PNGs use sRGB RGB and linear, unassociated alpha.
//! Every image shares the geometry's north-first texel-centre registration.
use super::{
    GlbComponents, GlbMaterial, GlbMetrics, Grid, MEMORY, ProfileSettings, check, ribbons,
};
use crate::scene_appearance::LAKE_SRGB;
use carto_core::scene_mesh::features::FeatureOverlay;
use carto_terrain::{color_sampling::linear_premultiplied_to_rgba8, tint::linear_premultiplied};
use serde_json::{Value, json};
use std::io::Write;

pub(super) struct Layers<'a> {
    pub material: GlbMaterial,
    pub land: &'a [u8],
    pub water: Option<&'a [u8]>,
    pub routes: &'a [FeatureOverlay],
}

impl Layers<'_> {
    pub(super) fn encode(
        &self,
        grid: &Grid<'_>,
        settings: &ProfileSettings,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<u8>, GlbMetrics, GlbComponents), String> {
        let count = grid.heights.len();
        let water = self.water.is_some();
        super::textured_scratch_bytes(count as u64, water, !self.routes.is_empty())?;
        if self.land.len() != count * 4 || self.water.is_some_and(|mask| mask.len() != count) {
            return Err("Missing or unregistered terrain texture.".into());
        }
        if self.routes.len() > carto_core::scene_feature::MAX_FEATURES {
            return Err("Too many selected routes.".into());
        }
        let planes = 1 + u32::from(water);
        let mut parts = GlbComponents {
            material: self.material,
            water,
            routes: self.routes.len() as u32,
            route_vertices: 0,
            route_triangles: 0,
            water_vertices: 0,
            water_triangles: 0,
            texture_bytes: count as u64 * 4 * u64::from(planes),
        };
        let (bytes, metrics) = grid.write_with(settings, cancelled, |doc, source, triangles| {
            let remaining = settings
                .triangle_limit
                .checked_sub(planes * triangles)
                .ok_or(
                    "Include both terrain and water in the triangle limit or narrow the clip.",
                )?;
            let mut limits = ribbons::Limits::new(remaining);
            let mut used = vec![false; count];
            for &i in source {
                used[i as usize] = true;
            }
            let baked = self.material == GlbMaterial::Baked;
            if baked {
                // Keep a complete ordinary PBR material for viewers that do
                // not implement unlit. Those viewers may light it again.
                doc["extensionsUsed"] = json!(["KHR_materials_unlit"]);
            }
            doc["samplers"] =
                json!([{"magFilter":9729,"minFilter":9729,"wrapS":33071,"wrapT":33071}]);
            doc["materials"] = json!([]);
            doc["textures"] = json!([]);
            doc["images"] = json!([]);
            let mut output = Output {
                offset: doc["buffers"][0]["byteLength"]
                    .as_u64()
                    .ok_or("Missing geometry buffer")?,
                doc,
                data: Vec::new(),
                baked,
            };
            let png_limit = 6 * count + 4096;
            let route_limit = if self.routes.is_empty() {
                0
            } else {
                ribbons::MAX_BYTES
            };
            output
                .data
                .try_reserve_exact(planes as usize * (png_limit + 3) + route_limit)
                .map_err(|_| MEMORY)?;
            let opaque = output.png(grid, &used, self.land, false, cancelled)?;
            output.image("Land", opaque)?;
            if let Some(coverage) = self.water {
                parts.water_vertices = source.len() as u32;
                parts.water_triangles = triangles;
                output.png(grid, &used, coverage, true, cancelled)?;
                output.image("Water", false)?;
            }
            for (index, feature) in self.routes.iter().enumerate() {
                check(cancelled)?;
                let number = index + 1;
                let ribbon = ribbons::build(grid, settings, feature, &mut limits, cancelled)
                    .map_err(|message| format!("Route {number}: {message}"))?;
                parts.route_vertices += ribbon.points.len() as u32;
                parts.route_triangles += (ribbon.indices.len() / 3) as u32;
                output.route(&ribbon, number, cancelled)?;
            }
            Ok(output.data)
        })?;
        Ok((bytes, metrics, parts))
    }
}

struct Output<'a> {
    doc: &'a mut Value,
    offset: u64,
    data: Vec<u8>,
    baked: bool,
}

fn push(array: &mut Value, item: Value) -> Result<usize, String> {
    let items = array.as_array_mut().ok_or("Invalid GLB document array")?;
    let index = items.len();
    items.push(item);
    Ok(index)
}

impl Output<'_> {
    fn material(&mut self, name: &str, mut pbr: Value, opaque: bool) -> Result<usize, String> {
        pbr["metallicFactor"] = json!(0);
        pbr["roughnessFactor"] = json!(1);
        let mut material = json!({"name":name,"pbrMetallicRoughness":pbr});
        if !opaque {
            material["alphaMode"] = json!("BLEND");
        }
        if self.baked {
            material["extensions"] = json!({"KHR_materials_unlit":{}});
        }
        push(&mut self.doc["materials"], material)
    }

    fn view(&mut self, start: usize, layout: Value) -> Result<usize, String> {
        let mut view = layout;
        view["buffer"] = json!(0);
        view["byteOffset"] = json!(self.offset + start as u64);
        view["byteLength"] = json!(self.data.len() - start);
        push(&mut self.doc["bufferViews"], view)
    }

    // Stream bounded rows directly into the staged payload. An unused
    // sample (including an isolated DEM point) must not reveal texture data.
    fn png(
        &mut self,
        grid: &Grid<'_>,
        used: &[bool],
        plane: &[u8],
        water: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, String> {
        let start = self.data.len();
        let cap = 6 * used.len() + 4096;
        self.data.resize(start + cap, 0);
        let mut destination = &mut self.data[start..];
        let mut opaque = true;
        let mut visible = false;
        let lake = linear_premultiplied_to_rgba8(linear_premultiplied(LAKE_SRGB))
            .map_err(|e| e.to_string())?;
        {
            let mut encoder = png::Encoder::new(&mut destination, grid.width, grid.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            let mut stream = writer.stream_writer().map_err(|e| e.to_string())?;
            let mut row = vec![0; grid.width as usize * 4];
            for y in 0..grid.height as usize {
                check(cancelled)?;
                for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                    let i = y * grid.width as usize + x;
                    if !used[i] {
                        pixel.fill(0);
                        continue;
                    }
                    if water {
                        // Keep constant RGB even at zero coverage for linear
                        // filtering across a shore without dark fringes.
                        pixel.copy_from_slice(&lake);
                        pixel[3] = plane[i];
                    } else {
                        pixel.copy_from_slice(&plane[4 * i..4 * i + 4]);
                    }
                    opaque &= pixel[3] == 255;
                    visible |= pixel[3] != 0;
                }
                stream.write_all(&row).map_err(|e| e.to_string())?;
            }
            stream.finish().map_err(|e| e.to_string())?;
            writer.finish().map_err(|e| e.to_string())?;
        }
        if !visible {
            return Err(if water {
                "No water covers a valid terrain face."
            } else {
                "No land texture covers a valid terrain face."
            }
            .into());
        }
        let end = start + cap - destination.len();
        self.data.truncate(end);
        let view = self.view(start, json!({}))?;
        self.data.resize(end.next_multiple_of(4), 0);
        let name = if water { "Water" } else { "Land" };
        let image = push(
            &mut self.doc["images"],
            json!({"name":name,"mimeType":"image/png","bufferView":view}),
        )?;
        push(
            &mut self.doc["textures"],
            json!({"name":name,"source":image,"sampler":0}),
        )?;
        Ok(opaque)
    }

    fn image(&mut self, name: &str, opaque: bool) -> Result<(), String> {
        let index = self.doc["images"].as_array().ok_or("No GLB images")?.len() - 1;
        let material = self.material(name, json!({"baseColorTexture":{"index":index}}), opaque)?;
        if index == 0 {
            self.doc["nodes"][0]["name"] = json!(name);
            self.doc["meshes"][0]["name"] = json!(name);
            self.doc["meshes"][0]["primitives"][0]["material"] = json!(material);
        } else {
            // Reuse the complete clip, including dry ground. A replacement
            // mask can change either shore without changing a single vertex.
            // The removable display offset is not a measured lake level.
            let mut mesh = self.doc["meshes"][0].clone();
            mesh["name"] = json!(name);
            mesh["primitives"][0]["material"] = json!(material);
            self.node(name, mesh, 0.5)?;
        }
        Ok(())
    }

    fn node(&mut self, name: &str, mesh: Value, offset: f64) -> Result<(), String> {
        let mesh = push(&mut self.doc["meshes"], mesh)?;
        let node = push(
            &mut self.doc["nodes"],
            json!({"name":name,"mesh":mesh,"translation":[0,offset,0]}),
        )?;
        push(&mut self.doc["scenes"][0]["nodes"], json!(node))?;
        Ok(())
    }

    fn route(
        &mut self,
        ribbon: &ribbons::Ribbon,
        number: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let name = format!("Route {number}");
        let material = self.material(
            &name,
            json!({"baseColorFactor":ribbon.color}),
            ribbon.color[3] == 1.,
        )?;
        let start = self.data.len();
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for (index, point) in ribbon.points.iter().enumerate() {
            if index.is_multiple_of(1024) {
                check(cancelled)?;
            }
            for k in 0..3 {
                min[k] = min[k].min(point[k]);
                max[k] = max[k].max(point[k]);
            }
            for v in point {
                self.data.extend_from_slice(&v.to_le_bytes());
            }
        }
        let vertices = self.view(start, json!({"byteStride":24,"target":34962}))?;
        let count = ribbon.points.len();
        let start = self.data.len();
        for indices in ribbon.indices.chunks(4096) {
            check(cancelled)?;
            for index in indices {
                self.data.extend_from_slice(&index.to_le_bytes());
            }
        }
        let indices = self.view(start, json!({"target":34963}))?;
        let a = &mut self.doc["accessors"];
        let p = push(
            a,
            json!({"bufferView":vertices,"componentType":5126,"type":"VEC3","count":count,"min":min,"max":max}),
        )?;
        let n = push(
            a,
            json!({"bufferView":vertices,"byteOffset":12,"componentType":5126,"type":"VEC3","count":count}),
        )?;
        let i = push(
            a,
            json!({"bufferView":indices,"componentType":5125,"type":"SCALAR","count":ribbon.indices.len()}),
        )?;
        let mesh = json!({"name":name,"primitives":[{"attributes":{"POSITION":p,"NORMAL":n},"indices":i,"material":material}]});
        self.node(&name, mesh, 1.)
    }
}
