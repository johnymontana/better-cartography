//! #1546 branch-only Reader probe. From engine/ with audited PROJ 9.8.1:
//! cargo test --workspace --lib -- --ignored --nocapture s7_tap_parity
use super::{MapExportControl, MapExportFormat, MapExportOptions};
use crate::{ExportSize, RasterFormat, Session};

fn measure(session: &Session, name: &str, width: u32, height: u32) {
    let control = MapExportControl::new().unwrap();
    let options = MapExportOptions {
        size: ExportSize::Pixels {
            width: width * 12,
            height: height * 12,
            dpi: 864.,
        },
        extent: None,
        format: MapExportFormat::Raster {
            format: RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: false,
        },
        terrain_layer: None,
    };
    let prepared = session
        .capture_map_export(options, &control)
        .unwrap()
        .prepare()
        .unwrap();
    let job = session.finish_map_export(prepared).unwrap();
    println!("S7 {name} warnings={:?}", job.warnings());
    carto_render::feature_pick::s7::measure(
        name,
        job.display_list(),
        session.project(),
        width as i32,
        height as i32,
    );
}

#[test]
#[ignore = "R04 local measurements with the Tetons sample and pinned Natural Earth vector data"]
fn s7_tap_parity() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut world = Session::new("Natural Earth");
    let input = root.join("testdata/natural-earth/ne_110m_admin_0_countries.geojson");
    world.import_vector(&input, None).unwrap();
    // Labelling the full country polygons exceeds the existing export
    // admission budget. Keep them all as marks and label every 12th city.
    let dir = tempfile::tempdir().unwrap();
    let places = root.join("testdata/natural-earth/ne_110m_populated_places.geojson");
    let mut cities: serde_json::Value =
        serde_json::from_slice(&std::fs::read(places).unwrap()).unwrap();
    let selected: Vec<_> = cities["features"]
        .as_array()
        .unwrap()
        .iter()
        .step_by(12)
        .cloned()
        .collect();
    cities["features"] = selected.into();
    let input = dir.path().join("cities.geojson");
    std::fs::write(&input, serde_json::to_vec(&cities).unwrap()).unwrap();
    let id = world.import_vector(&input, None).unwrap().id;
    world.set_crs("EPSG:8857").unwrap();
    // Avoid adding a second label to the library style selected at import.
    let mut style = serde_json::to_value(carto_core::VectorStyle::default_point()).unwrap();
    style["rules"][0]["symbol"]["layers"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"type":"label","text":{"sql":"NAME"},"size":9}));
    world.set_style_json(&id, &style.to_string()).unwrap();
    measure(&world, "NaturalEarth", 978, 476);
    drop(world);
    let package = root.join("app/build/SampleResources/Samples/Tetons.bcarto");
    let tetons = Session::open_package(&package).unwrap();
    measure(&tetons, "Tetons", 751, 998);
}
