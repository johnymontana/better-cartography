use super::*;
use std::{cell::Cell, io::Cursor};

fn ridge() -> SurfaceGrid<'static> {
    // The missing second sample also disconnects the far north-west peak.
    // Neither may contribute geometry, texture or bounds.
    SurfaceGrid {
        width: 4,
        height: 3,
        west_m: 500_000.,
        north_m: 4_800_000.,
        step_m: 2.5,
        elevations_m: &[
            Some(9000.),
            None,
            Some(101.),
            Some(102.),
            Some(105.),
            Some(106.),
            Some(107.),
            Some(108.),
            Some(112.),
            Some(113.),
            Some(114.),
            Some(115.),
        ],
        rgba: &[99; 48],
        baked: true,
    }
}

fn word(bytes: &[u8], offset: usize) -> usize {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize
}

#[test]
fn glb_preserves_scale_winding_texel_centres_and_gaps() {
    let grid = ridge();
    let albedo: Vec<_> = (0..12_u8).flat_map(|i| [10 * i, 240 - i, i, 255]).collect();
    let model = geometry(grid, &albedo, 8, &|| false).unwrap();
    assert_eq!(model.origin, [500_003.75, 4_799_997.5, 0.]);
    assert_eq!((model.vertices, model.triangles), (10, 8));
    assert_eq!(model.max_error_m, 0.);

    // Follow the chunk and buffer view offsets from the encoded file.
    let bytes = &model.bytes;
    assert_eq!(&bytes[..4], b"glTF");
    assert_eq!(word(bytes, 4), 2);
    assert_eq!(word(bytes, 8), bytes.len());
    assert_eq!(&bytes[16..20], b"JSON");
    let boundary = 20 + word(bytes, 12);
    assert_eq!(boundary % 4, 0);
    let doc: serde_json::Value = serde_json::from_slice(&bytes[20..boundary]).unwrap();
    assert_eq!(&bytes[boundary + 4..boundary + 8], b"BIN\0");
    let bin = &bytes[boundary + 8..];
    assert_eq!(bin.len(), word(bytes, boundary));
    assert_eq!(bin.len() % 4, 0);
    assert_eq!(doc["buffers"][0]["byteLength"], bin.len());
    let view = |index: usize| {
        let v = &doc["bufferViews"][index];
        let start = v["byteOffset"].as_u64().unwrap_or(0) as usize;
        let len = v["byteLength"].as_u64().unwrap() as usize;
        assert_eq!(start % 4, 0);
        &bin[start..start + len]
    };
    let mesh = &doc["meshes"][0]["primitives"][0];
    assert_eq!(mesh["attributes"]["POSITION"], 0);
    assert_eq!(mesh["attributes"]["TEXCOORD_0"], 1);
    assert_eq!(mesh["indices"], 2);
    let access = &doc["accessors"];
    for (i, kind) in ["VEC3", "VEC2"].into_iter().enumerate() {
        assert_eq!(access[i]["bufferView"], 0);
        assert_eq!(access[i]["componentType"], 5126);
        assert_eq!(access[i]["type"], kind);
        assert_eq!(access[i]["count"], 10);
    }
    assert_eq!(access[1]["byteOffset"], 12);
    assert_eq!(doc["bufferViews"][0]["byteStride"], 20);
    assert_eq!(access[0]["min"], json!([-3.75, 101., -2.5]));
    assert_eq!(access[0]["max"], json!([3.75, 115., 2.5]));
    let vertices = view(0);
    assert_eq!(vertices.len(), 10 * 20);
    let mut samples = Vec::new();
    for point in vertices.chunks_exact(20) {
        let [east, height, south, u, v] = [0, 4, 8, 12, 16]
            .map(|off| f32::from_le_bytes(point[off..off + 4].try_into().unwrap()));
        let col = (east / 2.5 + 1.5).round();
        let row = (south / 2.5 + 1.).round();
        assert_eq!(east, col * 2.5 - 3.75);
        assert_eq!(south, row * 2.5 - 2.5);
        let sample = (4. * row + col) as usize;
        assert_eq!(Some(height), grid.elevations_m[sample]);
        assert_eq!(u, (col + 0.5) / 4.);
        assert_eq!(v, (row + 0.5) / 3.);
        samples.push(sample);
    }
    assert_eq!(access[2]["bufferView"], 1);
    assert_eq!(access[2]["componentType"], 5125);
    assert_eq!(access[2]["count"], 24);
    let indices = view(1);
    assert_eq!(indices.len(), 24 * 4);
    let faces: Vec<_> = indices
        .chunks_exact(4)
        .map(|i| samples[word(i, 0)])
        .collect();
    // +Y up with +Z south. NW → SE → NE and NW → SW → SE both face up.
    assert_eq!(
        faces,
        [
            2, 7, 3, 2, 6, 7, 4, 9, 5, 4, 8, 9, 5, 10, 6, 5, 9, 10, 6, 11, 7, 6, 10, 11
        ]
    );

    assert_eq!(doc["images"][0]["bufferView"], 2);
    assert_eq!(doc["images"][0]["mimeType"], "image/png");
    let mut reader = png::Decoder::new(Cursor::new(view(2))).read_info().unwrap();
    let mut pixels = [0; 48];
    let frame = reader.next_frame(&mut pixels).unwrap();
    assert_eq!((frame.width, frame.height), (4, 3));
    assert_eq!(frame.color_type, png::ColorType::Rgba);
    assert_eq!(&pixels[..8], &[0; 8]);
    assert_eq!(&pixels[8..], &albedo[8..]);
}

#[test]
fn probe_refuses_invalid_inputs_limits_and_stop() {
    let grid = ridge();
    let camera = grid.fit_camera(300, 200, 45.).unwrap();
    assert!(geometry(grid, &grid.rgba[4..], 8, &|| false).is_err());
    assert!(geometry(grid, grid.rgba, 7, &|| false).is_err());
    let empty = SurfaceGrid {
        elevations_m: &[None; 12],
        ..grid
    };
    assert!(geometry(empty, grid.rgba, 8, &|| false).is_err());
    assert!(pair(grid, grid.rgba, camera, 8, 1, || false, |_| true).is_err());

    // Cancel before capture, during mesh generation, then during proof
    // projection. No operation returns a partial pair on any of these paths.
    for stop_at in [1, 3, 5] {
        let calls = Cell::new(0);
        let result = pair(
            grid,
            grid.rgba,
            camera,
            8,
            1 << 24,
            || {
                calls.set(calls.get() + 1);
                calls.get() >= stop_at
            },
            |_| true,
        );
        assert!(result.is_err());
        assert!(calls.get() >= stop_at);
    }
}
