use super::*;
use crate::command::History;
use crate::terrain::TerrainDocument;
use crate::{Layer, package};
use serde_json::json;

// A committed, prepared source descriptor with real grid precision and
// manifest identities. No source files or GDAL installation are required.
pub(super) fn prepared() -> (Project, LayerId) {
    let document = serde_json::from_str(include_str!(
        "../../../../../testdata/terrain/local-illumination/recipes/source-document.json"
    ))
    .unwrap();
    let mut project = Project::new("Guide");
    let layer = Layer::new("Mattertal", LayerKind::Terrain { document });
    let id = layer.id;
    project.layers.push(Layer::group("Relief", vec![layer]));
    (project, id)
}

fn terrain(project: &mut Project, layer: LayerId) -> &mut TerrainDocument {
    let LayerKind::Terrain { document } = &mut project.layer_mut(layer).unwrap().kind else {
        unreachable!()
    };
    document
}

fn scene(project: &Project, layer: LayerId) -> Scene {
    Scene::new(project, layer, "Valley".into(), None, 25_000.).unwrap()
}

#[test]
fn create_rename_undo_redo_and_offline_reopen_preserve_identity_without_pages() {
    let (mut p, layer) = prepared();
    let original = p.clone();
    let scene = scene(&p, layer);
    let id = scene.id;
    assert_eq!(id.to_string().parse::<SceneId>().unwrap(), id);
    assert_eq!(scene.crop, scene.surface.grid.extent().unwrap());
    assert_eq!(scene.project_crs, p.crs);
    assert_eq!(scene.surface.grid.crs, Crs::Epsg { code: 2056 });
    assert_eq!(scene.surface.sources[0].vertical_unit, VerticalUnit::Metres);
    let mut history = History::new();
    history
        .execute(&mut p, Box::new(CreateScene::new(scene.clone())))
        .unwrap();
    assert_eq!(p.schema_version, 32);
    history
        .execute(
            &mut p,
            Box::new(RenameScene::new(id, "View from the east".into())),
        )
        .unwrap();
    let renamed = p.scene(id).unwrap().clone();
    assert_eq!(renamed.name, "View from the east");
    assert_eq!(renamed.revision, 2);
    assert_eq!(renamed.surface, scene.surface);
    history.undo(&mut p).unwrap();
    assert_eq!(p.scene(id), Some(&scene));
    history.undo(&mut p).unwrap();
    assert_eq!(
        Project {
            revision: original.revision,
            ..p.clone()
        },
        original
    );
    history.redo(&mut p).unwrap();
    history.redo(&mut p).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("Guide.bcarto");
    let manifest = package::save(&p, &copy).unwrap();
    assert_eq!(manifest.schema_version, 32);
    let back = package::load(&copy).unwrap();
    assert_eq!(back, p);
    assert_eq!(back.scene(id), Some(&renamed));
    assert!(renamed.surface.is_current(&back));
    assert!(back.pages.is_empty());
    assert_eq!(back.layers, original.layers);
    assert_eq!(back.view, original.view);
}

#[test]
fn legacy_and_new_reader_gates_agree_with_generated_schema() {
    let (mut p, layer) = prepared();
    let original = p.to_json().unwrap();
    assert!(!original.contains("\"scenes\""));
    assert_eq!(
        Project::from_json(&original).unwrap().to_json().unwrap(),
        original
    );
    let validator = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    assert!(validator.is_valid(&serde_json::to_value(&p).unwrap()));
    for declaration in [json!(null), json!([])] {
        let mut legacy = serde_json::to_value(&p).unwrap();
        legacy["scenes"] = declaration;
        assert!(!validator.is_valid(&legacy));
        assert!(Project::from_json(&legacy.to_string()).is_err());
    }
    CreateScene::new(scene(&p, layer)).apply(&mut p).unwrap();
    let value = serde_json::to_value(&p).unwrap();
    assert!(validator.is_valid(&value));
    let scene_json = value["scenes"].to_string();
    assert!(!scene_json.contains("assets/"));
    assert!(!scene_json.contains("https:"));
    for (pointer, bad) in [
        ("/schema_version", json!(31)),
        ("/schema_version", json!(33)),
        ("/scenes", json!([])),
        ("/scenes", json!(null)),
        ("/scenes/0/revision", json!(0)),
        ("/scenes/0/style_scale_denominator", json!(0)),
        ("/scenes/0/surface/generation", json!("invalid")),
    ] {
        let mut invalid = value.clone();
        *invalid.pointer_mut(pointer).unwrap() = bad;
        assert!(!validator.is_valid(&invalid), "{pointer}");
        assert!(
            Project::from_json(&invalid.to_string()).is_err(),
            "{pointer}"
        );
    }
    let mut extra = value;
    extra["scenes"][0]["future"] = json!(true);
    assert!(!validator.is_valid(&extra));
    assert!(Project::from_json(&extra.to_string()).is_err());
}

