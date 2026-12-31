use super::*;
use crate::{
    TransformOp, TransformRequest, scene_compare::tests::fixture, scene_labels::TerrainLabelEdit,
    terrain_frame::TerrainFrameInfo,
};
use carto_core::scene_mesh::{PreparedPlate, SurfaceGrid};
use carto_render::{
    page::compile_page_canvas,
    raster::{SampleDepth, render_export_tile},
};

const BUDGET: u64 = 1 << 30;

fn setup(full: bool) -> (tempfile::TempDir, Session, TerrainFrameInfo) {
    let (dir, mut s, mut frame, targets) = fixture();
    let mut camera = frame.pose.unwrap().camera;
    camera.depression_deg = 90.;
    camera.heading_deg = 0.;
    camera.width_m = 160.;
    frame = s
        .set_terrain_frame(
            &frame.art_id,
            &frame.scene_id,
            &frame.view_id,
            Some(camera),
            s.revision(),
        )
        .unwrap();
    s.set_terrain_label(
        &frame.art_id,
        TerrainLabelEdit::Pin {
            id: None,
            feature_id: targets[1].clone(),
            text: "Lake".into(),
            priority: 5,
            baseline_pt: [140., 55.],
            bend_pt: None,
            leader: false,
        },
        s.revision(),
    )
    .unwrap();
    if full {
        let key = s.existing_page(&frame.page_id).unwrap();
        let page = s.project.page_mut(key).unwrap();
        page.size_pt = [1728., 2592.];
        let art = s.project.art_mut(frame.art_id.parse().unwrap()).unwrap();
        let ArtKind::TerrainFrame { w, h, .. } = &mut art.kind else {
            unreachable!()
        };
        *w = 1728.;
        *h = 2592.;
    }
    s.art_transform(TransformRequest {
        art_ids: vec![frame.art_id.clone()],
        origin_pt: Some([80.25, 97.625]),
        op: TransformOp::Rotate { angle_deg: 7.25 },
    })
    .unwrap();
    (dir, s, frame)
}

fn build(
    s: &Session,
    frame: &TerrainFrameInfo,
    tile: u32,
    control: &TerrainReadControl,
) -> PagePlates {
    let page = s.existing_page(&frame.page_id).unwrap();
    let mut plates = PagePlates::new(s.project(), page, 300., tile, BUDGET).unwrap();
    plates.prepare_labels(s.project(), control).unwrap();
    for scene in plates.scenes() {
        let prepared = s
            .snapshot_plate_surface(scene, control.clone())
            .unwrap()
            .prepare()
            .unwrap();
        plates.add(prepared).unwrap();
    }
    plates
}

fn compare(full: bool) {
    let (_dir, s, frame) = setup(full);
    let page = s.existing_page(&frame.page_id).unwrap();
    let (film, center, tiles) = if full {
        ([7200, 10800], [3584, 5120], [512, 1024])
    } else {
        ([1000, 667], [512, 256], [128, 256])
    };
    let mut previous = None;
    for tile in tiles {
        let control = TerrainReadControl::new(BUDGET).unwrap();
        let mut plates = build(&s, &frame, tile, &control);
        assert_eq!(
            plates.usage().disk_bytes,
            4 * u64::from(film[0]) * u64::from(film[1])
        );
        let placement = &plates.placements[&s.existing_art(&frame.art_id).unwrap()];
        let (plate, art) = placement.result.as_ref().unwrap();
        assert_eq!(plate.film, film);
        use carto_core::display_list::Item;
        let labels = art.overlays.iter().filter(|item| {
            matches!(item,Item::Group(group) if matches!(group.items.as_slice(),[Item::Text(_)]))
        });
        assert_eq!(labels.count(), 1);
        let g = &plates.prepared[0].result;
        let dense = PreparedPlate::new_with_features(
            SurfaceGrid {
                width: g.width,
                height: g.height,
                west_m: g.easting_m,
                north_m: g.northing_m,
                step_m: g.resolution_m,
                elevations_m: &g.heights_m,
                rgba: &g.rgba,
                baked: g.textures.is_some(),
            },
            placement.frame.pose.camera,
            film,
            &g.features,
            None,
            || false,
        )
        .unwrap()
        .with_marker_radius(10)
        .unwrap();
        for crop in [
            [center[0] - 36, center[1] - 57, 127, 129],
            [film[0] / 2 - 66, film[1] / 2 - 73, 140, 147],
        ] {
            let read = plate.read(crop, film, &control).unwrap();
            assert_eq!(
                read.as_ref(),
                dense.resolve(crop, || false).unwrap().rgba.as_slice()
            );
        }
        let mut list = compile_page_canvas(
            s.project(),
            s.db.as_ref(),
            page,
            &Default::default(),
            &plates.images().unwrap(),
        )
        .unwrap();
        let original = list.clone();
        let crop = if full {
            [2610, 5710, 340, 360]
        } else {
            [475, 623, 320, 220]
        };
        let render = |dl: &carto_core::display_list::DisplayList| {
            Ok(render_export_tile(
                dl,
                crop,
                [300. / 72.; 2],
                None,
                SampleDepth::Eight,
                &control,
            )
            .unwrap()
            .rgba)
        };
        let pixels = plates
            .with_crop(&mut list, crop, [1.; 2], &control, render)
            .unwrap();
        assert_eq!(list, original);
        assert!(pixels.chunks_exact(4).any(|p| p[3] > 0));
        if let Some(prior) = previous.replace(pixels) {
            assert_eq!(prior, *previous.as_ref().unwrap());
        }
        let error = plates.with_crop(
            &mut list,
            [0, 0, film[0], film[1]],
            [1. / 9.; 2],
            &control,
            |_| Err::<(), _>(invalid("writer failure")),
        );
        assert!(error.unwrap_err().to_string().contains("writer failure"));
        assert_eq!(list, original);
        plates.finish(&s).unwrap();
        plates.verify(&s).unwrap();
        eprintln!(
            "tile={tile} peak={} disk={}",
            control.peak_bytes(),
            plates.usage().disk_bytes
        );
        drop((original, list, plates));
        assert_eq!(control.used_bytes(), 0);
    }
}

#[test]
fn terrain_plate_global_projection_lazy_replay_and_owner_retirement() {
    compare(false);
}

#[test]
#[ignore = "writes two consecutive 311 MB private terrain plates"]
fn terrain_plate_full_size_boundary_crops() {
    compare(true);
}

#[test]
fn terrain_plate_rejects_low_disk_stop_and_changed_placement() {
    let (_dir, mut s, frame) = setup(false);
    let page = s.existing_page(&frame.page_id).unwrap();
    assert!(PagePlates::new(s.project(), page, 300., 256, 1).is_err());
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let mut stopped = PagePlates::new(s.project(), page, 300., 256, BUDGET).unwrap();
    let prepared = s
        .snapshot_plate_surface(frame.scene_id.parse().unwrap(), control.clone())
        .unwrap()
        .prepare()
        .unwrap();
    control.cancel();
    assert!(matches!(
        stopped.add(prepared),
        Err(SessionError::Cancelled)
    ));
    assert_eq!(control.used_bytes(), 0);
    let control = TerrainReadControl::new(BUDGET).unwrap();
    let mut stale = build(&s, &frame, 256, &control);
    s.art_transform(TransformRequest {
        art_ids: vec![frame.art_id.clone()],
        origin_pt: None,
        op: TransformOp::Move {
            dx_pt: 0.5,
            dy_pt: 0.,
        },
    })
    .unwrap();
    assert!(stale.finish(&s).is_err());
    assert!(stale.verify(&s).is_err());
}
