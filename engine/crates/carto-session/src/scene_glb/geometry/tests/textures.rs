use super::*;
use carto_core::{
    Color, feature_override::SourcePath, scene_feature::SceneHeight,
    scene_mesh::features::FeatureOverlay,
};
use materials::Layers;
use std::io::Cursor;

struct File<'a> {
    doc: Value,
    bin: &'a [u8],
}

impl<'a> File<'a> {
    fn parse(bytes: &'a [u8]) -> Self {
        assert_eq!(word(bytes, 8), bytes.len());
        let boundary = 20 + word(bytes, 12);
        let doc: Value = serde_json::from_slice(&bytes[20..boundary]).unwrap();
        let bin = &bytes[boundary + 8..];
        assert_eq!(word(bytes, boundary), bin.len());
        assert_eq!(doc["buffers"][0]["byteLength"], bin.len());
        assert_eq!(bin.len() % 4, 0);
        for key in ["uri", "extras", "cameras", "pivot", "origin", "feature_id"] {
            assert!(!doc.to_string().contains(key));
        }
        Self { doc, bin }
    }

    fn view(&self, i: usize) -> &[u8] {
        let view = &self.doc["bufferViews"][i];
        let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
        assert_eq!(offset % 4, 0);
        &self.bin[offset..][..view["byteLength"].as_u64().unwrap() as usize]
    }

    fn png(&self, material: usize, w: u32, h: u32) -> Vec<u8> {
        let texture =
            self.doc["materials"][material]["pbrMetallicRoughness"]["baseColorTexture"]["index"]
                .as_u64()
                .unwrap() as usize;
        let image = self.doc["textures"][texture]["source"].as_u64().unwrap() as usize;
        let image = &self.doc["images"][image];
        assert_eq!(image["mimeType"], "image/png");
        let bytes = self.view(image["bufferView"].as_u64().unwrap() as usize);
        let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
        assert!(reader.info().srgb.is_some());
        let mut rgba = vec![0; (w * h * 4) as usize];
        let info = reader.next_frame(&mut rgba).unwrap();
        assert_eq!(
            (info.width, info.height, info.color_type),
            (w, h, png::ColorType::Rgba)
        );
        rgba
    }
}

#[test]
fn native_reference_dimensions_keep_all_samples_and_texel_centres() {
    // Synthetic asymmetric colours at the Tetons reference dimensions.
    let heights = vec![Some(2_000.); 768 * 512];
    let grid = Grid {
        width: 768,
        height: 512,
        west: 500_000.,
        north: 4_830_000.,
        step: 30.,
        heights: &heights,
    };
    let pixels: Vec<_> = (0..heights.len())
        .flat_map(|i| [(i % 768) as u8, (i / 768) as u8, (i >> 8) as u8, 255])
        .collect();
    let mut settings = profile(&grid);
    settings.byte_limit = 128 << 20;
    settings.triangle_limit = 783_874;
    let (bytes, metrics, parts) = Layers {
        material: GlbMaterial::Relightable,
        land: &pixels,
        water: None,
        routes: &[],
    }
    .encode(&grid, &settings, &|| false)
    .unwrap();
    assert_eq!((metrics.vertices, metrics.triangles), (393_216, 783_874));
    assert_eq!(parts.texture_bytes, 393_216 * 4);
    let file = File::parse(&bytes);
    assert_eq!(file.view(0).len(), 393_216 * 32);
    assert_eq!(file.view(1).len(), 783_874 * 12);
    assert_eq!(file.png(0, 768, 512), pixels);
    for (i, vertex) in file.view(0).chunks_exact(32).enumerate() {
        let [u, v] = [24, 28].map(|o| f32::from_bits(word(vertex, o) as u32));
        assert_eq!(u, ((i % 768) as f32 + 0.5) / 768.);
        assert_eq!(v, ((i / 768) as f32 + 0.5) / 512.);
    }
}

