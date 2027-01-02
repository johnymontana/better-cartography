use super::*;
use crate::{
    capabilities::conformance::assert_inspect_matches,
    invoke::{InvokeRequest, Outcome},
    terrain::test_support::terrain_session,
};
use carto_core::{Color, Crs, Layer, VectorStyle};
use carto_data::{Database, Property, style_query::probe_rule};
use serde_json::json;

#[test]
fn scene_feature_snapshot_charges_repeated_styles_before_cloning() {
    let (_dir, mut s, terrain) = terrain_session();
    let db = Database::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE peaks(code VARCHAR, geom GEOMETRY('EPSG:2056'));
         INSERT INTO peaks VALUES ('A', ST_Point(2600050,1199950)),
                                  ('B', ST_Point(2600020,1199920)),
                                  ('C', ST_Point(2600080,1199930));",
    )
    .unwrap();
    s.data.set(db.try_clone().unwrap());
    s.db = Some(db);
    let mut style = VectorStyle::default();
    let mut rule = probe_rule(None, None);
    // Two owned copies fit the metadata allowance. The third exceeds it
    // despite the three selected points being well below the vertex limit.
    rule.name = "x".repeat(768 * 1024);
    style.rules.push(rule);
    let source = Layer::new(
        "Peaks",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "peaks".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style,
            label_overrides: Default::default(),
        },
    );
    let layer_id = source.id.to_string();
    s.project.layers.push(source);
    let id = s
        .create_terrain_scene(&terrain, "Guide", None, None, s.revision())
        .unwrap()
        .scene_id;
    for key in ["A", "B", "C"] {
        let edit = SceneFeatureEdit::Add {
            layer_id: layer_id.clone(),
            key_column: "code".into(),
            key: key.into(),
            height: SceneHeight::Ground,
        };
        assert!(s.edit_scene_feature(&id, edit, s.revision()).unwrap());
    }
    let before = s.scene_features(&id).unwrap();
    let error = s
        .inspect_scene_surface(&id, None, before.revision)
        .unwrap_err();
    assert!(
        error.to_string().contains("Scene feature metadata"),
        "{error}"
    );
    assert_eq!(s.revision(), before.revision);
    let hide = SceneFeatureEdit::Visible {
        feature_id: before.features[2].id.to_string(),
        visible: false,
    };
    assert!(s.edit_scene_feature(&id, hide, before.revision).unwrap());
    let grid = s.inspect_scene_surface(&id, None, s.revision()).unwrap();
    assert_eq!(grid.features.len(), 2);
}

#[test]
fn scene_features_reject_ambiguous_keys_and_retain_identity() {
    let (_dir, mut s, terrain) = terrain_session();
    let db = Database::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE peaks(code VARCHAR, bridge BOOLEAN, geom GEOMETRY('EPSG:2056'));
        INSERT INTO peaks VALUES
        ('A',false,ST_Point(2600050,1199950)),
        ('B',false,ST_Point(2600020,1199920)),
        ('B',false,ST_Point(2600021,1199921)),
        ('C',true,ST_Point(2600080,1199930));",
    )
    .unwrap();
    s.data.set(db.try_clone().unwrap());
    s.db = Some(db);
    let mut style = VectorStyle::default();
    style.rules.push(probe_rule(
        None,
        Some((
            Property::MarkerFill,
            "CASE WHEN code='A' THEN '#c81242' ELSE '#cccccc' END",
        )),
    ));
    let source = Layer::new(
        "Peaks",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "peaks".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style,
            label_overrides: Default::default(),
        },
    );
    let layer = source.id.to_string();
    s.project.layers.push(source);
    let id = s
        .create_terrain_scene(&terrain, "Guide", None, None, s.revision())
        .unwrap()
        .scene_id;
    s.take_change_events();
    let before = s.project.layers.clone();
    let catalog = s.scene_features(&id).unwrap();
    assert!(catalog.features.is_empty());
    assert_inspect_matches(
        &mut s,
        "terrain.scene.list_features",
        json!({"scene_id":id}),
        json!(catalog),
    );
    for key in ["missing", "B", "C"] {
        let add = SceneFeatureEdit::Add {
            layer_id: layer.clone(),
            key_column: "code".into(),
            key: key.into(),
            height: SceneHeight::Ground,
        };
        assert!(s.edit_scene_feature(&id, add, catalog.revision).is_err());
        assert_eq!(s.revision(), catalog.revision);
    }
    let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let request = InvokeRequest::new(
        "terrain.scene.set_feature",
        json!({"scene_id":id,"expected_revision":catalog.revision,
        "edit":{"action":"add","layer_id":layer,"key_column":"code","key":"A","height":{"mode":"relative","metres":15.}}}),
    );
    let result = s.invoke_agent_controlled(&control, request.clone());
    assert!(matches!(result, Outcome::Success { .. }), "{result:?}");
    assert!(matches!(
        s.invoke_agent_controlled(&control, request),
        Outcome::StaleRevision { .. }
    ));
    let f = s.scene_features(&id).unwrap().features.remove(0);
    assert_eq!(f.anchor, [2600050., 1199950.]);
    let grid = s.inspect_scene_surface(&id, None, s.revision()).unwrap();
    assert_eq!(grid.features[0].color, Color::rgb(200, 18, 66));
    assert_eq!(grid.features[0].feature_id, f.id);
    s.edit_scene_feature(
        &id,
        SceneFeatureEdit::Visible {
            feature_id: f.id.to_string(),
            visible: false,
        },
        s.revision(),
    )
    .unwrap();
    assert!(
        s.inspect_scene_surface(&id, None, s.revision())
            .unwrap()
            .features
            .is_empty()
    );
    assert_eq!(s.project.layers, before);
    s.undo().unwrap();
    assert_eq!(s.scene_features(&id).unwrap().features[0], f);
    s.db.as_ref()
        .unwrap()
        .execute_batch("UPDATE peaks SET geom=ST_Point(2600000,1199920) WHERE code='A'")
        .unwrap();
    assert!(s.inspect_scene_surface(&id, None, s.revision()).is_err());
    assert_eq!(s.scene_features(&id).unwrap().features[0], f);
}
