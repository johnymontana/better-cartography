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
        // Keep the rotated 24 × 36 inch frame fully inside its sheet.
        // An off-page frame intentionally withholds ordinary lettering.
        page.size_pt = [2304., 3024.];
        let art = s.project.art_mut(frame.art_id.parse().unwrap()).unwrap();
        art.transform[4] += 320.;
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
fn terrain_plate_approved_leader_uses_one_native_frame_solve() {
    use crate::{
        FindingCode, PageSpec, PreflightProfile, PreflightRequest, PreflightScope,
        scene_compare::tests::add_target, terrain::test_support::import_spec,
        terrain_frame::TerrainFrameSpec,
    };
    use carto_core::{
        display_list::{Item, PathCmd},
        scene_mesh::SceneCamera,
        scene_view::{ScenePose, ViewEdit},
    };
    use carto_data::raster::{crs_wkt, write_float32_geotiff};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("peak.tif");
    // The lake anchor is at (7.5, 7.5) on the NW–SE diagonal. Its
    // elevation is 82.5 m. A stride-two overview loses the 87.5 m peak.
    let mut z = vec![77.5; 260 * 20];
    z[7 * 260 + 7] = 87.5;
    write_float32_geotiff(
        &path,
        260,
        20,
        [2_600_000., 10., 0., 1_200_000., 0., -10.],
        &crs_wkt("EPSG:2056").unwrap(),
        &z,
        -9999.,
    )
    .unwrap();
    let mut s = Session::new("lettering");
    let control = || TerrainReadControl::new(256 << 20).unwrap();
    let import = s
        .snapshot_terrain_import(import_spec(&path), control())
        .unwrap()
        .prepare()
        .unwrap();
    let layer = s.commit_terrain_import(import, "Relief").unwrap();
    let scene_id = s
        .create_terrain_scene(&layer.id, "Guide", None, None, s.revision())
        .unwrap()
        .scene_id;
    let feature = add_target(&mut s, &scene_id);
    let camera = SceneCamera {
        target_e_m: 2_600_080.,
        target_n_m: 1_199_920.,
        target_h_m: 77.5,
        heading_deg: 0.,
        depression_deg: 45.,
        width_m: 180.,
        pivot_m: 0.,
        exaggeration: 1.,
    };
    let pose = ScenePose {
        camera,
        crop: None,
        show_colors: true,
    };
    let view_id = s
        .edit_scene_view(
            &scene_id,
            ViewEdit::Save {
                name: "Peak".into(),
                pose,
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: [600., 800.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id;
    let (width, height) = (240.15, 160.17);
    let frame = s
        .add_terrain_frame(
            &page.to_string(),
            TerrainFrameSpec {
                x: 60.,
                y: 90.,
                width,
                height,
                scene_id,
                view_id,
                copy_map_id: None,
            },
            s.revision(),
        )
        .unwrap();
    let art = s.existing_art(&frame.art_id).unwrap();
    s.set_terrain_label(
        &frame.art_id,
        TerrainLabelEdit::Pin {
            id: None,
            feature_id: feature,
            text: "Peak".into(),
            priority: 5,
            baseline_pt: [145., 50.],
            bend_pt: None,
            leader: true,
        },
        s.revision(),
    )
    .unwrap();
    let review = s
        .review_terrain_labels(&frame.art_id, s.revision(), control())
        .unwrap();
    let row = review.labels.iter().find(|r| r.pinned).unwrap();
    let anchor = row.anchor_pt.unwrap();
    let expected = height / 2. - 5. * std::f64::consts::FRAC_1_SQRT_2 * width / camera.width_m;
    assert!((anchor[1] - expected).abs() < 1e-9, "{row:?}");
    s.set_terrain_label(
        &frame.art_id,
        TerrainLabelEdit::Approve {
            id: row.id.clone().unwrap(),
            anchor_pt: anchor,
        },
        s.revision(),
    )
    .unwrap();

    // A decimated draft must hold the original approval for review. In
    // particular it cannot substitute a newly projected endpoint.
    let draft = s
        .inspect_scene_surface(&frame.scene_id, None, s.revision())
        .unwrap();
    assert_eq!(draft.stride, 2);
    let context = capture_label_context(s.project(), art).unwrap();
    let held =
        crate::scene_labels::review_labels(&draft, pose, [width, height], &context, &control())
            .unwrap();
    let pin = held.iter().find(|r| r.pinned).unwrap();
    assert_eq!(pin.approved_anchor_pt, Some(anchor));
    assert!(!pin.approved && pin.anchor_pt.is_none() && pin.problem.is_some());

    let report = s
        .preflight_run(&PreflightRequest {
            profile: PreflightProfile::Proof,
            scope: PreflightScope::Document,
            output_intent: None,
            effect_dpi: None,
            include_bleed: false,
        })
        .unwrap();
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.code == FindingCode::TerrainLabel)
    );
    let mut batch = s
        .begin_page_terrain(&frame.page_id, s.revision(), control())
        .unwrap();
    for scene in batch.scenes() {
        let (prepared, lease) = batch
            .snapshot(&s, scene)
            .unwrap()
            .prepare()
            .unwrap()
            .reserve_cache()
            .unwrap();
        assert_eq!(prepared.result.stride, 1);
        batch
            .render(s.finish_scene_surface(prepared).unwrap(), lease)
            .unwrap();
    }
    assert!(s.finish_page_terrain(batch).unwrap().is_empty());
    let page_art = s.page_terrain.borrow().images(&s, page);
    let preview = &page_art[&art];
    assert_eq!([preview.image.width, preview.image.height], [480, 320]);
    let [Item::Path(_), Item::Path(line), Item::Group(_)] = preview.overlays.as_ref() else {
        panic!("the settled page lost its leader");
    };
    assert_eq!(
        line.path.commands.last(),
        Some(&PathCmd::LineTo(anchor.map(|v| v as f32)))
    );
    let plates = build(&s, &frame, 256, &control());
    let (plate, proof) = plates.placements[&art].result.as_ref().unwrap();
    assert_eq!(plate.film, [1001, 667]);
    assert_eq!(proof.overlays, preview.overlays);
    assert!(plates.warnings().is_empty());

    let drag = s
        .begin_page_terrain_drag(
            &frame.page_id,
            &frame.art_id,
            s.revision(),
            camera,
            control(),
        )
        .unwrap();
    s.finish_page_terrain_drag(drag.render().unwrap()).unwrap();
    assert!(
        s.page_terrain.borrow().images(&s, page)[&art]
            .overlays
            .is_empty()
    );
    s.clear_page_terrain_preview(&frame.page_id).unwrap();
    assert_eq!(
        s.page_terrain.borrow().images(&s, page)[&art].overlays,
        preview.overlays
    );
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