#[test]
fn invalid_edits_never_mutate_or_overwrite_the_package() {
    let (mut p, layer) = prepared();
    let scene = scene(&p, layer);
    let full = scene.crop;
    for crop in [
        Bbox {
            min_x: f64::NAN,
            ..full
        },
        Bbox {
            min_x: full.max_x,
            ..full
        },
        Bbox {
            min_y: full.max_y + 1.,
            ..full
        },
        Bbox {
            max_y: full.max_y + 1.,
            ..full
        },
    ] {
        assert!(Scene::new(&p, layer, "Test".into(), Some(crop), 1.).is_err());
    }
    for scale in [-1., 0., f64::INFINITY, f64::NAN] {
        assert!(Scene::new(&p, layer, "Test".into(), None, scale).is_err());
    }
    CreateScene::new(scene.clone()).apply(&mut p).unwrap();
    let before = p.clone();
    for name in ["", " ", "a\nb", &"a".repeat(257), &scene.name] {
        assert!(
            RenameScene::new(scene.id, name.into())
                .apply(&mut p)
                .is_err()
        );
    }
    assert!(CreateScene::new(scene.clone()).apply(&mut p).is_err());
    assert_eq!(p, before);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Original.bcarto");
    package::save(&p, &path).unwrap();
    let mut malformed = serde_json::to_value(&p).unwrap();
    malformed["scenes"][0]["crop"]["min_x"] = json!(full.max_x);
    assert!(Project::from_json(&malformed.to_string()).is_err());
    let mut duplicate = serde_json::to_value(&p).unwrap();
    duplicate["scenes"]
        .as_array_mut()
        .unwrap()
        .push(json!(scene));
    assert!(Project::from_json(&duplicate.to_string()).is_err());
    p.scenes.push(scene);
    assert!(package::save(&p, &path).is_err());
    assert_eq!(package::load(&path).unwrap(), before);
}

#[test]
fn binding_tracks_physical_edits_but_never_retargets_or_loses_a_missing_layer() {
    let (mut p, layer) = prepared();
    let scene = scene(&p, layer);
    let mut create = CreateScene::new(scene.clone());
    p.layers[0].locked = true;
    assert!(create.apply(&mut p).is_err());
    p.layers[0].locked = false;
    p.layer_mut(layer).unwrap().name = "Renamed layer".into();
    terrain(&mut p, layer).map_scale_denominator = Some(50_000.);
    assert!(scene.surface.is_current(&p));
    terrain(&mut p, layer).sources[0].band.offset = 20.;
    assert!(!scene.surface.is_current(&p));
    assert!(create.apply(&mut p).is_err());
    assert!(p.scenes.is_empty());
    terrain(&mut p, layer).sources[0].band.offset = 0.;
    create.apply(&mut p).unwrap();
    let removed = p.detach(layer).unwrap();
    assert!(!scene.surface.is_current(&p));
    let reopened = Project::from_json(&p.to_json().unwrap()).unwrap();
    assert_eq!(reopened.scene(scene.id), Some(&scene));
    p.attach(None, 0, removed).unwrap();
    assert!(scene.surface.is_current(&p));
    terrain(&mut p, layer).sources[0].preparation = None;
    assert!(SurfaceBinding::from_layer(&p, layer).is_err());
    assert!(SurfaceBinding::from_layer(&p, LayerId::new()).is_err());
}

#[test]
fn multi_source_identity_preserves_order_and_rejects_duplicate_ids() {
    let (mut p, layer) = prepared();
    let d = terrain(&mut p, layer);
    let mut other = d.sources[0].clone();
    other.id = TerrainSourceId::new();
    d.sources.push(other);
    let scene = scene(&p, layer);
    let d = terrain(&mut p, layer);
    d.sources.reverse();
    assert!(!scene.surface.is_current(&p));
    let mut invalid = scene.clone();
    invalid.surface.sources[0].id = invalid.surface.sources[1].id;
    p.scenes.push(invalid);
    p.refresh_schema_version();
    assert!(p.to_json().is_err());
}

#[test]
fn explicit_feature_identity_order_reopen_and_history_are_scene_local() {
    use crate::scene_feature::*;
    use crate::{Crs, VectorSource, VectorStyle};
    let (mut p, terrain) = prepared();
    let source = Layer::new(
        "Peaks",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "summits".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    let layer = source.id;
    p.layers.push(source);
    let scene = scene(&p, terrain);
    CreateScene::new(scene.clone()).apply(&mut p).unwrap();
    let original = p.clone();
    let feature = SceneFeature {
        id: uuid::Uuid::new_v4(),
        layer,
        key_column: "stable_id".into(),
        key: "grand".into(),
        geometry_hash: "a".repeat(64),
        source_version: "b".repeat(64),
        role: SceneRole::Marker,
        height: SceneHeight::Relative { metres: 11. },
        style_scale_denominator: 25_000.,
        visible: true,
        suppressed: false,
        anchor: [scene.crop.min_x, scene.crop.max_y],
    };
    let mut history = History::new();
    history
        .execute(
            &mut p,
            Box::new(SetSceneFeatures::new(&scene, vec![feature.clone()])),
        )
        .unwrap();
    assert_eq!(p.schema_version, 35);
    assert_eq!(p.layers, original.layers);
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
    let schema = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    let mut value = serde_json::to_value(&p).unwrap();
    assert!(schema.is_valid(&value));
    value["schema_version"] = json!(34);
    assert!(!schema.is_valid(&value));
    assert!(Project::from_json(&value.to_string()).is_err());
    history.undo(&mut p).unwrap();
    assert_eq!(p.scenes, original.scenes);
    assert_eq!(p.schema_version, 32);
    history.redo(&mut p).unwrap();
    assert_eq!(p.scenes[0].features, vec![feature]);
    assert!(validate_key("ROWID", "2").is_err());
    assert!(serde_json::from_value::<SceneHeight>(json!({"mode":"bridge"})).is_err());
    assert!(serde_json::from_value::<SceneHeight>(json!({"mode":"relative","feet":1})).is_err());
}
