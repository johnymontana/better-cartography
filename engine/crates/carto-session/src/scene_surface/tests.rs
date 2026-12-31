use super::*;
use crate::{
    TerrainSourceOwnership,
    terrain::{
        BoundedIdwV1, TerrainGridRequest, VerticalUnit,
        test_support::{gradient_geotiff, import_spec, read_control, terrain_session},
    },
};
use carto_core::Crs;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::fs;

fn add(s: &mut Session, layer: &str) -> String {
    s.create_terrain_scene(layer, "East face", None, None, s.revision())
        .unwrap()
        .scene_id
}

#[test]
fn cropped_overview_keeps_native_centres_and_clips_windows_before_allocation() {
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2_600_000., 1_200_000.],
        width: 1024,
        height: 300,
        resolution_m: 10.,
    };
    let crop = Bbox::new(2_600_036., 1_199_004., 2_610_035., 1_199_965.);
    let (window, stride) = lattice(&grid, crop, None).unwrap();
    assert_eq!(
        window,
        SceneWindow {
            x: 4,
            y: 3,
            width: 250,
            height: 25
        }
    );
    assert_eq!(stride, 4);
    for invalid in [
        SceneWindow { x: 3, ..window },
        SceneWindow { y: 2, ..window },
        SceneWindow {
            x: u32::MAX,
            ..window
        },
        SceneWindow {
            height: 0,
            ..window
        },
        SceneWindow {
            width: 258,
            ..window
        },
        SceneWindow {
            x: 1003,
            width: 2,
            ..window
        },
    ] {
        assert!(lattice(&grid, crop, Some(invalid)).is_err());
    }
    assert!(
        lattice(
            &grid,
            Bbox::new(2_600_026., 1_199_900., 2_600_034., 1_199_960.),
            None
        )
        .is_err()
    );
}

#[test]
fn flat_and_stepped_heights_share_edges_and_preserve_voids_across_unit_conversions() {
    for (unit, scale) in [
        (VerticalUnit::Metres, 1.),
        (VerticalUnit::InternationalFeet, 0.3048),
        (VerticalUnit::UsSurveyFeet, 1200. / 3937.),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("steps.tif");
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<f32, _>(&path, 32, 32, 1)
            .unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
            .unwrap();
        ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
            .unwrap();
        let mut data: Vec<f32> = (0..1024)
            .map(|i| if i % 32 < 16 { 100. } else { 500. })
            .collect();
        data[11 * 32 + 12] = -9999.;
        {
            let mut band = ds.rasterband(1).unwrap();
            band.set_no_data_value(Some(-9999.)).unwrap();
            band.write((0, 0), (32, 32), &mut Buffer::new((32, 32), data))
                .unwrap();
        }
        ds.close().unwrap();

        let mut spec = import_spec(&path);
        spec.processing = TerrainGridRequest::Explicit {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [2_600_000., 1_200_000.],
                width: 32,
                height: 32,
                resolution_m: 10.,
            },
        };
        spec.sources[0].vertical_unit = Some(unit);
        spec.preprocessing.void_fill = Some(BoundedIdwV1 {
            max_hole_area_m2: 400.,
            max_hole_radius_m: 20.,
            search_radius_m: 30.,
            power: 2.,
            min_neighbors: 3,
            max_neighbors: 8,
        });
        let mut s = Session::new("Steps");
        let prepared = s
            .snapshot_terrain_import(spec, read_control())
            .unwrap()
            .prepare()
            .unwrap();
        let layer = s.commit_terrain_import(prepared, "Relief").unwrap();
        fs::remove_file(path).unwrap();
        let id = add(&mut s, &layer.id);
        let rev = s.revision();
        let before = s.project().clone();
        let read = |x| {
            s.inspect_scene_surface(
                &id,
                Some(SceneWindow {
                    x,
                    y: 10,
                    width: 9,
                    height: 3,
                }),
                rev,
            )
            .unwrap()
        };
        let west = read(8);
        let east = read(16);
        assert_eq!((west.easting_m, west.northing_m), (2_600_085., 1_199_895.));
        assert_eq!(west.valid_count, 26);
        assert_eq!(west.heights_m[13], None);
        assert_eq!(&west.rgba[52..56], &[0; 4]);
        for row in 0..3 {
            let i = row * 9;
            assert!((f64::from(west.heights_m[i].unwrap()) - 100. * scale).abs() < 0.001);
            assert!((f64::from(east.heights_m[i].unwrap()) - 500. * scale).abs() < 0.001);
            assert_eq!(west.heights_m[i + 8], east.heights_m[i]);
            assert_eq!(
                &west.rgba[4 * (i + 8)..4 * (i + 9)],
                &east.rgba[4 * i..4 * (i + 1)]
            );
        }
        assert_eq!(west.generation, east.generation);
        assert_eq!(s.project(), &before);
    }
}

#[test]
fn cancellation_replacement_and_stale_revision_never_publish_a_surface() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("linked.tif");
    gradient_geotiff(&path);
    let mut spec = import_spec(&path);
    spec.ownership = TerrainSourceOwnership::Linked;
    let mut s = Session::new("Linked");
    let prepared = s
        .snapshot_terrain_import(spec, read_control())
        .unwrap()
        .prepare()
        .unwrap();
    let layer = s.commit_terrain_import(prepared, "Relief").unwrap();
    let id = add(&mut s, &layer.id);
    let revision = s.revision();
    assert!(
        s.snapshot_scene_surface(&id, None, revision, TerrainReadControl::new(1).unwrap())
            .is_err()
    );
    let control = read_control();
    let captured = s
        .snapshot_scene_surface(&id, None, revision, control.clone())
        .unwrap();
    let job = captured.job_id().clone();
    assert!(s.cancel_job(job.as_str()).unwrap());
    assert!(captured.prepare().is_err());
    assert_eq!(control.used_bytes(), 0);
    let prepared = s
        .snapshot_scene_surface(&id, None, revision, read_control())
        .unwrap()
        .prepare()
        .unwrap();
    s.rename_terrain_scene(&id, "Changed", revision).unwrap();
    assert!(matches!(
        s.finish_scene_surface(prepared),
        Err(SessionError::StaleRevision { .. })
    ));
    let before = s.project().clone();
    let prepared = s
        .snapshot_scene_surface(&id, None, s.revision(), read_control())
        .unwrap()
        .prepare()
        .unwrap();
    fs::write(path, b"replacement").unwrap();
    assert!(s.finish_scene_surface(prepared).is_err());
    assert!(s.inspect_scene_surface(&id, None, s.revision()).is_err());
    assert_eq!(s.project(), &before);
}

#[test]
fn unverified_datum_can_be_inspected_in_isolation_but_never_combined() {
    let (_dir, mut s, layer) = terrain_session();
    add(&mut s, &layer);
    let mut scene = s.project().scenes[0].clone();
    assert_eq!(datum(&scene).unwrap(), None);
    scene.surface.sources.push(scene.surface.sources[0].clone());
    assert!(datum(&scene).is_err());
    scene.surface.sources[0].vertical_reference = VerticalReference::Named {
        name: "NAVD88".into(),
    };
    scene.surface.sources[1].vertical_reference = VerticalReference::Named {
        name: "EGM96".into(),
    };
    assert!(datum(&scene).is_err());
    scene.surface.sources[1].vertical_reference = VerticalReference::Named {
        name: "NAVD88".into(),
    };
    assert_eq!(datum(&scene).unwrap().as_deref(), Some("NAVD88"));
}
