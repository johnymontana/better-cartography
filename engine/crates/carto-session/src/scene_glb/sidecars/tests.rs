use super::*;
use crate::{scene_glb::geometry, terrain::test_support::terrain_session};
use carto_core::{
    Bbox, Color, LayerId,
    feature_override::SourcePath,
    scene_feature::SceneHeight,
    scene_mesh::features::FeatureOverlay,
    scene_profile::{
        ProfileSettings, PublishQuality, PublishTarget, PublishUnits, TransferMode, TransferRule,
    },
};
use serde_json::Value;
use std::io::Cursor;
use uuid::Uuid;

fn model() -> (SceneSurface, Vec<u8>, GlbMetrics, GlbComponents) {
    let (_dir, mut session, layer) = terrain_session();
    let created = session
        .create_terrain_scene(&layer, "Private source", None, None, session.revision())
        .unwrap();
    session
        .set_scene_appearance(
            &created.scene_id,
            "alpine",
            true,
            None,
            false,
            session.revision(),
        )
        .unwrap();
    let mut s = session
        .inspect_scene_surface(&created.scene_id, None, session.revision())
        .unwrap();
    // 7×4 asymmetric cutout. Column 3 is a void splitting the ground in two.
    s.width = 7;
    s.height = 4;
    s.heights_m = (0..28)
        .map(|i| {
            let (x, y) = (i % 7, i / 7);
            (x != 3).then_some(90. + (x + 2 * y) as f32 + if x == 5 && y == 1 { -20. } else { 0. })
        })
        .collect();
    let tex = s.textures.as_mut().unwrap();
    tex.land_albedo_rgba = (0..28)
        .flat_map(|i| [i, 50, 200, if i == 1 { 0 } else { 255 }])
        .collect();
    tex.water_fingerprint = Some("private shore".into());
    tex.water_mask = (1..=28).collect();
    let (e, n, d) = (s.easting_m, s.northing_m, s.resolution_m);
    let line = vec![[e - 3. * d, n - 1.5 * d], [e + 12. * d, n - 1.5 * d]];
    s.features.push(FeatureOverlay {
        dash_pt: None,
        feature_id: Uuid::from_u128(7),
        path: SourcePath::LineString(line),
        height: SceneHeight::Ground,
        color: Color::rgba(200, 20, 10, 255),
    });
    let settings = ProfileSettings {
        version: 1,
        target: PublishTarget::Model,
        units: PublishUnits::Metres,
        size: None,
        view_id: None,
        clip: Bbox::new(e, n - 3. * d, e + 6. * d, n),
        height_factor: 2.,
        pivot_m: 91.,
        quality: PublishQuality::Final,
        byte_limit: 1 << 20,
        triangle_limit: 4000,
        layers: vec![TransferRule {
            layer_id: LayerId(Uuid::from_u128(2)),
            mode: TransferMode::Preserve,
            required: true,
        }],
    };
    let (glb, geometry, parts) =
        geometry::encode_textured(&s, &settings, GlbMaterial::Relightable, || false).unwrap();
    (s, glb, geometry, parts)
}

fn file<'a>(files: &'a Files, name: &str) -> &'a [u8] {
    &files.iter().find(|f| f.0 == name).unwrap().1
}

fn pixels(bytes: &[u8], srgb: bool) -> Vec<u8> {
    let mut png = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    assert_eq!(png.info().srgb.is_some(), srgb);
    let mut output = vec![0; png.output_buffer_size().unwrap()];
    let frame = png.next_frame(&mut output).unwrap();
    assert_eq!((frame.width, frame.height), (7, 4));
    output
}

