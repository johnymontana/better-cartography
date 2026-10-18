//! Explicit compensation for each supported step. Never infer an operation
//! from a value path or treat an unknown step as a view edit.
use super::{StepRecord, added_columns};
use crate::SessionError;
use serde_json::{Map, Value, json};

pub(super) fn inverse(step: &StepRecord) -> Result<Vec<(&'static str, Value)>, SessionError> {
    let args = step.arguments.as_object().cloned().unwrap_or_default();
    let layer_id = args.get("layer_id").cloned().unwrap_or(Value::Null);
    let before = step.before.clone();
    let one = match step.operation.as_str() {
        "data.column.add" | "data.join.apply" => {
            return Ok(added_columns(step)
                .into_iter()
                .map(|name| {
                    (
                        "data.column.remove",
                        json!({"layer_id":layer_id,"name":name}),
                    )
                })
                .collect());
        }
        "data.column.set" => {
            return Err(SessionError::Other(
                "a column-set inverse requires its retained column snapshot".into(),
            ));
        }
        "layer.style.set"
        | "style.simple.set"
        | "style.preset.apply"
        | "layer.style.set_patch"
        | "label.simple.set" => (
            "layer.style.set",
            json!({"layer_id":layer_id,"style":before}),
        ),
        "style.raster.set" => (
            "style.raster.set",
            json!({"layer_id":layer_id,"style":before}),
        ),
        "label.layer_overrides.remove" => {
            return Ok(before
                .as_object()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|(feature_id, label_override)| {
                    let feature_id = feature_id.parse::<i64>().map_or(Value::Null, Value::from);
                    (
                        "label.override.set",
                        json!({"layer_id":layer_id,"feature_id":feature_id,"override":label_override}),
                    )
                })
                .collect());
        }
        "layer.opacity.set" => (
            "layer.opacity.set",
            json!({"layer_id":layer_id,"opacity":before}),
        ),
        "layer.blend.set" => (
            "layer.blend.set",
            json!({"layer_id":layer_id,"blend":before}),
        ),
        "layer.visibility.set" => (
            "layer.visibility.set",
            json!({"layer_id":layer_id,"visible":before}),
        ),
        "layer.name.set" => ("layer.name.set", json!({"layer_id":layer_id,"name":before})),
        "layer.scale_range.set" => {
            let mut out = Map::new();
            out.insert("layer_id".into(), layer_id);
            for end in ["min_scale", "max_scale"] {
                if let Some(value) = before.get(end).filter(|value| !value.is_null()) {
                    out.insert(end.into(), value.clone());
                }
            }
            ("layer.scale_range.set", Value::Object(out))
        }
        "label.override.set" | "label.override.remove" => {
            let feature_id = args.get("feature_id").cloned().unwrap_or(Value::Null);
            if before.is_null() {
                (
                    "label.override.remove",
                    json!({"layer_id":layer_id,"feature_id":feature_id}),
                )
            } else {
                (
                    "label.override.set",
                    json!({"layer_id":layer_id,"feature_id":feature_id,"override":before}),
                )
            }
        }
        "terrain.scale.set"
        | "terrain.pipeline.set"
        | "terrain.node.set"
        | "terrain.node.set_parameter"
        | "terrain.node.set_port"
        | "terrain.node.add"
        | "terrain.node.remove"
        | "terrain.node.move"
        | "terrain.node.set_enabled"
        | "terrain.output.set"
        | "terrain.preset.apply"
        | "terrain.builtin_preset.apply" => (
            "terrain.pipeline.set",
            json!({"layer_id":layer_id,
                "pipeline":before.get("pipeline").cloned().unwrap_or(Value::Null),
                "map_scale_denominator":before.get("map_scale_denominator").cloned().unwrap_or(Value::Null)}),
        ),
        "view.extent.set" => ("view.extent.set", json!({"extent":before})),
        operation => {
            return Err(SessionError::Other(format!(
                "change-set step {operation:?} has no supported inverse; no compensation was applied"
            )));
        }
    };
    Ok(vec![one])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::STEP_ROWS;

    fn step(operation: &str) -> StepRecord {
        StepRecord {
            operation: operation.into(),
            arguments: json!({"layer_id":"target","feature_id":1}),
            layer_id: Some("target".into()),
            layer_revision: Some(1),
            path: "/view/extent".into(),
            before: json!({"1":{}}),
            after: Some(json!([{"name":"added"}])),
            column_snapshot: None,
            noop: false,
        }
    }

    #[test]
    fn every_step_row_has_an_explicit_inverse_and_only_view_reverts_to_view() {
        for operation in STEP_ROWS {
            let result = inverse(&step(operation));
            if *operation == "data.column.set" {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("retained column snapshot")
                );
            } else {
                let rows = result.unwrap_or_else(|error| panic!("{operation}: {error}"));
                assert!(!rows.is_empty(), "{operation} needs its own inverse");
                assert_eq!(
                    rows.iter().any(|(row, _)| *row == "view.extent.set"),
                    *operation == "view.extent.set",
                    "{operation}"
                );
            }
        }
    }

    #[test]
    fn unknown_rows_never_borrow_an_inverse_from_their_path_or_domain() {
        for operation in ["future.row", "terrain.future.run"] {
            for path in ["/view/extent", "/style", "/raster_style", "/labels"] {
                let mut step = step(operation);
                step.path = path.into();
                assert!(
                    inverse(&step)
                        .unwrap_err()
                        .to_string()
                        .contains("no supported inverse")
                );
            }
        }
    }
}
