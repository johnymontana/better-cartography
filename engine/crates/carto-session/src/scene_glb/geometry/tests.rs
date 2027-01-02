use super::*;
use carto_core::{
    Bbox, LayerId,
    scene_profile::{PublishQuality, TransferMode, TransferRule},
    scene_view::SceneViewId,
};
use std::cell::Cell;
use uuid::Uuid;

mod textures;

fn profile(g: &Grid<'_>) -> ProfileSettings {
    ProfileSettings {
        version: 1,
        target: PublishTarget::Model,
        units: PublishUnits::Metres,
        size: None,
        view_id: None,
        clip: Bbox::new(
            g.west,
            g.north - g.step * f64::from(g.height - 1),
            g.west + g.step * f64::from(g.width - 1),
            g.north,
        ),
        height_factor: 1.,
        pivot_m: 773.15,
        quality: PublishQuality::Final,
        byte_limit: 1 << 20,
        triangle_limit: 10_000,
        layers: vec![TransferRule {
            layer_id: LayerId(Uuid::from_u128(7)),
            mode: TransferMode::Preserve,
            required: true,
        }],
    }
}

fn word(bytes: &[u8], start: usize) -> usize {
    u32::from_le_bytes(bytes[start..start + 4].try_into().unwrap()) as usize
}

// Decode the distributed chunks, independent of the writer's internal state.
fn decode(bytes: &[u8]) -> (Vec<[f64; 8]>, Vec<usize>) {
    assert_eq!(&bytes[..4], b"glTF");
    assert_eq!(word(bytes, 4), 2);
    assert_eq!(word(bytes, 8), bytes.len());
    let boundary = 20 + word(bytes, 12);
    assert_eq!(boundary % 4, 0);
    assert_eq!(&bytes[16..20], b"JSON");
    let doc: serde_json::Value = serde_json::from_slice(&bytes[20..boundary]).unwrap();
    for key in [
        "extras",
        "uri",
        "images",
        "cameras",
        "extensions",
        "pivot",
        "origin",
    ] {
        assert!(!doc.to_string().contains(key));
    }
    assert_eq!(doc["nodes"][0], json!({"mesh":0,"name":"Terrain"}));
    let primitive = &doc["meshes"][0]["primitives"][0];
    assert_eq!(
        primitive["attributes"],
        json!({"POSITION":0,"NORMAL":1,"TEXCOORD_0":2})
    );
    assert_eq!(primitive["indices"], 3);
    let bin = &bytes[boundary + 8..];
    assert_eq!(&bytes[boundary + 4..boundary + 8], b"BIN\0");
    assert_eq!(word(bytes, boundary), bin.len());
    assert_eq!(doc["buffers"][0]["byteLength"], bin.len());
    let views = &doc["bufferViews"];
    let offset = views[1]["byteOffset"].as_u64().unwrap() as usize;
    assert_eq!(views[0]["byteLength"], offset);
    assert_eq!(views[0]["byteStride"], 32);
    assert_eq!(views[1]["byteLength"], bin.len() - offset);
    let points = bin[..offset]
        .chunks_exact(32)
        .map(|p| std::array::from_fn(|i| f64::from(f32::from_bits(word(p, 4 * i) as u32))))
        .collect::<Vec<[f64; 8]>>();
    let faces = bin[offset..]
        .chunks_exact(4)
        .map(|v| word(v, 0))
        .collect::<Vec<_>>();
    let accessors = &doc["accessors"];
    for (i, kind) in ["VEC3", "VEC3", "VEC2"].into_iter().enumerate() {
        let a = &accessors[i];
        assert_eq!(a["bufferView"], 0);
        assert_eq!(a["byteOffset"].as_u64().unwrap_or(0), 12 * i as u64);
        assert_eq!(a["componentType"], 5126);
        assert_eq!(a["count"], points.len());
        assert_eq!(a["type"], kind);
    }
    assert_eq!(accessors[3]["type"], "SCALAR");
    assert_eq!(accessors[3]["bufferView"], 1);
    assert_eq!(accessors[3]["componentType"], 5125);
    assert_eq!(accessors[3]["count"], faces.len());
    for k in 0..3 {
        let min = points.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min);
        let max = points
            .iter()
            .map(|p| p[k])
            .fold(f64::NEG_INFINITY, f64::max);
        assert_eq!(accessors[0]["min"][k].as_f64().unwrap() as f32, min as f32);
        assert_eq!(accessors[0]["max"][k].as_f64().unwrap() as f32, max as f32);
    }
    for p in &points {
        assert!(p.iter().all(|v| v.is_finite()));
        assert!(p[4] > 0.);
        assert!((p[3].hypot(p[4]).hypot(p[5]) - 1.).abs() < 1e-6);
    }
    for face in faces.chunks_exact(3) {
        let [a, b, c] = [face[0], face[1], face[2]].map(|i| points[i]);
        assert!((b[2] - a[2]) * (c[0] - a[0]) > (b[0] - a[0]) * (c[2] - a[2]));
    }
    (points, faces)
}

