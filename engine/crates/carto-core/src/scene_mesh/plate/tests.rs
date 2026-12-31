use super::*;
use crate::scene_mesh::resolve_scene_tile;

const FILM: [u32; 2] = [7200, 10800];
const WEST: f64 = 526_000.125;
const NORTH: f64 = 4_653_000.375;

fn camera() -> SceneCamera {
    SceneCamera {
        target_e_m: WEST + 16.125,
        target_n_m: NORTH - 17.375,
        target_h_m: 0.,
        heading_deg: 0.,
        depression_deg: 90.,
        width_m: 36.,
        pivot_m: 21.,
        exaggeration: 2.,
    }
}

fn grid<'a>(z: &'a [Option<f32>], rgba: &'a [u8], width: u32) -> SurfaceGrid<'a> {
    SurfaceGrid {
        width,
        height: z.len() as u32 / width,
        step_m: 1.,
        west_m: WEST,
        north_m: NORTH,
        elevations_m: z,
        rgba,
        baked: false,
    }
}

fn item(path: SourcePath, color: Color) -> FeatureOverlay {
    FeatureOverlay {
        feature_id: uuid::Uuid::new_v4(),
        height: SceneHeight::Ground,
        dash_pt: None,
        path,
        color,
    }
}

// An independent plan control in page points. The plate is placed at a
// fractional translation and rotation after its physical size rounds to
// 7,200 × 10,800 samples at 300 ppi.
fn check_page_point(hit: crate::scene_mesh::SceneHit, x: u32, y: u32) {
    let (w, h) = (1727.98, 2592.02);
    let (s, c) = 12.75_f64.to_radians().sin_cos();
    let place = |x: f64, y: f64| [63.125 + x * c - y * s, 19.75 + x * s + y * c];
    let sample = place(
        (f64::from(x) + 0.5) * w / 7200.,
        (f64::from(y) + 0.5) * h / 10800.,
    );
    let expected = place(
        w * 0.5 + (hit.east_m - camera().target_e_m) * w / 36.,
        h * 0.5 - (hit.north_m - camera().target_n_m) * w / 36.,
    );
    let error = (sample[0] - expected[0]).hypot(sample[1] - expected[1]) * 300. / 72.;
    assert!(error < 0.25, "page registration error {error} px");
}

#[test]
fn full_size_print_tile_crossing_matches_dense_depth_color_and_marker() {
    // Choose a junction common to two regular tilings. The symbol centre is
    // inside the lower right tile and its footprint reaches all four.
    let (x, y) = (3072u32, 5120u32);
    let mut z = vec![Some(0.); 33 * 35];
    for row in z.chunks_exact_mut(33) {
        row[7] = Some(3.);
        row[18] = Some(1.);
    }
    z[18 * 33 + 12] = None;
    let rgba = [87, 108, 119, 193].repeat(z.len());
    let surface = grid(&z, &rgba, 33);
    let marker = [
        camera().target_e_m + (f64::from(x) + 0.25 - 3600.) / 200.,
        camera().target_n_m - (f64::from(y) + 0.25 - 5400.) / 200.,
    ];
    let area = [[9., 10.], [15., 10.], [15., 19.], [9., 19.], [9., 10.]]
        .map(|[u, v]| [WEST + u, NORTH - v]);
    let features = [
        item(
            SourcePath::Polygon(vec![area.into()]),
            Color::rgba(47, 103, 187, 120),
        ),
        item(SourcePath::Point(marker), Color::rgb(231, 23, 8)),
    ];
    let draped = surface.drape_areas(&features, &|| false).unwrap();
    let reference = SurfaceGrid {
        rgba: &draped,
        ..surface
    };
    for cam in [
        camera(),
        SceneCamera {
            heading_deg: 33.375,
            depression_deg: 25.75,
            ..camera()
        },
    ] {
        let plate = PreparedPlate::new_with_features(surface, cam, FILM, &features, None, || false)
            .unwrap();
        assert_eq!(plate.triangles(), 2 * (32 * 34 - 4));
        // The unindexed reference visits every face in row order, including
        // those skipped entirely by the print block index.
        let mut dense =
            resolve_scene_tile(reference, cam, FILM, [x - 16, y - 16, 32, 32], || false).unwrap();
        dense
            .draw_features(reference, &features, None, &|| false)
            .unwrap();
        if cam.depression_deg == 90. {
            assert_eq!(&dense.rgba[(15 * 32 + 15) * 4..][..4], &[231, 23, 8, 255]);
        }
        for side in [512, 1024] {
            let mut controls = 0;
            for left in [x - side, x] {
                for top in [y - side, y] {
                    let tile = plate.resolve([left, top, side, side], || false).unwrap();
                    assert_eq!(tile.dimensions(), [side, side]);
                    assert_eq!(tile.rgba.len(), (4 * side * side) as usize);
                    for py in (y - 16).max(top)..(y + 16).min(top + side) {
                        for px in (x - 16).max(left)..(x + 16).min(left + side) {
                            let i = ((py - top) * side + px - left) as usize;
                            let j = ((py - (y - 16)) * 32 + px - (x - 16)) as usize;
                            assert_eq!(&tile.rgba[4 * i..][..4], &dense.rgba[4 * j..][..4]);
                            assert_eq!(tile.ids[i], dense.ids[j]);
                            assert_eq!(tile.depth[i], dense.depth[j]);
                            let pick = tile.pick(px - left, py - top);
                            assert_eq!(pick, dense.pick(px - (x - 16), py - (y - 16)));
                            if cam.depression_deg == 90. {
                                check_page_point(pick.unwrap(), px, py);
                            }
                            controls += 1;
                        }
                    }
                }
            }
            assert_eq!(controls, 32 * 32);
        }
    }
}