#[test]
fn water_replacement_changes_one_registered_texture_and_no_terrain_bytes() {
    let grid = Grid {
        width: 4,
        height: 3,
        west: 500_005.,
        north: 4_839_130.,
        step: 30.,
        heights: &[
            Some(999.),
            None,
            Some(2.),
            Some(3.),
            Some(4.),
            Some(5.),
            Some(6.),
            Some(7.),
            Some(8.),
            Some(9.),
            Some(10.),
            Some(11.),
        ],
    };
    let settings = profile(&grid);
    let (base, geometry) = grid.write(&settings, &|| false).unwrap();
    let land: Vec<u8> = (0..12).flat_map(|i| [12 + i, 140 - i, 210, 255]).collect();
    let mut coverage = [255, 255, 0, 0, 0, 0, 128, 255, 0, 0, 0, 0];
    let run = |mask: &[u8]| {
        Layers {
            material: GlbMaterial::Relightable,
            land: &land,
            water: Some(mask),
            routes: &[],
        }
        .encode(&grid, &settings, &|| false)
        .unwrap()
    };
    let (before, metrics, parts) = run(&coverage);
    let file = File::parse(&before);
    assert_eq!(geometry, metrics);
    assert_eq!(parts.texture_bytes, 12 * 8);
    assert_eq!(parts.water_vertices, metrics.vertices);
    assert_eq!(parts.water_triangles, metrics.triangles);
    assert_eq!(parts.routes, 0);
    assert!(file.doc.get("extensionsUsed").is_none());
    assert_eq!(file.doc["nodes"][0]["name"], "Land");
    assert_eq!(file.doc["nodes"][1]["name"], "Water");
    assert_eq!(file.doc["nodes"][1]["translation"], json!([0, 0.5, 0]));
    assert_eq!(file.doc["samplers"][0]["wrapS"], 33071);
    assert_eq!(file.doc["samplers"][0]["wrapT"], 33071);
    assert_eq!(file.doc["materials"][1]["alphaMode"], "BLEND");
    assert_eq!(file.doc["accessors"].as_array().unwrap().len(), 4);
    for group in 0..2 {
        let mesh = &file.doc["meshes"][group]["primitives"][0];
        assert_eq!(mesh["material"], group);
        assert_eq!(mesh["indices"], 3);
        assert_eq!(mesh["attributes"]["TEXCOORD_0"], 2);
    }
    let mut expected = land.clone();
    expected[..8].fill(0);
    assert_eq!(file.png(0, 4, 3), expected);
    let water = file.png(1, 4, 3);
    assert_eq!(&water[..8], &[0; 8]);
    for (i, p) in water.chunks_exact(4).enumerate().skip(2) {
        assert_eq!(p, [52, 132, 174, coverage[i]]);
    }
    coverage[5] = 233;
    let (after, next, _) = run(&coverage);
    let updated = File::parse(&after);
    assert_eq!(next, metrics);
    for view in 0..2 {
        assert_eq!(file.view(view), File::parse(&base).view(view));
        assert_eq!(file.view(view), updated.view(view));
    }
    assert_eq!(file.view(2), updated.view(2));
    assert_eq!(file.doc["nodes"], updated.doc["nodes"]);
    let changed: Vec<_> = water
        .iter()
        .zip(updated.png(1, 4, 3))
        .enumerate()
        .filter_map(|(i, (&a, b))| (a != b).then_some(i))
        .collect();
    assert_eq!(changed, [5 * 4 + 3]);
}

#[test]
fn baked_exposes_optional_unlit_and_a_complete_pbr_fallback() {
    let grid = square();
    let shaded = [
        12, 18, 30, 255, 31, 55, 50, 255, 70, 69, 60, 255, 170, 151, 50, 255,
    ];
    let layers = Layers {
        material: GlbMaterial::Baked,
        land: &shaded,
        water: None,
        routes: &[],
    };
    let (bytes, _, parts) = layers.encode(&grid, &profile(&grid), &|| false).unwrap();
    let file = File::parse(&bytes);
    assert_eq!(file.doc["extensionsUsed"], json!(["KHR_materials_unlit"]));
    assert!(file.doc.get("extensionsRequired").is_none());
    assert_eq!(
        file.doc["materials"][0]["extensions"]["KHR_materials_unlit"],
        json!({})
    );
    assert_eq!(
        file.doc["materials"][0]["pbrMetallicRoughness"]["metallicFactor"],
        0
    );
    assert_eq!(file.png(0, 2, 2), shaded);
    assert_eq!(file.doc["images"].as_array().unwrap().len(), 1);
    assert_eq!(parts.water_triangles, 0);
    assert_eq!(parts.texture_bytes, 16);
}

fn route(path: SourcePath) -> FeatureOverlay {
    FeatureOverlay {
        dash_pt: None,
        feature_id: Uuid::from_u128(998),
        path,
        height: SceneHeight::Ground,
        color: Color::rgba(128, 64, 255, 190),
    }
}

