//! Fixed Catalog recipe inputs and independent expectations for each host.
//! The map fixture covers the same small Tetons area as the recipe smoke test.

use serde_json::{Value, json};

pub const EXTENT: [f64; 4] = [-110.85, 43.65, -110.65, 43.85];

pub fn check_presets(mut preview: impl FnMut(Value) -> Value) {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../../testdata/recipe-examples/presets.json"
    ))
    .unwrap();
    for case in cases {
        let request = json!({"recipe_id":case["recipe_id"],"area":{"kind":"map_extent"},
                              "choices":case["choices"], "keep_completed":false});
        let plan = preview(request);
        assert_eq!(plan["recipe_id"], case["recipe_id"]);
        assert_eq!(plan["scale_denominator"], case["scale"]);
        let roles = plan["roles"].as_array().unwrap();
        let names: Vec<_> = roles.iter().map(|r| &r["role"]).collect();
        let required: Vec<_> = roles
            .iter()
            .filter(|r| r["required"] == true)
            .map(|r| &r["role"])
            .collect();
        let missing: Vec<_> = plan["missing_roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| &m["role"])
            .collect();
        assert_eq!(json!(names), case["roles"]);
        assert_eq!(json!(required), case["required"]);
        assert_eq!(json!(missing), case["missing"], "{}", plan["missing_roles"]);
        assert_eq!(plan["total_download_bytes"]["value"], case["bytes"]);
        if case["bytes"].is_null() {
            assert!(plan["total_download_bytes"]["reason"].is_string());
        }
        assert_eq!(plan["acquirable"], missing.is_empty());
    }
}