#[test]
fn asymmetric_40_km_ramp_round_trips_at_native_and_illustrated_height() {
    // Deliberately non-binary grid spacing, asymmetric slope and large
    // fractional origin. Only camera-independent model settings may matter.
    let heights: Vec<_> = (0..14 * 9)
        .map(|i| Some(700.25 + 7.25 * (i % 14) as f32 - 13.75 * (i / 14) as f32))
        .collect();
    let grid = Grid {
        width: 14,
        height: 9,
        west: 2_600_105.37,
        north: 1_200_580.92,
        step: 40_000. / 13.,
        heights: &heights,
    };
    for factor in [1., 2.] {
        let mut settings = profile(&grid);
        settings.height_factor = factor;
        let (bytes, metrics) = grid.write(&settings, &|| false).unwrap();
        settings.view_id = Some(SceneViewId(Uuid::from_u128(789)));
        assert_eq!(grid.write(&settings, &|| false).unwrap().0, bytes);
        let (points, faces) = decode(&bytes);
        assert_eq!(points.len(), 126);
        assert_eq!(faces.len(), 3 * 208);
        assert_eq!(metrics.vertices, 126);
        assert_eq!(metrics.triangles, 208);
        assert_eq!(metrics.decoded_bytes, 32 * 126 + 12 * 208);
        assert_eq!(metrics.max_simplification_error_m, 0.);
        assert_eq!(metrics.height_factor, factor);
        assert_eq!(metrics.pivot_m, 773.15);
        let [e, n, h] = metrics.origin_m;
        assert_eq!(e, grid.west + 20_000.);
        assert_eq!(n, grid.north - 4. * grid.step);
        assert_eq!(h, settings.pivot_m);
        assert_eq!(points[13][0] - points[0][0], 40_000.);
        let mut error = 0_f64;
        for (i, &[x, y, z, nx, ny, nz, u, v]) in points.iter().enumerate() {
            let col = (i % 14) as f64;
            let row = (i / 14) as f64;
            let height = 700.25 + 7.25 * col - 13.75 * row;
            let de = e + x - (grid.west + col * grid.step);
            let dn = n - z - (grid.north - row * grid.step);
            let dh = h + y / factor - height;
            error = error.max(de.hypot(dn).hypot(dh));
            assert!((y - (height - 773.15) * factor).abs() < 0.001);
            assert!((nx / ny + 7.25 * factor / grid.step).abs() < 1e-6);
            assert!((nz / ny - 13.75 * factor / grid.step).abs() < 1e-6);
            assert!((u * 14. - col - 0.5).abs() < 1e-6);
            assert!((v * 9. - row - 0.5).abs() < 1e-6);
        }
        assert!(error > 0. && error <= 0.01);
        assert!((metrics.max_coordinate_error_m - error).abs() < 1e-10);
    }
}

