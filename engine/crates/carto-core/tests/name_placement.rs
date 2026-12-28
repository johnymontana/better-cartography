//! Exercise the two proposed rules at adjacent representable denominators.
use carto_core::VectorStyle;
use serde_json::{Value, json};

#[test]
fn regional_rules_meet_at_one_inclusive_endpoint() {
    let script: Value = serde_json::from_str(include_str!(
        "../../../../evals/skills/mocks/sk1108a-regions.mock.json"
    ))
    .unwrap();
    let request = &script["script"].as_array().unwrap().last().unwrap()[0]["arguments"];
    let patch = &request["steps"][0]["arguments"]["patch"];
    let style: VectorStyle = serde_json::from_value(json!({
        "rules": [patch[0]["value"], patch[1]["value"]]
    }))
    .unwrap();
    style.validate().unwrap();
    let split = 25000_f64;
    let active = |scale| {
        style
            .rules
            .iter()
            .filter(|rule| rule.applies_at(scale))
            .map(|rule| rule.name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(active(split.next_down()), ["Detail"]);
    assert_eq!(active(split), ["Detail"]);
    assert_eq!(active(split.next_up()), ["Overview"]);
}
