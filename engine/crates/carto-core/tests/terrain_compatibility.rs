//! Public-entry regressions independent of the terrain implementation's helpers.
use carto_core::command::{AddLayer, History};
use carto_core::terrain::{LegacyTerrainNode, LegacyTerrainPipeline, TerrainDocument};
use carto_core::{
    BASE_SCHEMA_VERSION, Crs, Layer, LayerKind, Project, RasterSource, VectorSource, VectorStyle,
};
use serde_json::{Value, json};

fn legacy_project(source: Value) -> Value {
    json!({
        "schema_version": 1, "name":"Legacy mixed project",
        "crs":{"kind":"epsg","code":3857},
        "view":{"extent":{"min_x":0.0,"min_y":0.0,"max_x":100.0,"max_y":100.0},"rotation_deg":0.0},
        "layers":[{
            "id":"00000000-0000-4000-8000-000000000001","name":"Nested","visible":true,"opacity":1.0,
            "type":"group","children":[{
                "id":"00000000-0000-4000-8000-000000000002","name":"Legacy relief","visible":true,"opacity":0.7,
                "type":"terrain","source":source,
                "pipeline":{"nodes":[{"type":"generalize","radius_px":1.0},
                    {"type":"hillshade","azimuth_deg":315.0,"altitude_deg":45.0,"z_factor":1.0}]}
            }]
        }]
    })
}

#[test]
fn all_project_deserialization_paths_migrate_nested_legacy_sources_identically() {
    let temp = tempfile::tempdir().unwrap();
    for source in [
        json!({"path":"missing-relative-dem.tif"}),
        json!({"path":"https://example.test/legacy-dem.tif"}),
        json!({"url":"https://example.test/{z}/{x}/{y}.png","attribution":"Original tiles"}),
        json!({"path_or_url":"missing-relief.pmtiles","attribution":"Original archive"}),
    ] {
        let old = legacy_project(source.clone());
        let text = old.to_string();
        let direct: Project = serde_json::from_value(old).unwrap();
        let native = Project::from_json(&text).unwrap();
        std::fs::write(temp.path().join("project.json"), &text).unwrap();
        let package = carto_core::package::load(temp.path()).unwrap();
        // Each load of a file from before schema 5 assigns a fresh identity.
        assert_ne!(direct.document_id, native.document_id);
        assert_eq!((native.revision, native.parent_document_id), (0, None));
        let id = native.document_id;
        assert_eq!(
            Project {
                document_id: id,
                ..direct
            },
            native
        );
        assert_eq!(
            Project {
                document_id: id,
                ..package
            },
            native
        );
        assert_eq!(native.schema_version, BASE_SCHEMA_VERSION);
        assert_eq!(BASE_SCHEMA_VERSION, 6);
        let current = serde_json::to_value(&native).unwrap();
        let layer = &current["layers"][0]["children"][0];
        assert!((layer["opacity"].as_f64().unwrap() - 0.7).abs() < 1e-6);
        assert!(layer.get("source").is_none());
        assert!(layer.get("pipeline").is_none());
        let saved_source = &layer["document"]["sources"][0]["location"]["source"];
        // Defaulted XYZ fields may be made explicit, but its interpretation and
        // attribution must remain the exact legacy RasterSource value.
        assert_eq!(
            serde_json::from_value::<RasterSource>(saved_source.clone()).unwrap(),
            serde_json::from_value::<RasterSource>(source).unwrap()
        );
        assert_eq!(
            Project::from_json(&native.to_json().unwrap()).unwrap(),
            native
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("project.json")).unwrap(),
            text,
            "reading a legacy package must not rewrite it"
        );
    }
}

#[test]
fn future_zero_and_malformed_versions_fail_every_project_entry() {
    let temp = tempfile::tempdir().unwrap();
    for version in [
        json!(999),
        json!(0),
        json!(-1),
        json!(1.5),
        json!("2"),
        Value::Null,
    ] {
        let mut old = legacy_project(json!({"path":"dem.tif"}));
        old["schema_version"] = version;
        let text = old.to_string();
        assert!(Project::from_json(&text).is_err());
        assert!(serde_json::from_value::<Project>(old).is_err());
        std::fs::write(temp.path().join("project.json"), &text).unwrap();
        assert!(carto_core::package::load(temp.path()).is_err());
        assert_eq!(
            std::fs::read_to_string(temp.path().join("project.json")).unwrap(),
            text
        );
    }
    let mut unsupported_inner = legacy_project(json!({"path":"dem.tif"}));
    unsupported_inner["layers"][0]["children"][0]["pipeline"]["version"] = json!(999);
    let mut mixed = legacy_project(json!({"path":"dem.tif"}));
    mixed["layers"][0]["children"][0]["document"] =
        serde_json::to_value(TerrainDocument::from_legacy(
            RasterSource::File {
                path: "another.tif".into(),
                managed: None,
            },
            LegacyTerrainPipeline::classic(),
        ))
        .unwrap();
    for invalid in [unsupported_inner, mixed] {
        let text = invalid.to_string();
        assert!(Project::from_json(&text).is_err());
        assert!(serde_json::from_value::<Project>(invalid).is_err());
        std::fs::write(temp.path().join("project.json"), &text).unwrap();
        assert!(carto_core::package::load(temp.path()).is_err());
        assert_eq!(
            std::fs::read_to_string(temp.path().join("project.json")).unwrap(),
            text
        );
    }
}