#[test]
fn voids_suppress_whole_cells_and_disconnected_heights_never_leave_the_grid() {
    let g = Grid {
        width: 4,
        height: 3,
        west: 500_000.,
        north: 4_800_000.,
        step: 2.5,
        heights: &[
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
    };
    let (bytes, metrics) = g.write(&profile(&g), &|| false).unwrap();
    let (points, indices) = decode(&bytes);
    assert_eq!((metrics.vertices, metrics.triangles), (10, 8));
    assert_eq!(points.len(), 10);
    let samples: Vec<_> = indices
        .iter()
        .map(|&i| {
            let p = points[i];
            let col = (p[6] * 4.).floor() as usize;
            let row = (p[7] * 3.).floor() as usize;
            row * 4 + col
        })
        .collect();
    assert_eq!(
        samples,
        [
            2, 7, 3, 2, 6, 7, 4, 9, 5, 4, 8, 9, 5, 10, 6, 5, 9, 10, 6, 11, 7, 6, 10, 11
        ]
    );
}

fn square() -> Grid<'static> {
    Grid {
        width: 2,
        height: 2,
        west: 50.,
        north: 500.,
        step: 5.,
        heights: &[Some(-10.), Some(15.), Some(20.), Some(13.)],
    }
}

#[test]
fn limits_are_checked_on_native_samples_actual_faces_and_complete_file() {
    let grid = square();
    assert!(scratch_bytes(512_000).unwrap() + 512_000 * 25 <= 128 << 20);
    assert!(scratch_bytes(512_001).is_err());
    assert!(scratch_bytes(u64::MAX).is_err());
    let mut settings = profile(&grid);
    settings.triangle_limit = 1;
    assert!(
        grid.write(&settings, &|| false)
            .unwrap_err()
            .contains("triangle limit")
    );
    settings.triangle_limit = 2;
    let (bytes, metrics) = grid.write(&settings, &|| false).unwrap();
    assert_eq!(metrics.decoded_bytes, 4 * 32 + 2 * 12);
    settings.byte_limit = bytes.len() as u64 - 1;
    assert!(
        grid.write(&settings, &|| false)
            .unwrap_err()
            .contains("byte limit")
    );
    settings.byte_limit += 1;
    assert_eq!(grid.write(&settings, &|| false).unwrap().0, bytes);
}

#[test]
fn invalid_registration_transforms_voids_and_nonfinite_vertices_are_rejected() {
    let settings = profile(&square());
    for bad in [
        Grid {
            step: 0.,
            ..square()
        },
        Grid {
            step: f64::INFINITY,
            ..square()
        },
        Grid {
            west: f64::NAN,
            ..square()
        },
        Grid {
            west: 50.01,
            ..square()
        },
        Grid {
            height: 3,
            ..square()
        },
        Grid {
            heights: &[Some(f32::NAN); 4],
            ..square()
        },
        Grid {
            heights: &[None; 4],
            ..square()
        },
    ] {
        assert!(bad.write(&settings, &|| false).is_err());
    }
    for (height_factor, pivot_m) in [
        (0., 0.),
        (f64::NAN, 0.),
        (1., f64::INFINITY),
        (1., 1e40),
        (1., 1e12),
        // 0.006 m in the inverse transform but 0.012 m in the model.
        (2., 500_000.006),
    ] {
        let bad = ProfileSettings {
            height_factor,
            pivot_m,
            ..settings.clone()
        };
        assert!(square().write(&bad, &|| false).is_err());
    }
}

#[test]
fn cancellation_cannot_return_a_partial_or_late_model() {
    let g = square();
    let calls = Cell::new(0);
    let run = |stop_at| {
        calls.set(0);
        g.write(&profile(&g), &|| {
            calls.set(calls.get() + 1);
            calls.get() >= stop_at
        })
    };
    run(usize::MAX).unwrap();
    let passes = calls.get();
    assert!(passes >= 5);
    for at in 1..=passes {
        assert!(run(at).unwrap_err().contains("cancelled"));
    }
}
