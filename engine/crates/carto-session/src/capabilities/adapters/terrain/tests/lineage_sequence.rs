//! Actual Session/invoke integration, not inference/native UI qualification.
//! Export remains the shared #506 path, compared to its direct native API.
use super::lineage::stored;
use super::*;
use crate::map_export::{ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions};
use crate::{ExportSize, RasterFormat, TiffCompression};
use carto_core::Bbox;

fn inspect_lineage(s: &mut Session, id: &str) -> Value {
    result(call(
        s,
        "terrain.vector_lineage.get",
        json!({"layer_id":id}),
    ))["lineage"]
        .clone()
}
fn fresh_id(s: &mut Session, name: &str) -> String {
    let rows = result(call(s, "layer.tree.list", json!({})));
    let matches: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["name"] == name)
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "resolve the current persisted layer, never an index/guessed ID"
    );
    matches[0]["id"].as_str().unwrap().to_owned()
}
fn raster(path: &Path) -> (Vec<Vec<u16>>, [f64; 6], String, gdal::raster::GdalDataType) {
    let ds = gdal::Dataset::open(path).unwrap();
    let size = ds.raster_size();
    let bands = (1..=ds.raster_count())
        .map(|band| {
            ds.rasterband(band)
                .unwrap()
                .read_as::<u16>((0, 0), size, size, None)
                .unwrap()
                .data()
                .to_vec()
        })
        .collect();
    (
        bands,
        ds.geo_transform().unwrap(),
        ds.projection(),
        ds.rasterband(1).unwrap().band_type(),
    )
}

