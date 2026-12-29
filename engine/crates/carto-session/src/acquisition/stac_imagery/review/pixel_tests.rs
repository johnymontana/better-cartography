//! Exercise the pixel reader and Add independently on the same synthetic
//! scene. Only the test calls the private range reader on loopback. A
//! prepared Collection 1 read still requires the published HTTPS host.
use super::*;
use crate::acquisition::stac_imagery_tests as fixture;
use crate::stac::tests::{doc, serve_api};
use base64::Engine as _;
use carto_catalog::{AreaKind, CredentialRef, PlanRequest};
use carto_testkit::catalog::server::{FaultServer, Resource};
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

fn tiff<T: gdal::raster::GdalType + Copy>(
    grid: &Grid,
    side: usize,
    metres: f64,
    values: Vec<T>,
) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("band.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<T, _>(&path, side, side, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(32632).unwrap())
        .unwrap();
    ds.set_geo_transform(&[grid.origin[0], metres, 0., grid.origin[1], 0., -metres])
        .unwrap();
    let size = (side, side);
    ds.rasterband(1)
        .unwrap()
        .set_no_data_value(Some(0.))
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write((0, 0), size, &mut Buffer::new(size, values))
        .unwrap();
    ds.close().unwrap();
    std::fs::read(path).unwrap()
}

#[test]
fn sentinel_c1_mask_classes_and_preview_match_the_managed_geotiff() {
    let server = FaultServer::start();
    let base = serve_api(&server);
    let area = GeographicBounds {
        west: 10.,
        south: 50.,
        east: 10.0006,
        north: 50.0004,
    };
    let grid = composite_grid(&area, 10.).unwrap();
    let (w, h) = (grid.width, grid.height);
    assert!((4..=8).contains(&w) && (4..=8).contains(&h));
    let mut ranges = Ranges {
        cancel: Arc::new(AtomicBool::new(false)),
        requests: 0,
        bytes: 0,
    };
    let control = TerrainReadControl::new(MAX_BYTES).unwrap();
    let mut item: Value =
        serde_json::from_slice(&doc(&server, "stac/items/s2-32632.json")).unwrap();
    let classes = [4u8, 9, 6, 11, 3, 5, 7, 8, 6, 4, 2, 9, 8, 11, 10, 4];
    let mut bands = Vec::new();
    for (key, name, start) in [
        ("red", "B04", 2000u16),
        ("green", "B03", 3000),
        ("blue", "B02", 1500),
        ("scl", "SCL", 0),
    ] {
        let bytes = if key == "scl" {
            // Each mask cell must be copied to four children with no interpolation.
            tiff(&grid, 4, 20., classes.to_vec())
        } else {
            let mut values = (0..64).map(|i| start + 10 * i).collect::<Vec<_>>();
            if key == "green" {
                values[1] = 0;
            }
            tiff(&grid, 8, 10., values)
        };
        let path = format!("/stac/bands/s2-32632/{name}.tif");
        let size = bytes.len() as u64;
        let metadata = item["assets"][key].as_object_mut().unwrap();
        metadata.remove("file:checksum");
        metadata.insert("file:size".into(), size.into());
        metadata["raster:bands"][0]["spatial_resolution"] =
            if key == "scl" { 20. } else { 10. }.into();
        server.set_resource(
            &path,
            Resource::new(bytes, &format!("\"{start:04x}\""), "image/tiff"),
        );
        let asset = SceneAsset {
            key: key.into(),
            role: if key == "scl" { "info" } else { key }.into(),
            href: server.url(&path),
            media_type: None,
            band_index: 1,
            published_checksum: None,
            published_size: Some(size),
            radiometry: (key != "scl").then(|| BandRef {
                asset_key: key.into(),
                band_index: 1,
                eo_name: Some(name.into()),
                common_name: Some(key.into()),
                data_type: "uint16".into(),
                nodata: Some(0.),
                scale: 0.0001,
                offset: -0.1,
            }),
        };
        let (pixels, _) = ranges
            .window(&asset, &grid, 32632, &control)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        if key == "scl" {
            for (i, v) in pixels.iter().enumerate() {
                let parent = (i / w / 2) * 4 + (i % w / 2);
                assert_eq!(*v, f32::from(classes[parent]));
            }
        } else {
            bands.push(pixels);
        }
    }
    let (png, _) = preview(&grid, &bands, &[(0.0001, -0.1, Some(0.)); 3]).unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(png)
        .unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut rgba).unwrap();
    assert_eq!((frame.width as usize, frame.height as usize), (w, h));
    assert_eq!(&rgba[..8], &[85, 170, 43, 255, 0, 0, 0, 0]);
    let json = |v: &Value| {
        Resource::new(
            serde_json::to_vec(v).unwrap(),
            "\"abcd\"",
            "application/json",
        )
    };
    let mut collection: Value =
        serde_json::from_slice(&doc(&server, "stac/api/collection-s2.json")).unwrap();
    for key in ["red", "green", "blue"] {
        collection["item_assets"][key]["raster:bands"][0]["spatial_resolution"] = 10.0.into();
    }
    server.set_resource("/stac/api/collections/s2-fixture", json(&collection));
    server.set_resource(
        "/stac/api/collections/s2-fixture/items/s2-32632",
        json(&item),
    );
    server.set_resource(
        "/stac/api/collections/s2-fixture/items?limit=1",
        json(&serde_json::json!({"type":"FeatureCollection","features":[item],"links":[]})),
    );
    let mut session = fixture::session();
    let id = fixture::describe(&mut session, &format!("{base}/collections/s2-fixture"));
    let extent = Bbox::new(area.west, area.south, area.east, area.north);
    session.set_view_extent(extent).unwrap();
    let plan = session
        .catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: id,
            area: AreaKind::CurrentView { extent },
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: fixture::imagery(ImageryRequest {
                scenes: vec!["s2-32632".into()],
                stretch: DisplayStretch::Fixed { min: 0., max: 0.3 },
                ..Default::default()
            }),
            ogc_imagery: None,
        })
        .unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let result = fixture::run(&mut session, plan).unwrap();
    let ds = gdal::Dataset::open(fixture::composite_path(&session, &result.layer.id)).unwrap();
    assert_eq!(ds.raster_size(), (w, h));
    for channel in 0..4 {
        let actual = ds
            .rasterband(channel + 1)
            .unwrap()
            .read_band_as::<u8>()
            .unwrap();
        let expected: Vec<_> = rgba.iter().skip(channel).step_by(4).copied().collect();
        assert_eq!(actual.data(), expected, "channel {channel}");
    }
}
