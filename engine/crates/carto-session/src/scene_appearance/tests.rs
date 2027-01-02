use super::*;
use crate::{
    scene_surface::SceneWindow,
    terrain::test_support::{import_spec, read_control, terrain_session},
};
use carto_core::{Crs, Layer, VectorStyle, terrain::*};
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

fn scene(session: &mut Session, terrain: &str, name: &str) -> String {
    session
        .create_terrain_scene(terrain, name, None, None, session.revision())
        .unwrap()
        .scene_id
}

fn surface(session: &Session, id: &str) -> SceneSurface {
    session
        .inspect_scene_surface(id, None, session.revision())
        .unwrap()
}

fn lakes(session: &mut Session) -> String {
    let db = Database::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE lakes(geom GEOMETRY('EPSG:2056'));
        INSERT INTO lakes VALUES (ST_GeomFromText('MULTIPOLYGON(
        ((2600020 1199900,2600100 1199900,2600100 1199980,2600020 1199980,2600020 1199900),
         (2600040 1199930,2600040 1199950,2600060 1199950,2600060 1199930,2600040 1199930)),
        ((2600110 1199890,2600140 1199890,2600140 1199920,2600110 1199920,2600110 1199890))
        )'));",
    )
    .unwrap();
    session.data.set(db.try_clone().unwrap());
    session.db = Some(db);
    let layer = Layer::new(
        "Lakes",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "lakes".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    let id = layer.id.to_string();
    session.project.layers.push(layer);
    id
}

#[test]
fn lake_registration_preserves_islands_elevation_and_stale_data_guards() {
    let (_dir, mut s, terrain) = terrain_session();
    let water = lakes(&mut s);
    let id = scene(&mut s, &terrain, "Tetons");
    let original = surface(&s, &id);
    assert!(original.textures.is_none());
    assert_eq!(
        s.scene_appearance(&id).unwrap().candidates[0].layer_id,
        water
    );
    assert!(
        s.set_scene_appearance(&id, "alpine", true, Some(&water), true, s.revision())
            .unwrap()
    );
    let info = s.scene_appearance(&id).unwrap();
    assert!(info.warnings.iter().any(|w| w.contains("unverified")));
    let full = surface(&s, &id);
    let textures = full.textures.as_ref().unwrap();
    assert_eq!((full.width, full.height), (16, 16));
    assert_eq!(original.heights_m, full.heights_m);
    assert_eq!(original.generation, full.generation);
    assert_eq!(textures.color_space, "sRGB");
    assert_eq!(textures.shaded_rgba, full.rgba);
    assert_ne!(textures.shaded_rgba, textures.albedo_rgba);
    assert_eq!(textures.water_mask[3 * 16 + 3], 255);
    assert_eq!(textures.water_mask[6 * 16 + 5], 0); // island
    assert_eq!(textures.water_mask[9 * 16 + 12], 255); // second polygon
    assert_eq!(textures.water_mask[12 * 16 + 4], 0); // land
    let window = SceneWindow {
        x: 3,
        y: 3,
        width: 11,
        height: 8,
    };
    let detail = s
        .inspect_scene_surface(&id, Some(window), s.revision())
        .unwrap();
    let portion = detail.textures.unwrap();
    for y in 0..8 {
        for x in 0..11 {
            let i = (y + 3) * 16 + x + 3;
            let j = y * 11 + x;
            assert_eq!(textures.water_mask[i], portion.water_mask[j]);
            assert_eq!(
                &textures.shaded_rgba[4 * i..4 * i + 4],
                &portion.shaded_rgba[4 * j..4 * j + 4]
            );
        }
    }
    let pending = s
        .snapshot_scene_surface(
            &id,
            None,
            s.revision(),
            carto_terrain::TerrainReadControl::new(128 * 1024 * 1024).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    s.db.as_ref()
        .unwrap()
        .execute_batch("DELETE FROM lakes")
        .unwrap();
    s.data_revision += 1;
    assert!(s.finish_scene_surface(pending).is_err());
    s.set_scene_appearance(&id, "alpine", false, Some(&water), false, s.revision())
        .unwrap();
    let off = surface(&s, &id);
    assert_eq!(off.heights_m, original.heights_m);
    let result = off.textures.unwrap();
    assert!(result.water_mask.iter().all(|&c| c == 0));
    assert_eq!(result.albedo_rgba, off.rgba);
    assert_eq!(result.albedo_rgba, textures.land_albedo_rgba);
    assert_ne!(result.albedo_rgba, textures.albedo_rgba);
}

fn tinted(pipeline: &mut TerrainPipeline, rgb: [f64; 4]) {
    let color = TerrainNodeId::new();
    let shade = TerrainInput::Node {
        id: pipeline.nodes[0].id,
    };
    pipeline.nodes[1].operation = TerrainOperation::ModulateColorV1 {
        color: TerrainInput::Node { id: color },
        shade,
        strength: 1.,
    };
    pipeline.nodes.push(TerrainNode {
        id: color,
        enabled: true,
        bypass: None,
        operation: TerrainOperation::TintV1 {
            elevation: TerrainInput::OriginalElevation,
            reference_m: 0.,
            stepped: false,
            stops: [0., 200.]
                .map(|elevation_m| TerrainTintStop {
                    elevation_m,
                    srgb: rgb,
                })
                .into(),
        },
    });
}

#[test]
fn linked_tint_changes_only_linked_scenes_and_has_no_baked_light() {
    let (_dir, mut s, layer) = terrain_session();
    let mut base = s.terrain_document(&layer).unwrap().pipeline;
    let mut red = base.clone();
    tinted(&mut red, [1., 0., 0., 1.]);
    s.set_terrain_pipeline(&layer, red.clone()).unwrap();
    let linked = scene(&mut s, &layer, "Linked");
    let local = scene(&mut s, &layer, "Local");
    s.set_scene_appearance(&linked, "linked", false, None, false, s.revision())
        .unwrap();
    s.set_scene_appearance(&local, "alpine", true, None, false, s.revision())
        .unwrap();
    let previous = surface(&s, &local);
    let first = surface(&s, &linked);
    assert_eq!(s.terrain_document(&layer).unwrap().pipeline, red);
    let i = 4 * (8 * 16 + 8);
    assert_eq!(&first.rgba[i..i + 4], &[255, 0, 0, 255]);
    let textures = first.textures.unwrap();
    assert_eq!(first.rgba, textures.albedo_rgba);
    assert!(textures.shaded_rgba[i] < 255);
    tinted(&mut base, [0., 1., 0., 1.]);
    s.set_terrain_pipeline(&layer, base).unwrap();
    let green = surface(&s, &linked);
    assert_eq!(&green.rgba[i..i + 4], &[0, 255, 0, 255]);
    assert_eq!(green.heights_m, first.heights_m);
    assert_eq!(previous.textures, surface(&s, &local).textures);
    s.undo().unwrap();
    assert_eq!(surface(&s, &linked).rgba, first.rgba);
    assert_eq!(s.terrain_document(&layer).unwrap().pipeline, red);
}

#[test]
fn decimated_scene_keeps_the_crop_phase_and_void_transparency() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ridge.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 300, 24, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
        .unwrap();
    let mut heights = vec![2000.; 300 * 24];
    heights[7 * 300 + 7] = -9999.;
    {
        let mut band = ds.rasterband(1).unwrap();
        band.set_no_data_value(Some(-9999.)).unwrap();
        band.write((0, 0), (300, 24), &mut Buffer::new((300, 24), heights))
            .unwrap();
    }
    ds.close().unwrap();
    let mut s = Session::new("Relief");
    let prepared = s
        .snapshot_terrain_import(import_spec(&path), read_control())
        .unwrap()
        .prepare()
        .unwrap();
    let layer = s.commit_terrain_import(prepared, "Ridge").unwrap().id;
    let lake = lakes(&mut s);
    let crop = carto_core::Bbox::new(2_600_010., 1_199_770., 2_602_990., 1_199_990.);
    let id = s
        .create_terrain_scene(&layer, "Odd phase", Some(crop), None, s.revision())
        .unwrap()
        .scene_id;
    s.set_scene_appearance(&id, "parchment", true, Some(&lake), true, s.revision())
        .unwrap();
    let result = surface(&s, &id);
    assert_eq!((result.stride, result.x, result.y), (2, 1, 1));
    let i = 3 * result.width as usize + 3;
    let textures = result.textures.unwrap();
    assert!(result.heights_m[i].is_none());
    assert_eq!(textures.water_mask[i], 0);
    assert_eq!(&textures.shaded_rgba[4 * i..4 * i + 4], &[0; 4]);
    assert_eq!(&textures.albedo_rgba[4 * i..4 * i + 4], &[0; 4]);
    assert_eq!(textures.water_mask[result.width as usize + 1], 255);
}

#[test]
fn invalid_appearance_edits_leave_history_and_choices_unchanged() {
    let (_dir, mut s, layer) = terrain_session();
    let id = scene(&mut s, &layer, "Ridge");
    let rev = s.revision();
    for (palette, water, visible) in [
        ("guess", None, false),
        ("linked", None, true),
        ("alpine", Some(layer.as_str()), true),
        ("original", None, true),
    ] {
        assert!(
            s.set_scene_appearance(&id, palette, true, water, visible, rev)
                .is_err()
        );
    }
    assert_eq!(s.revision(), rev);
    assert_eq!(s.scene_appearance(&id).unwrap().palette, "original");
    s.set_layer_locked(&layer, true).unwrap();
    assert!(
        s.set_scene_appearance(&id, "alpine", true, None, false, s.revision())
            .is_err()
    );
}

#[test]
fn private_build_refuses_an_omitted_visible_water_mask() {
    use crate::scene_profile::ProfileEdit;
    use carto_core::scene_profile::*;

    let (dir, mut s, terrain) = terrain_session();
    let water = lakes(&mut s);
    let id = scene(&mut s, &terrain, "Tetons");
    s.set_scene_appearance(&id, "alpine", true, Some(&water), true, s.revision())
        .unwrap();
    let settings = ProfileSettings {
        version: 1,
        target: PublishTarget::Model,
        units: PublishUnits::Metres,
        size: None,
        view_id: None,
        clip: s.scene_profiles(&id).unwrap().clip,
        height_factor: 1.,
        pivot_m: 0.,
        quality: PublishQuality::Draft,
        byte_limit: 2 << 20,
        triangle_limit: 131_072,
        layers: vec![
            TransferRule {
                layer_id: terrain.parse().unwrap(),
                required: true,
                mode: TransferMode::Preserve,
            },
            TransferRule {
                layer_id: water.parse().unwrap(),
                required: false,
                mode: TransferMode::Omit,
            },
        ],
    };
    let profile = s
        .edit_scene_profile(
            &id,
            ProfileEdit::Create {
                name: "Dry".into(),
                settings,
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    let capture = |s: &Session| s.capture_scene_build(&id, &profile, s.revision(), read_control());
    let error = s
        .validate_scene_build(&id, &profile, s.revision())
        .unwrap_err();
    assert!(error.to_string().contains("visible water mask"));
    assert!(matches!(capture(&s), Err(e) if e.to_string().contains("visible water mask")));

    s.set_scene_appearance(&id, "alpine", true, Some(&water), false, s.revision())
        .unwrap();
    s.validate_scene_build(&id, &profile, s.revision()).unwrap();
    let ready = capture(&s)
        .unwrap()
        .prepare(&dir.path().join("dry"))
        .unwrap();
    let receipt = s.finish_scene_build(ready).unwrap().publish().unwrap();
    assert!(receipt.water_fingerprint.is_none());
}

#[test]
fn a_page_camera_invalidates_only_that_profile_and_a_shoreline_invalidates_both() {
    use crate::scene_profile::ProfileEdit;
    use carto_core::{
        scene_mesh::SceneCamera,
        scene_profile::*,
        scene_view::{ScenePose, ViewEdit},
    };
    let (_dir, mut s, terrain) = terrain_session();
    let water = lakes(&mut s);
    // The synthetic raster is cleared. The local shoreline still requires
    // independent confirmation. Neither internal names nor source fields may
    // be promoted to public attribution.
    let terrain_layer = s.project.layer_mut(terrain.parse().unwrap()).unwrap();
    let LayerKind::Terrain { document } = &mut terrain_layer.kind else {
        unreachable!()
    };
    let provenance = &mut document.sources[0].provenance;
    provenance.license = "CC0".into();
    provenance.attribution = "Synthetic relief".into();
    s.project.layer_mut(water.parse().unwrap()).unwrap().name = "Private shoreline notes".into();
    let id = scene(&mut s, &terrain, "Tetons");
    s.set_scene_appearance(&id, "alpine", true, Some(&water), true, s.revision())
        .unwrap();
    let clip = s.scene_profiles(&id).unwrap().clip;
    let mut pose = ScenePose {
        camera: SceneCamera {
            target_e_m: (clip.min_x + clip.max_x) / 2.,
            target_n_m: (clip.min_y + clip.max_y) / 2.,
            target_h_m: 1.,
            heading_deg: 270.,
            depression_deg: 25.,
            width_m: 200.,
            pivot_m: 0.,
            exaggeration: 2.,
        },
        crop: None,
        show_colors: true,
    };
    s.edit_scene_view(
        &id,
        ViewEdit::Save {
            name: "Guide".into(),
            pose,
        },
        s.revision(),
    )
    .unwrap();
    let view = s.scene_views(&id).unwrap().views[0].view_id.clone();
    let view = crate::scene_view::SceneViewSummary::parse_id(&view).unwrap();
    let base = ProfileSettings {
        version: 1,
        target: PublishTarget::Model,
        units: PublishUnits::Metres,
        size: None,
        view_id: None,
        clip,
        height_factor: 1.,
        pivot_m: 0.,
        quality: PublishQuality::Draft,
        byte_limit: 8_000_000,
        triangle_limit: 1_000_000,
        layers: [&terrain, &water]
            .into_iter()
            .map(|id| TransferRule {
                layer_id: id.parse().unwrap(),
                required: true,
                mode: TransferMode::Preserve,
            })
            .collect(),
    };
    for (name, settings) in [
        ("Blender", base.clone()),
        (
            "Guidebook",
            ProfileSettings {
                target: PublishTarget::Page,
                units: PublishUnits::Inches,
                size: Some(PublishSize {
                    width: 12.,
                    height: 8.,
                    ppi: Some(300),
                }),
                view_id: Some(view),
                height_factor: 2.,
                layers: {
                    let mut rules = base.layers.clone();
                    rules[1].mode = TransferMode::Bake;
                    rules
                },
                ..base
            },
        ),
    ] {
        s.edit_scene_profile(
            &id,
            ProfileEdit::Create {
                name: name.into(),
                settings,
            },
            s.revision(),
        )
        .unwrap();
    }
    let status = |s: &Session| {
        s.scene_profiles(&id)
            .unwrap()
            .profiles
            .iter()
            .map(|p| p.stale)
            .collect::<Vec<_>>()
    };
    assert_eq!(status(&s), [false, false]);
    pose.camera.heading_deg = 225.;
    s.edit_scene_view(&id, ViewEdit::Update { id: view, pose }, s.revision())
        .unwrap();
    assert_eq!(status(&s), [false, true]);
    s.undo().unwrap();
    assert_eq!(status(&s), [false, false]);
    let catalog = s.scene_profiles(&id).unwrap();
    let guide = catalog.profiles[1].profile.id.to_string();
    let plan = s.scene_transfer_plan(&id, &guide, s.revision()).unwrap();
    assert!(
        plan.elements.iter().all(|e| e.blocker.is_none()),
        "{plan:?}"
    );
    let mut approval = plan.template;
    for choice in &mut approval.layers {
        choice.rights_confirmed = true;
        choice.losses_confirmed = true;
        choice.site_reviewed = true;
    }
    // An author declaration cannot inject an asset reference.
    approval.layers[1].attribution = "private/EXIF.jpg".into();
    let check = |s: &Session, approval: &crate::scene_transfer::TransferApproval| {
        s.authorize_scene_transfer(&id, &guide, s.revision(), approval)
    };
    assert!(check(&s, &approval).is_err());
    approval.layers[1].attribution = "Field survey".into();
    approval.layers[1].site_reviewed = false;
    assert!(check(&s, &approval).is_err());
    approval.layers[1].site_reviewed = true;
    let authorized = check(&s, &approval).unwrap();
    authorized.authorize_guide_probe().unwrap();
    assert_eq!(
        authorized.manifest.attribution,
        ["Field survey", "Synthetic relief"]
    );
    let clipped = authorized.crop_surface(&surface(&s, &id)).unwrap();
    assert!(clipped.features.is_empty());
    assert!(clipped.textures.unwrap().water_mask.contains(&255));
    // A worker refused its scratch budget leaves the destination free.
    let folder = tempfile::tempdir().unwrap();
    let output = folder.path().join("guide");
    let capture = |token| {
        s.capture_guide_probe(&id, &guide, s.revision(), &approval, token)
            .unwrap()
    };
    let constrained = capture(read_control());
    assert!(constrained.prepare(&output).is_err());
    assert!(!output.exists());
    let stopped = crate::terrain::TerrainReadControl::new(128 << 20).unwrap();
    let cancelled = capture(stopped.clone());
    stopped.cancel();
    assert!(cancelled.prepare(&output).is_err());
    assert!(!output.exists());
    let pending = capture(crate::terrain::TerrainReadControl::new(128 << 20).unwrap());
    // Change the data without changing the document revision. Even this
    // edit must revoke the previous approval.
    s.db.as_ref().unwrap().execute_batch("UPDATE lakes SET geom=ST_GeomFromText('POLYGON((2600020 1199900,2600110 1199900,2600110 1199980,2600020 1199980,2600020 1199900))')").unwrap();
    assert_eq!(s.revision(), catalog.revision);
    // A connection clone can see the edit when the worker starts, or
    // a pinned snapshot may see the old mask. Neither can be published.
    let prepared = pending.prepare(&output).unwrap();
    assert!(s.finish_scene_build(prepared).is_err());
    assert!(!output.exists());
    assert!(check(&s, &approval).is_err());
    assert_eq!(status(&s), [true, true]);
    let saved = s.scene_profiles(&id).unwrap().profiles[0]
        .profile
        .id
        .to_string();
    assert!(s.resolve_scene_profile(&id, &saved, s.revision()).is_err());
}