#[test]
fn registered_planes_recover_native_centres_heights_and_normal_axes() {
    let (s, glb, geometry, parts) = model();
    let control = TerrainReadControl::new(256 << 20).unwrap();
    let options = KitOptions {
        geographic: true,
        height: true,
        normals: true,
        occlusion: true,
        ..Default::default()
    };
    let files = encode(&s, &glb, &geometry, &parts, options, &control).unwrap();
    let tint = file(&files, "tint.png");
    let boundary = 20 + u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&glb[20..boundary]).unwrap();
    let view = |i: usize| {
        let v = &doc["bufferViews"][doc["images"][i]["bufferView"].as_u64().unwrap() as usize];
        let start = boundary + 8 + v["byteOffset"].as_u64().unwrap() as usize;
        &glb[start..][..v["byteLength"].as_u64().unwrap() as usize]
    };
    assert_eq!(tint, view(0));
    let land = pixels(tint, true);
    let water = pixels(file(&files, "water.png"), false);
    let alpha: Vec<_> = pixels(view(1), true)
        .chunks_exact(4)
        .map(|p| p[3])
        .collect();
    assert_eq!(water, alpha);
    let valid = pixels(file(&files, "validity.png"), false);
    let normals = pixels(file(&files, "normals.png"), false);
    let visibility = pixels(file(&files, "occlusion.png"), false);
    assert_eq!((land[7], valid[1]), (0, 255), "hidden ground remains valid");
    assert_eq!(visibility[8], 255, "no occlusion on a tilted plane");
    assert!(visibility[12] < 128, "a valley is locally occluded");
    let length = 120_f64.sqrt();
    for (i, c) in [-2., 10., -4.].into_iter().enumerate() {
        assert_eq!(
            normals[8 * 4 + i],
            ((1. + c / length) * 127.5).round() as u8
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("moved.tif");
    std::fs::write(&path, file(&files, "height.tif")).unwrap();
    let dataset = gdal::Dataset::open(&path).unwrap();
    assert_eq!(dataset.raster_size(), (7, 4));
    assert_eq!(dataset.spatial_ref().unwrap().auth_code().unwrap(), 2056);
    let [west, dx, rx, north, ry, dy] = dataset.geo_transform().unwrap();
    assert_eq!([dx, rx, ry, dy], [10., 0., 0., -10.]);
    let band = dataset.rasterband(1).unwrap();
    assert!(band.no_data_value().unwrap().is_nan());
    let values = band.read_band_as::<f32>().unwrap();
    for (i, &h) in values.data().iter().enumerate() {
        assert_eq!(
            west + (0.5 + (i % 7) as f64) * dx,
            s.easting_m + (i % 7) as f64 * 10.
        );
        assert_eq!(
            north + (0.5 + (i / 7) as f64) * dy,
            s.northing_m - (i / 7) as f64 * 10.
        );
        if i % 7 == 3 {
            assert!(h.is_nan());
            assert_eq!(
                [valid[i], water[i], visibility[i], normals[4 * i + 3]],
                [0; 4]
            );
        } else {
            assert_eq!(valid[i], 255);
            assert_eq!(
                Some(h),
                s.heights_m[i],
                "2× model must not scale raw samples"
            );
        }
    }
}

#[test]
fn local_routes_split_at_gaps_and_only_generated_captions_are_opted_in() {
    let (s, glb, geometry, parts) = model();
    let control = TerrainReadControl::new(256 << 20).unwrap();
    let run = |options| encode(&s, &glb, &geometry, &parts, options, &control);
    let files = run(KitOptions::default()).unwrap();
    assert_eq!(
        files.iter().map(|f| f.0).collect::<Vec<_>>(),
        ["tint.png", "validity.png", "water.png", "routes.json"]
    );
    let routes = file(&files, "routes.json");
    let doc: Value = serde_json::from_slice(routes).unwrap();
    let lines: Vec<Vec<[f64; 3]>> =
        serde_json::from_value(doc["routes"][0]["lines"].clone()).unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].first().unwrap()[0], -30.);
    assert_eq!(lines[1].last().unwrap()[0], 30.);
    assert!(lines[0].iter().all(|p| p[0] <= -10.));
    assert!(lines[1].iter().all(|p| p[0] >= 10.));
    for &[x, y, z] in &lines[0] {
        assert_eq!(z, 0.);
        assert!((y - 2. * (93. + x / 10. + 3. - 91.)).abs() < 1e-6);
    }
    let kit = run(KitOptions {
        annotations: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(file(&kit, "routes.json"), routes);
    let annotation = file(&kit, "annotations.json");
    let doc: Value = serde_json::from_slice(annotation).unwrap();
    assert_eq!(doc["annotations"][0]["text"], "Route 1");
    let point: [f64; 3] =
        serde_json::from_value(doc["annotations"][0]["position"].clone()).unwrap();
    assert!((-30.0..=-10.0).contains(&point[0]));
    for json in [routes, annotation] {
        let text = std::str::from_utf8(json).unwrap();
        for private in [
            "Private",
            "EPSG",
            "26000",
            &s.features[0].feature_id.to_string(),
        ] {
            assert!(!text.contains(private));
        }
    }
    assert!(
        run(KitOptions {
            height: true,
            ..Default::default()
        })
        .is_err()
    );
    assert!(
        encode(
            &s,
            &glb[..24],
            &geometry,
            &parts,
            KitOptions::default(),
            &control
        )
        .is_err()
    );
    control.cancel();
    assert!(run(KitOptions::default()).is_err());
}