#[test]
fn terrain_tool_sequence_preserves_lineage_edits_and_shared_export_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("physical.tif");
    gradient_geotiff(&source);
    let mut s = Session::new("Integrated terrain tool sequence");
    s.set_crs("EPSG:2056").unwrap();
    let imported = result(call(&mut s, "terrain.layer.import", import_args(&source)));
    let terrain = imported["layer"]["id"].as_str().unwrap().to_owned();
    let nodes = result(call(
        &mut s,
        "terrain.node.list",
        json!({"layer_id":terrain}),
    ));
    let shade = nodes[0]["id"].as_str().unwrap();
    let edited = result(call(
        &mut s,
        "terrain.node.set_parameter",
        json!({"layer_id":terrain,"node_id":shade,"key":"azimuth_deg","value":{"kind":"number","value":300.}}),
    ));
    assert_eq!(edited["operation"]["azimuth_deg"], 300.);
    result(call(
        &mut s,
        "terrain.tint.add",
        json!({"layer_id":terrain,
        "shade":{"input":"node","id":shade}, "elevation":{"input":"original_elevation"},"strength":0.6}),
    ));
    result(call(
        &mut s,
        "terrain.scale.set",
        json!({"layer_id":terrain,"map_scale_denominator":50000.}),
    ));
    let pipeline = result(call(
        &mut s,
        "terrain.pipeline.get",
        json!({"layer_id":terrain}),
    ));
    result(call(
        &mut s,
        "terrain.preset.save",
        json!({"layer_id":terrain,"name":"agent-lineage-sequence"}),
    ));
    let contour = super::lineage::generate_contours(&mut s, &terrain);
    let class = result(call(
        &mut s,
        "terrain.classes.run",
        json!({"source_layer_id":terrain,"kind":"slope","boundaries":[0.,5.,90.],"name":"Slope"}),
    ))["layer"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let before = inspect_lineage(&mut s, &contour);
    assert_eq!(before, result_json(stored(&s, &contour)).unwrap());
    result(call(
        &mut s,
        "layer.name.set",
        json!({"layer_id":contour,"name":"Deliberate contours"}),
    ));
    result(call(
        &mut s,
        "layer.opacity.set",
        json!({"layer_id":contour,"opacity":0.65}),
    ));
    result(call(
        &mut s,
        "layer.visibility.set",
        json!({"layer_id":class,"visible":false}),
    ));
    // Read settings from actual lineage and regenerate the selected derived
    // layer, not a guessed terrain ID. Change geometry before placing labels.
    let regenerated = result(call(
        &mut s,
        "terrain.contours.run",
        json!({"source_layer_id":contour,"interval_m":25.,"replace_layer_id":contour,"name":"Replacement must retain deliberate name"}),
    ));
    assert_eq!(regenerated["layer"]["id"], contour);
    assert_eq!(regenerated["layer"]["name"], "Deliberate contours");
    assert_eq!(s.layer(&contour).unwrap().opacity, 0.65);
    let refined = inspect_lineage(&mut s, &contour);
    assert_ne!(refined["fingerprint"], before["fingerprint"]);
    assert_eq!(refined["product"]["settings"]["interval"], 25.);
    s.undo().unwrap();
    assert_eq!(inspect_lineage(&mut s, &contour), before);
    s.redo().unwrap();
    assert_eq!(inspect_lineage(&mut s, &contour), refined);
    let page = result(call(
        &mut s,
        "table.page.query",
        json!({"layer_id":contour,"limit":1}),
    ));
    let feature = page["rows"][0]["feature_id"]
        .as_i64()
        .expect("actual generated feature ID");
    let label =
        json!({"text":"Deliberate label","position":[2600080.,1199920.],"rotation_deg":12.});
    result(call(
        &mut s,
        "label.override.set",
        json!({"layer_id":contour,"feature_id":feature,"override":label}),
    ));
    let labels = result(call(
        &mut s,
        "label.override.list",
        json!({"layer_id":contour}),
    ));
    let class_lineage = inspect_lineage(&mut s, &class);
    let package = dir.path().join("Integrated.bcarto");
    result(call(
        &mut s,
        "document.package.save",
        json!({"path":package}),
    ));
    let persisted = s.project_json().unwrap();
    let old_registry = s.jobs().registry_id().to_owned();
    drop(s);
    // Managed assets, rather than the import path, must support reopening and
    // exact regeneration. Reacquire all references from this new session.
    std::fs::remove_file(&source).unwrap();
    let mut s = Session::new("Fresh receiver");
    result(call(
        &mut s,
        "document.package.open",
        json!({"path":package}),
    ));
    assert_ne!(s.jobs().registry_id(), old_registry);
    assert_eq!(s.project_json().unwrap(), persisted);
    let terrain = fresh_id(&mut s, "Relief");
    let contour = fresh_id(&mut s, "Deliberate contours");
    let class = fresh_id(&mut s, "Slope");
    assert_eq!(
        result(call(
            &mut s,
            "terrain.pipeline.get",
            json!({"layer_id":terrain})
        )),
        pipeline
    );
    let presets = result(call(&mut s, "terrain.preset.list", json!({})));
    let preset = presets
        .as_array()
        .unwrap()
        .iter()
        .find(|preset| preset["id"] == "agent-lineage-sequence")
        .unwrap();
    assert_eq!(preset["pipeline"], pipeline);
    assert_eq!(
        s.terrain_document(&terrain).unwrap().map_scale_denominator,
        Some(50000.)
    );
    assert_eq!(inspect_lineage(&mut s, &contour), refined);
    assert_eq!(inspect_lineage(&mut s, &class), class_lineage);
    assert_eq!(
        result(call(
            &mut s,
            "label.override.list",
            json!({"layer_id":contour})
        )),
        labels
    );
    let actual_settings = inspect_lineage(&mut s, &contour);
    let same = result(call(
        &mut s,
        "terrain.contours.run",
        json!({"source_layer_id":contour,"interval_m":actual_settings["product"]["settings"]["interval"],"replace_layer_id":contour,"name":"Keep deliberate edits"}),
    ));
    assert_eq!(same["layer"]["id"], contour);
    assert_eq!(same["layer"]["name"], "Deliberate contours");
    assert_eq!(s.layer(&contour).unwrap().opacity, 0.65);
    assert_eq!(inspect_lineage(&mut s, &contour), actual_settings);
    assert_eq!(
        result(call(
            &mut s,
            "label.override.list",
            json!({"layer_id":contour})
        )),
        labels
    );
    assert_eq!(
        result(call(&mut s, "export.terrain.check", json!({}))),
        true
    );
    let extent = Bbox::new(2600000., 1199840., 2600160., 1200000.);
    let before_export = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    s.take_change_events();
    let mut native_controls = Vec::new();
    for (i, format) in [
        RasterFormat::Png,
        RasterFormat::Tiff {
            compression: TiffCompression::Deflate,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let leaf = i == 1;
        let bits = if leaf { 16 } else { 8 };
        let ext = if leaf { "tif" } else { "png" };
        let agent_path = dir.path().join(format!("agent-{i}.{ext}"));
        let native_path = dir.path().join(format!("native-{i}.{ext}"));
        let mut args = json!({"path":agent_path,"format":if leaf {"tiff"} else {"png"},"width":64,"height":48,"dpi":150.,"extent_mode":"custom","extent":extent,"transparent":true,"world_file":true});
        if leaf {
            args["bits"] = json!(16);
            args["compression"] = json!("deflate");
            args["terrain_layer"] = json!(terrain);
        }
        // The independent native oracle owns its own bounded read budget. The
        // actual adapter still uses production process admission and policy.
        let control = MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap());
        let prepared = s
            .capture_map_export(
                MapExportOptions {
                    size: ExportSize::Pixels {
                        width: 64,
                        height: 48,
                        dpi: 150.,
                    },
                    extent: Some(extent),
                    format: MapExportFormat::Raster {
                        format,
                        bits,
                        background: None,
                        world_file: true,
                    },
                    terrain_layer: leaf.then(|| terrain.parse().unwrap()),
                },
                &control,
            )
            .unwrap()
            .prepare()
            .unwrap();
        let native = s
            .finish_map_export(prepared)
            .unwrap()
            .run(&native_path, &mut |_| true);
        assert_eq!(native.publication.state, ExportCommitState::Committed);
        let exported = result(call(&mut s, "export.raster.run", args));
        assert_eq!(exported["commit_state"], "committed");
        let job = s.job_record(exported["job_id"].as_str().unwrap()).unwrap();
        assert_eq!(job.state, JobState::Completed);
        assert_eq!(raster(&agent_path), raster(&native_path));
        let bands = raster(&agent_path).0;
        let values: std::collections::BTreeSet<_> = bands[0].iter().copied().collect();
        assert!(
            values.len() > 1,
            "actual terrain artifact must not be blank"
        );
        for sidecar in [if leaf { "tfw" } else { "pgw" }, "prj"] {
            assert_eq!(
                std::fs::read(agent_path.with_extension(sidecar)).unwrap(),
                std::fs::read(native_path.with_extension(sidecar)).unwrap()
            );
        }
        assert!(
            s.jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
        native_controls.push(control);
    }
    assert_eq!(s.project_json().unwrap(), before_export);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert!(s.take_change_events().is_empty());
    // Prepared native sources can be cached by the live terrain document.
    // Physical export ownership must already be gone above; retained source
    // memory must also return when that document owner is actually dropped.
    drop(s);
    for control in native_controls {
        assert_eq!(control.terrain().used_bytes(), 0);
    }
}
