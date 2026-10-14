//! #613: the native JSON wrapper refuses fields the capability path refuses.

use serde_json::{Value, json};

use crate::Engine;

#[test]
fn native_full_style_json_and_invoke_refuse_unknown_nested_fields_without_committing() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("square.geojson");
    std::fs::write(&source, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#).unwrap();
    let engine = Engine::new();
    let layer = engine
        .import_vector(source.to_string_lossy().into(), None)
        .unwrap();
    let original = json!({"rules": [{"name": "gradient", "symbol": {"layers": [
        {"type": "fill", "color": "#336699", "gradient": {"kind": {"type": "linear", "angle_deg": 90},
            "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}}
    ]}}]});
    assert!(
        engine
            .set_style(layer.id.clone(), original.to_string())
            .unwrap()
    );
    let before = engine.project_json().unwrap();
    let revision = engine.revision();
    for (parent, key) in [
        ("/rules/0", "spacing"),
        ("/rules/0/symbol", "opacity"),
        ("/rules/0/symbol/layers/0", "width"),
        ("/rules/0/symbol/layers/0/gradient", "spacing"),
        ("/rules/0/symbol/layers/0/gradient/kind", "radius"),
        ("/rules/0/symbol/layers/0/gradient/stops/0", "colour"),
    ] {
        let mut document = original.clone();
        document
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), json!(2));
        let native = engine
            .set_style(layer.id.clone(), document.to_string())
            .unwrap_err();
        assert!(native.to_string().contains(key), "{parent}/{key}: {native}");
        let outcome: Value = serde_json::from_str(
            &engine
                .invoke(
                    "layer.style.set".into(),
                    json!({"layer_id": layer.id, "style": document}).to_string(),
                    None,
                    None,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(outcome["outcome"], "validation_error", "{outcome}");
        assert_eq!(
            outcome["errors"][0]["path"],
            format!("/style{parent}/{key}")
        );
        assert_eq!(outcome["errors"][0]["code"], "unknown_field");
        assert_eq!(engine.project_json().unwrap(), before);
        assert_eq!(engine.revision(), revision);
    }
}