#[test]
fn migration_preserves_nonterrain_defaults_labels_and_source_kinds() {
    let mut p = Project::new("Non terrain baseline");
    let mut vector = Layer::vector(
        "Places",
        VectorSource::Table {
            table: "places".into(),
            geometry_column: "geom".into(),
            crs: Crs::WGS84,
            derived: None,
        },
        VectorStyle::default_point(),
    );
    if let LayerKind::Vector {
        label_overrides, ..
    } = &mut vector.kind
    {
        label_overrides.insert(
            42,
            carto_core::LabelOverride {
                text: Some("Retained".into()),
                hidden: true,
                ..Default::default()
            },
        );
    }
    p.layers.push(vector);
    p.layers.push(Layer::new(
        "Old raster",
        LayerKind::Raster {
            source: RasterSource::File {
                path: "relative-image.tif".into(),
                managed: None,
            },
            style: Default::default(),
        },
    ));
    let mut old = serde_json::to_value(&p).unwrap();
    old["schema_version"] = json!(1);
    old.as_object_mut().unwrap().remove("terrain_presets");
    old.as_object_mut().unwrap().remove("document_id");
    old.as_object_mut().unwrap().remove("revision");
    old.as_object_mut().unwrap().remove("pages");
    old["layers"][1].as_object_mut().unwrap().remove("style");
    let back = Project::from_json(&old.to_string()).unwrap();
    let back = Project {
        document_id: p.document_id,
        ..back
    };
    assert_eq!(back, p);
    let current = serde_json::to_value(back).unwrap();
    assert_eq!(
        current["layers"][0]["label_overrides"]["42"]["text"],
        "Retained"
    );
}

#[test]
fn invalid_typed_terrain_cannot_be_added_or_written_over_a_valid_package() {
    let temp = tempfile::tempdir().unwrap();
    let mut project = Project::new("Unchanged");
    carto_core::package::save(&project, temp.path()).unwrap();
    let project_bytes = std::fs::read(temp.path().join("project.json")).unwrap();
    let manifest_bytes = std::fs::read(temp.path().join("manifest.json")).unwrap();
    let mut document = TerrainDocument::from_legacy(
        RasterSource::File {
            path: "missing.tif".into(),
            managed: None,
        },
        LegacyTerrainPipeline::classic(),
    );
    document.version = 999;
    let invalid = Layer::group(
        "Invalid nested terrain",
        vec![Layer::new("Terrain", LayerKind::Terrain { document })],
    );
    let mut history = History::new();
    history
        .execute(
            &mut project,
            Box::new(AddLayer {
                layer: Layer::group("Temporary", vec![]),
                index: None,
            }),
        )
        .unwrap();
    history.undo(&mut project).unwrap();
    let before = project.clone();
    assert!(
        history
            .execute(
                &mut project,
                Box::new(AddLayer {
                    layer: invalid.clone(),
                    index: None
                })
            )
            .is_err()
    );
    assert_eq!(project, before);
    assert!(!history.can_undo());
    assert!(
        history.can_redo(),
        "invalid command must not erase a previous redo"
    );
    project.layers.push(invalid);
    assert!(project.to_json().is_err());
    assert!(serde_json::to_value(&project).is_err());
    assert!(carto_core::package::save(&project, temp.path()).is_err());
    assert_eq!(
        std::fs::read(temp.path().join("project.json")).unwrap(),
        project_bytes
    );
    assert_eq!(
        std::fs::read(temp.path().join("manifest.json")).unwrap(),
        manifest_bytes
    );
}

#[test]
fn current_project_refuses_an_incomplete_new_document_and_future_inner_version() {
    let p: Project = serde_json::from_value(legacy_project(json!({"path":"dem.tif"}))).unwrap();
    let mut missing_legacy = serde_json::to_value(&p).unwrap();
    missing_legacy["layers"][0]["children"][0]["document"]["legacy"] = Value::Null;
    assert!(Project::from_json(&missing_legacy.to_string()).is_err());
    let mut future = serde_json::to_value(&p).unwrap();
    future["layers"][0]["children"][0]["document"]["pipeline"]["version"] = json!(999);
    assert!(Project::from_json(&future.to_string()).is_err());
}

#[test]
fn typed_nonfinite_parameters_cannot_turn_into_json_null_or_touch_a_package() {
    let temp = tempfile::tempdir().unwrap();
    let original = Project::new("Finite saved project");
    carto_core::package::save(&original, temp.path()).unwrap();
    let project_bytes = std::fs::read(temp.path().join("project.json")).unwrap();
    let manifest_bytes = std::fs::read(temp.path().join("manifest.json")).unwrap();
    for radius_px in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let document = TerrainDocument::from_legacy(
            RasterSource::File {
                path: "missing.tif".into(),
                managed: None,
            },
            LegacyTerrainPipeline {
                nodes: vec![LegacyTerrainNode::Generalize { radius_px }],
            },
        );
        let mut invalid = original.clone();
        invalid.layers.push(Layer::new(
            "Invalid numeric terrain",
            LayerKind::Terrain { document },
        ));
        assert!(invalid.to_json().is_err());
        assert!(serde_json::to_value(&invalid).is_err());
        assert!(carto_core::package::save(&invalid, temp.path()).is_err());
        assert_eq!(
            std::fs::read(temp.path().join("project.json")).unwrap(),
            project_bytes
        );
        assert_eq!(
            std::fs::read(temp.path().join("manifest.json")).unwrap(),
            manifest_bytes
        );
        let absent = temp.path().join("must-not-be-created.bcarto");
        assert!(carto_core::package::save(&invalid, &absent).is_err());
        assert!(!absent.exists());
    }
}