#[test]
fn route_ribbon_follows_the_planes_and_stops_at_voids_and_clip_edges() {
    let heights: Vec<_> = (0..28)
        .map(|i| {
            let (x, y) = (i % 7, i / 7);
            (x != 3).then_some(200. + 2. * x as f32 - y as f32 + if x == 5 { 20. } else { 0. })
        })
        .collect();
    let grid = Grid {
        width: 7,
        height: 4,
        west: 1000.,
        north: 2000.,
        step: 5.,
        heights: &heights,
    };
    let mut settings = profile(&grid);
    settings.pivot_m = 200.;
    settings.height_factor = 2.;
    let routes = [route(SourcePath::MultiLineString(vec![
        vec![[990., 1992.5], [1040., 1992.5]],
        vec![[1003., 2005.], [1003., 1995.], [1006., 1992.]],
    ]))];
    let layers = Layers {
        material: GlbMaterial::Relightable,
        land: &[255; 28 * 4],
        water: None,
        routes: &routes,
    };
    let (bytes, metrics, parts) = layers.encode(&grid, &settings, &|| false).unwrap();
    let file = File::parse(&bytes);
    assert_eq!(parts.routes, 1);
    assert!(parts.route_triangles > 4);
    assert_eq!(file.doc["nodes"][1]["name"], "Route 1");
    assert_eq!(file.doc["nodes"][1]["translation"][1].as_f64(), Some(1.));
    assert!(
        !file
            .doc
            .to_string()
            .contains(&routes[0].feature_id.to_string())
    );
    let red = file.doc["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"][0]
        .as_f64()
        .unwrap();
    assert!((red - 0.2158605).abs() < 1e-6);
    let points = file.view(3);
    let faces = file.view(4);
    assert_eq!(points.len(), parts.route_vertices as usize * 24);
    assert_eq!(faces.len(), parts.route_triangles as usize * 12);
    let mut west = false;
    let mut east = false;
    for triangle in faces.chunks_exact(12) {
        let points = [0, 4, 8].map(|offset| {
            let v = &points[word(triangle, offset) * 24..];
            let [x, y, z, nx, ny, nz] =
                [0, 4, 8, 12, 16, 20].map(|o| f64::from(f32::from_bits(word(v, o) as u32)));
            assert!(ny > 0. && (nx.hypot(ny).hypot(nz) - 1.).abs() < 1e-6);
            let col = x / 5. + 3.;
            let row = z / 5. + 1.5;
            assert!((0.0..=6.).contains(&col) && (0.0..=3.).contains(&row));
            west |= col == 0.;
            east |= col == 6.;
            let expected = 200. + 2. * col - row + 20. * (1. - (col - 5.).abs()).max(0.);
            assert!((metrics.origin_m[2] + y / 2. - expected).abs() < 0.0001);
            [col, row]
        });
        assert!(points.iter().all(|p| p[0] <= 2.) || points.iter().all(|p| p[0] >= 4.));
        let [a, b, c] = points;
        assert!((b[1] - a[1]) * (c[0] - a[0]) > (c[1] - a[1]) * (b[0] - a[0]));
    }
    assert!(west && east);
    settings.triangle_limit = metrics.triangles + parts.route_triangles - 1;
    assert!(
        layers
            .encode(&grid, &settings, &|| false)
            .unwrap_err()
            .contains("Route 1:")
    );
}

#[test]
fn cancel_missing_texture_budget_and_unsupported_routes_do_not_publish() {
    let grid = square();
    let mut settings = profile(&grid);
    let mut layers = Layers {
        material: GlbMaterial::Relightable,
        land: &[255; 16],
        water: Some(&[0, 255, 0, 0]),
        routes: &[],
    };
    let calls = Cell::new(0);
    let run = |at| {
        calls.set(0);
        layers.encode(&grid, &settings, &|| {
            calls.set(calls.get() + 1);
            calls.get() >= at
        })
    };
    let bytes = run(usize::MAX).unwrap().0;
    for stop in 1..=calls.get() {
        assert!(run(stop).unwrap_err().contains("cancelled"));
    }
    settings.byte_limit = bytes.len() as u64 - 1;
    assert!(layers.encode(&grid, &settings, &|| false).is_err());
    settings.byte_limit += 1;
    settings.triangle_limit = 3;
    assert!(layers.encode(&grid, &settings, &|| false).is_err());
    settings.triangle_limit = 500;
    for coverage in [&[0u8; 4][..], &[255; 3]] {
        layers.water = Some(coverage);
        assert!(layers.encode(&grid, &settings, &|| false).is_err());
    }
    layers.water = None;
    layers.land = &[255; 12];
    assert!(layers.encode(&grid, &settings, &|| false).is_err());
    layers.land = &[255; 16];
    for path in [
        SourcePath::Point([50., 500.]),
        SourcePath::LineString(vec![[0., 1.], [5., 2.]]),
        SourcePath::LineString(vec![[50., 500.], [f64::NAN, 2.]]),
    ] {
        let routes = [route(path)];
        let rejected = Layers {
            routes: &routes,
            ..layers
        };
        assert!(
            rejected
                .encode(&grid, &settings, &|| false)
                .unwrap_err()
                .starts_with("Route 1:")
        );
    }
}