#[test]
fn native_print_lattice_keeps_holes_crop_ids_and_preview_limits() {
    let mut z = vec![Some(0.); 513 * 5];
    z[2 * 513 + 256] = None;
    let rgba = [87, 108, 119, 255].repeat(z.len());
    let surface = grid(&z, &rgba, 513);
    assert!(surface.preview_bytes(64, 64).is_err());
    let cam = SceneCamera {
        target_e_m: WEST + 256.,
        target_n_m: NORTH - 2.,
        width_m: 512.,
        ..camera()
    };
    let crop = Bbox::new(WEST + 1., NORTH - 4., WEST + 512., NORTH);
    let plate = PreparedPlate::new_with_features(surface, cam, [512, 4], &[], Some(crop), || false)
        .unwrap();
    assert_eq!(plate.triangles(), 2 * (511 * 4 - 4));
    let out = plate.resolve([0, 0, 512, 4], || false).unwrap();
    assert!(out.pick(0, 1).is_none());
    assert!(out.pick(255, 1).is_none());
    assert!(out.pick(256, 2).is_none());
    assert_eq!(out.pick(257, 1).unwrap().triangle_id, 2 * (512 + 257));
    assert!(out.pick(511, 3).is_some());
}

#[test]
fn physical_marker_guard_uses_the_real_centre_depth_and_bounded_capacity() {
    let mut z = vec![Some(0.); 65 * 65];
    let rgba = [15, 25, 30, 255].repeat(z.len());
    let cam = SceneCamera {
        target_e_m: WEST + 32.,
        target_n_m: NORTH - 32.,
        width_m: 64.,
        ..camera()
    };
    let features = [item(
        SourcePath::Point([cam.target_e_m, cam.target_n_m]),
        Color::rgb(225, 35, 40),
    )];
    // The exact marker centre is ten pixels outside this one-pixel window.
    // Its footprint reaches it only at the requested physical radius.
    for gap in [false, true] {
        if gap {
            z[32 * 65 + 32] = None;
        }
        let surface = grid(&z, &rgba, 65);
        let plate =
            PreparedPlate::new_with_features(surface, cam, [256, 256], &features, None, || false)
                .unwrap()
                .with_marker_radius(10)
                .unwrap();
        let out = plate.resolve([118, 128, 1, 1], || false).unwrap();
        assert_eq!(out.rgba == [225, 35, 40, 255], !gap);
        assert!(out.pick(0, 0).is_some());
        let capacity = plate.vertices.capacity() * size_of::<Vertex>()
            + plate.blocks.capacity() * size_of::<Block>()
            + plate.cells.capacity() * size_of::<u32>()
            + plate.colors.capacity()
            + plate.markers.capacity() * size_of::<Marker>()
            + out.ids.capacity() * size_of::<u32>()
            + out.depth.capacity() * size_of::<f64>()
            + out.rgba.capacity();
        assert!(capacity as u64 <= PreparedPlate::scratch_bytes(z.len() as u64, [1, 1]).unwrap());
        assert!(plate.with_marker_radius(MAX_RADIUS + 1).is_err());
    }
}

#[test]
fn plate_admission_and_cancellation_do_not_return_partial_tiles() {
    let bytes = PreparedPlate::scratch_bytes(1024 * 1536, [1028, 1028]).unwrap();
    assert_eq!(bytes, (100 << 20) + 16 * 1060 * 1060);
    for (n, tile) in [
        (u64::MAX, [1, 1]),
        (4, [0, 1]),
        (4, [1, u32::MAX]),
        (4, [2048, 1024]),
    ] {
        assert!(PreparedPlate::scratch_bytes(n, tile).is_err());
    }
    let surface = grid(&[Some(0.); 9], &[255; 36], 3);
    assert!(PreparedPlate::new(surface, camera(), [32769, 1], || false).is_err());
    assert!(PreparedPlate::new(surface, camera(), FILM, || true).is_err());
    let plate = PreparedPlate::new(surface, camera(), FILM, || false).unwrap();
    for tile in [
        [u32::MAX, 0, 2, 2],
        [0, 10799, 5, 2],
        [7199, 0, 2, 5],
        [0, 0, 2048, 2048],
    ] {
        assert!(plate.resolve(tile, || false).is_err());
    }
    let polls = std::cell::Cell::new(0);
    let stopped = plate.resolve([0, 0, 64, 64], || {
        polls.set(polls.get() + 1);
        polls.get() >= 2
    });
    assert!(stopped.unwrap_err().contains("cancelled"));
    assert!(plate.resolve([0, 0, 64, 64], || false).is_ok());
}

#[test]
fn absolute_markers_can_span_interior_voids_but_never_cross_a_view_crop() {
    let mut z = vec![Some(0.); 32 * 32];
    z[16 * 32 + 16] = None;
    let rgba = [87, 108, 119, 255].repeat(z.len());
    let g = grid(&z, &rgba, 32);
    let mut mark = item(
        SourcePath::MultiPoint(vec![[WEST + 2., NORTH - 16.], [WEST + 16., NORTH - 16.]]),
        Color::rgb(231, 23, 8),
    );
    mark.height = SceneHeight::Absolute { metres: 10. };
    let crop = Bbox::new(WEST + 5., NORTH - 29., WEST + 29., NORTH - 1.);
    let plate =
        PreparedPlate::new_with_features(g, camera(), [120, 120], &[mark], Some(crop), || false)
            .unwrap();
    assert_eq!(plate.markers.len(), 1);
}
