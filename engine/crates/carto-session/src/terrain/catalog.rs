//! Versioned authoring defaults and typed field access. JSON is used internally
//! to address the existing serde contract; no JSON or expression editor is public.
use super::*;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerrainParameterValue {
    Number { value: f64 },
    Boolean { value: bool },
    Choice { value: String },
    Text { value: String },
    Numbers { values: Vec<f64> },
    Pairs { values: Vec<[f64; 2]> },
    Stops { values: Vec<TerrainTintStop> },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainParameter {
    pub key: String,
    pub title: String,
    pub unit: String,
    pub value: TerrainParameterValue,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub minimum_exclusive: bool,
    pub step: f64,
    pub choices: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainNodePort {
    pub key: String,
    pub title: String,
    pub value_type: TerrainValueType,
    pub optional: bool,
    pub input: Option<TerrainInput>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainPortBinding {
    pub key: String,
    pub input: TerrainInput,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainCatalogEntry {
    pub key: String,
    pub title: String,
    pub algorithm_id: String,
    pub output_type: TerrainValueType,
    pub ports: Vec<TerrainNodePort>,
    pub parameters: Vec<TerrainParameter>,
    pub needs_polygon_layer: bool,
}
#[derive(Deserialize)]
struct DefaultEntry {
    key: String,
    title: String,
    operation: TerrainOperation,
}
fn defaults() -> Result<Vec<DefaultEntry>, SessionError> {
    serde_json::from_str(include_str!("catalog-defaults-v1.json")).map_err(|e| error(e.to_string()))
}
fn encoded(node: &TerrainNode) -> Result<Value, SessionError> {
    serde_json::to_value(&node.operation).map_err(|e| error(e.to_string()))
}
pub fn terrain_operation_key(node: &TerrainNode) -> Result<String, SessionError> {
    Ok(encoded(node)?["type"]
        .as_str()
        .unwrap_or("legacy_unresolved")
        .into())
}
pub fn terrain_operation_title(node: &TerrainNode) -> Result<String, SessionError> {
    match &node.operation {
        TerrainOperation::RetouchShadeV1 { .. } => Ok("Shade retouch".into()),
        TerrainOperation::PaintedMaskV1 { .. } => Ok("Painted mask".into()),
        _ => {
            let key = terrain_operation_key(node)?;
            Ok(defaults()?
                .into_iter()
                .find(|entry| entry.key == key)
                .map_or_else(|| "Unresolved legacy operation".into(), |entry| entry.title))
        }
    }
}
fn title(key: &str) -> String {
    key.replace('_', " ")
}
fn input_type(key: &str) -> TerrainValueType {
    match key {
        "elevation" => TerrainValueType::Elevation,
        "slope" => TerrainValueType::SlopeDegrees,
        "aspect" => TerrainValueType::AspectDegrees,
        "mask" | "left" | "right" => TerrainValueType::Mask,
        "color" | "top" | "bottom" => TerrainValueType::Color,
        _ => TerrainValueType::ScalarShade,
    }
}
fn ports(
    value: &Value,
    prefix: &str,
    result: &mut Vec<TerrainNodePort>,
) -> Result<(), SessionError> {
    if let Some(object) = value.as_object() {
        for (key, value) in object {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            if value.get("input").and_then(Value::as_str).is_some()
                || (key == "mask" && value.is_null())
            {
                result.push(TerrainNodePort {
                    key: path,
                    title: title(key),
                    value_type: input_type(key),
                    optional: key == "mask"
                        && object.get("type").and_then(Value::as_str) == Some("blend_v1"),
                    input: if value.is_null() {
                        None
                    } else {
                        Some(
                            serde_json::from_value(value.clone())
                                .map_err(|e| error(e.to_string()))?,
                        )
                    },
                });
            } else if value.is_object() {
                ports(value, &path, result)?;
            } else if key == "inputs"
                && let Some(values) = value.as_array()
            {
                for (index, value) in values.iter().enumerate() {
                    ports(value, &format!("{path}.{index}"), result)?;
                }
            }
        }
    }
    Ok(())
}
pub fn terrain_node_ports(node: &TerrainNode) -> Result<Vec<TerrainNodePort>, SessionError> {
    let mut result = Vec::new();
    ports(&encoded(node)?, "", &mut result)?;
    Ok(result)
}
pub fn terrain_node_parameters(node: &TerrainNode) -> Result<Vec<TerrainParameter>, SessionError> {
    if matches!(
        node.operation,
        TerrainOperation::LegacyUnresolved { .. }
            | TerrainOperation::LegacyUnresolvedPipeline { .. }
    ) {
        return Ok(vec![]);
    }
    let value = encoded(node)?;
    let mut result = Vec::new();
    parameters(&value, "", &value, &mut result)?;
    Ok(result)
}
fn parameters(
    value: &Value,
    prefix: &str,
    root: &Value,
    result: &mut Vec<TerrainParameter>,
) -> Result<(), SessionError> {
    let Some(object) = value.as_object() else {
        return Ok(());
    };
    for (key, value) in object {
        if key == "edits"
            || key == "type"
            || key == "algorithm"
            || value.get("input").is_some()
            || (key == "mask" && value.is_null())
        {
            continue;
        }
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if key == "inputs" {
            for (index, item) in value.as_array().into_iter().flatten().enumerate() {
                parameters(item, &format!("{path}.{index}"), root, result)?;
            }
            continue;
        }
        if value.is_object() {
            parameters(value, &path, root, result)?;
            continue;
        }
        let parameter = match key.as_str() {
            "points" => TerrainParameterValue::Pairs {
                values: serde_json::from_value(value.clone()).map_err(|e| error(e.to_string()))?,
            },
            "stops" => TerrainParameterValue::Stops {
                values: serde_json::from_value(value.clone()).map_err(|e| error(e.to_string()))?,
            },
            "filter" | "layer" => TerrainParameterValue::Text {
                value: value.as_str().unwrap_or("").into(),
            },
            _ => match value {
                Value::Number(n) => TerrainParameterValue::Number {
                    value: n
                        .as_f64()
                        .ok_or_else(|| error("unrepresentable numeric field"))?,
                },
                Value::Bool(v) => TerrainParameterValue::Boolean { value: *v },
                Value::String(v) => TerrainParameterValue::Choice { value: v.clone() },
                Value::Array(_) => TerrainParameterValue::Numbers {
                    values: serde_json::from_value(value.clone())
                        .map_err(|e| error(e.to_string()))?,
                },
                _ => continue,
            },
        };
        let op = root["type"].as_str().unwrap_or("");
        let (mut minimum, mut maximum, mut exclusive, mut step) = (None, None, false, 0.1);
        let unit = if key.ends_with("_deg") {
            "degrees"
        } else if key == "curvature_scale_per_m" {
            "1/metre"
        } else if key.ends_with("_m") {
            "metres"
        } else if key == "gradient_threshold" {
            "metres/metre"
        } else if key == "scale_anchors" {
            "scale denominator"
        } else {
            ""
        };
        match key.as_str() {
            "strength" | "brightness" | "opacity" | "weight" => {
                minimum = Some(0.);
                if key != "weight" {
                    maximum = Some(1.);
                }
                step = 0.01;
            }
            "gamma" => {
                minimum = Some(0.1);
                maximum = Some(10.);
            }
            "altitude_deg" => {
                minimum = Some(0.);
                exclusive = true;
                maximum = Some(90.);
                step = 1.;
            }
            "azimuth_deg" => step = 1.,
            "max_turn_deg" => {
                minimum = Some(-45.);
                maximum = Some(45.);
                step = 1.;
            }
            "amount" => {
                minimum = Some(0.);
                maximum = Some(8.);
            }
            "directions" => {
                minimum = Some(8.);
                maximum = Some(64.);
                step = 4.;
            }
            "truncate_sigma" => {
                minimum = Some(0.);
                exclusive = true;
                maximum = Some(8.);
            }
            "sigma_m"
            | "spatial_sigma_m"
            | "range_sigma_m"
            | "diffusion_sigma_m"
            | "gradient_threshold"
            | "radius_m"
            | "curvature_scale_per_m"
            | "z_factor"
            | "sample_spacing_m" => {
                minimum = Some(0.);
                exclusive = op != "feather_mask_v1";
                if key == "radius_m" && op == "horizon_sky_view_v1" {
                    maximum = Some(10_000.);
                }
            }
            "start_deg" | "end_deg" => {
                minimum = Some(0.);
                maximum = Some(360.);
                step = 1.;
            }
            "range_deg" => {
                minimum = Some(0.);
                maximum = Some(90.);
            }
            "input_range" | "output_range" => {
                minimum = Some(0.);
                maximum = Some(1.);
            }
            "range" if op == "clamp_shade_v1" => {
                minimum = Some(0.);
                maximum = Some(1.);
            }
            _ => {}
        }
        let choices: &[&str] = match key.as_str() {
            "mode" if op == "blend_v1" => &["normal", "multiply", "screen", "overlay"],
            "mode" => &["union", "intersection", "subtract"],
            "flat" => &["exclude", "include"],
            "kind" => &["full_circle", "sector"],
            _ => &[],
        };
        result.push(TerrainParameter {
            key: path,
            title: title(key),
            unit: unit.into(),
            value: parameter,
            minimum,
            maximum,
            minimum_exclusive: exclusive,
            step,
            choices: choices.iter().map(|v| v.to_string()).collect(),
        });
    }
    Ok(())
}
fn field_mut<'a>(value: &'a mut Value, path: &str) -> Result<&'a mut Value, SessionError> {
    let mut value = value;
    for part in path.split('.') {
        value = if value.is_array() {
            value.get_mut(
                part.parse::<usize>()
                    .map_err(|_| error("invalid parameter index"))?,
            )
        } else {
            value.get_mut(part)
        }
        .ok_or_else(|| error("unknown terrain field"))?;
    }
    Ok(value)
}
fn decode_operation(mut node: TerrainNode, value: Value) -> Result<TerrainNode, SessionError> {
    node.operation = serde_json::from_value(value)
        .map_err(|e| error(format!("invalid terrain parameter: {e}")))?;
    if !node.operation.valid_parameters() {
        return Err(error(
            "terrain parameter is outside the algorithm's valid domain; preserve ordered ranges, positive physical lengths and nested horizon schedules",
        ));
    }
    Ok(node)
}
pub fn update_terrain_node_parameter(
    node: TerrainNode,
    key: &str,
    parameter: TerrainParameterValue,
) -> Result<TerrainNode, SessionError> {
    let descriptor = terrain_node_parameters(&node)?
        .into_iter()
        .find(|p| p.key == key)
        .ok_or_else(|| error("unknown or read-only terrain parameter"))?;
    if std::mem::discriminant(&descriptor.value) != std::mem::discriminant(&parameter) {
        return Err(error("terrain parameter has the wrong value type"));
    }
    let value = match parameter {
        TerrainParameterValue::Number { value } => {
            if !value.is_finite() {
                return Err(error("terrain number must be finite"));
            }
            if key.ends_with(".directions") {
                if value.fract() != 0. || !(0. ..=65535.).contains(&value) {
                    return Err(error("direction count must be an integer"));
                }
                json!(value as u16)
            } else {
                json!(value)
            }
        }
        TerrainParameterValue::Boolean { value } => json!(value),
        TerrainParameterValue::Choice { value } => {
            if !descriptor.choices.contains(&value) {
                return Err(error("unknown terrain choice"));
            }
            json!(value)
        }
        TerrainParameterValue::Text { value } => {
            if value.len() > 65_536 {
                return Err(error("terrain text exceeds its bound"));
            }
            if key == "filter" && value.is_empty() {
                Value::Null
            } else {
                json!(value)
            }
        }
        TerrainParameterValue::Numbers { values } => {
            if values.len() > 256 || values.iter().any(|v| !v.is_finite()) {
                return Err(error("invalid numeric parameter array"));
            }
            json!(values)
        }
        TerrainParameterValue::Pairs { values } => {
            if values.len() > 4096 || values.iter().flatten().any(|v| !v.is_finite()) {
                return Err(error("invalid curve parameter array"));
            }
            json!(values)
        }
        TerrainParameterValue::Stops { values } => {
            if values.len() > 4096
                || values
                    .iter()
                    .any(|s| !s.elevation_m.is_finite() || s.srgb.iter().any(|v| !v.is_finite()))
            {
                return Err(error("invalid tint stop array"));
            }
            json!(values)
        }
    };
    let mut operation = encoded(&node)?;
    if key == "range.kind" {
        operation["range"] = if value == "sector" {
            json!({"kind":"sector","start_deg":0.,"end_deg":180.})
        } else {
            json!({"kind":"full_circle"})
        };
    } else {
        *field_mut(&mut operation, key)? = value;
    }
    decode_operation(node, operation)
}
pub fn update_terrain_node_port(
    node: TerrainNode,
    key: &str,
    input: Option<TerrainInput>,
) -> Result<TerrainNode, SessionError> {
    let descriptor = terrain_node_ports(&node)?
        .into_iter()
        .find(|p| p.key == key)
        .ok_or_else(|| error("unknown terrain input port"))?;
    if input.is_none() && !descriptor.optional {
        return Err(error("this terrain input is required"));
    }
    let mut operation = encoded(&node)?;
    *field_mut(&mut operation, key)? =
        serde_json::to_value(input).map_err(|e| error(e.to_string()))?;
    decode_operation(node, operation)
}
pub fn terrain_operation_catalog() -> Result<Vec<TerrainCatalogEntry>, SessionError> {
    defaults()?
        .into_iter()
        .map(|entry| {
            let node = TerrainNode {
                id: TerrainNodeId::new(),
                enabled: true,
                bypass: None,
                operation: entry.operation,
            };
            Ok(TerrainCatalogEntry {
                needs_polygon_layer: entry.key == "vector_mask_v1",
                key: entry.key,
                title: entry.title,
                algorithm_id: node.operation.algorithm_id().into(),
                output_type: node.operation.output_type(),
                ports: terrain_node_ports(&node)?,
                parameters: terrain_node_parameters(&node)?,
            })
        })
        .collect()
}
pub fn default_terrain_node(
    key: &str,
    bindings: &[TerrainPortBinding],
    polygon_layer: Option<LayerId>,
) -> Result<TerrainNode, SessionError> {
    let entry = defaults()?
        .into_iter()
        .find(|entry| entry.key == key)
        .ok_or_else(|| error("unknown or unsupported terrain node kind"))?;
    let mut node = TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation: entry.operation,
    };
    let ports = terrain_node_ports(&node)?;
    let mut seen = std::collections::BTreeSet::new();
    for binding in bindings {
        if !seen.insert(&binding.key) {
            return Err(error("duplicate terrain port binding"));
        }
        node = update_terrain_node_port(node, &binding.key, Some(binding.input))?;
    }
    for port in ports {
        if !seen.contains(&port.key)
            && !port.optional
            && port.value_type != TerrainValueType::Elevation
        {
            return Err(error(format!(
                "choose a {:?} input for {}",
                port.value_type, port.title
            )));
        }
    }
    if let TerrainOperation::VectorMaskV1 { layer, .. } = &mut node.operation {
        *layer =
            polygon_layer.ok_or_else(|| error("choose a polygon layer for the vector mask"))?;
    }
    if !node.operation.valid_parameters() {
        return Err(error("invalid terrain default parameters"));
    }
    Ok(node)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_covers_every_current_kind_and_roundtrips_every_typed_parameter() {
        let entries = defaults().unwrap();
        assert_eq!(entries.len(), 29);
        let mut keys = std::collections::BTreeSet::new();
        for entry in entries {
            assert!(keys.insert(entry.key));
            assert!(entry.operation.valid_parameters());
            let node = TerrainNode {
                id: TerrainNodeId::new(),
                enabled: true,
                bypass: None,
                operation: entry.operation,
            };
            for parameter in terrain_node_parameters(&node).unwrap() {
                assert_eq!(
                    update_terrain_node_parameter(node.clone(), &parameter.key, parameter.value)
                        .unwrap(),
                    node
                );
            }
            let ports = terrain_node_ports(&node).unwrap();
            let mut found: Vec<_> = ports
                .iter()
                .filter_map(|p| p.input.map(|i| (i, p.value_type)))
                .collect();
            let mut expected = node.operation.typed_inputs();
            found.sort_by_key(|(_, t)| format!("{t:?}"));
            expected.sort_by_key(|(_, t)| format!("{t:?}"));
            assert_eq!(found, expected, "{}", terrain_operation_key(&node).unwrap());
        }
    }
    #[test]
    fn physical_units_distinguish_curvature_from_length_and_angles_from_bearings() {
        let node = default_terrain_node("local_curvature_light_v1", &[], None).unwrap();
        let parameters = terrain_node_parameters(&node).unwrap();
        for (key, unit) in [
            ("curvature_scale_per_m", "1/metre"),
            ("radius_m", "metres"),
            ("altitude_deg", "degrees"),
            ("azimuth_deg", "degrees"),
        ] {
            assert_eq!(parameters.iter().find(|p| p.key == key).unwrap().unit, unit);
        }
    }
    #[test]
    fn field_updates_reject_nonfinite_wrong_type_invalid_bounds_and_unknown_keys() {
        let node = default_terrain_node("classic", &[], None).unwrap();
        for value in [f64::NAN, f64::INFINITY, 0., 91.] {
            assert!(
                update_terrain_node_parameter(
                    node.clone(),
                    "altitude_deg",
                    TerrainParameterValue::Number { value }
                )
                .is_err()
            );
        }
        assert!(
            update_terrain_node_parameter(
                node.clone(),
                "algorithm",
                TerrainParameterValue::Choice {
                    value: "legacy_horn_lambert_v0".into()
                }
            )
            .is_err()
        );
        assert!(
            update_terrain_node_parameter(
                node.clone(),
                "altitude_deg",
                TerrainParameterValue::Text { value: "45".into() }
            )
            .is_err()
        );
        let changed = update_terrain_node_parameter(
            node.clone(),
            "azimuth_deg",
            TerrainParameterValue::Number { value: -720. },
        )
        .unwrap();
        assert_eq!(changed.id, node.id);
        assert!(changed.operation.valid_parameters());
    }
    #[test]
    fn factory_requires_named_typed_connections_and_explicit_vector_layer() {
        assert!(default_terrain_node("curve_v1", &[], None).is_err());
        assert!(default_terrain_node("vector_mask_v1", &[], None).is_err());
        let mask = default_terrain_node("vector_mask_v1", &[], Some(LayerId::new())).unwrap();
        assert!(mask.operation.valid_parameters());
        let curve = default_terrain_node(
            "curve_v1",
            &[TerrainPortBinding {
                key: "shade".into(),
                input: TerrainInput::Node {
                    id: TerrainNodeId::new(),
                },
            }],
            None,
        )
        .unwrap();
        let bad = TerrainParameterValue::Pairs {
            values: vec![[0., 0.], [0., 1.]],
        };
        assert!(update_terrain_node_parameter(curve, "points", bad).is_err());
    }
    #[test]
    fn aspect_choice_changes_are_explicit_and_schedule_validation_stays_shared() {
        let node = defaults()
            .unwrap()
            .into_iter()
            .find(|e| e.key == "aspect_mask_v1")
            .unwrap()
            .operation;
        let node = TerrainNode {
            id: TerrainNodeId::new(),
            enabled: true,
            bypass: None,
            operation: node,
        };
        let changed = update_terrain_node_parameter(
            node,
            "range.kind",
            TerrainParameterValue::Choice {
                value: "sector".into(),
            },
        )
        .unwrap();
        assert!(
            terrain_node_parameters(&changed)
                .unwrap()
                .iter()
                .any(|p| p.key == "range.start_deg")
        );
        assert!(
            update_terrain_node_parameter(
                changed,
                "range.end_deg",
                TerrainParameterValue::Number { value: 0. }
            )
            .is_err()
        );
        let sky = default_terrain_node("horizon_sky_view_v1", &[], None).unwrap();
        assert!(
            update_terrain_node_parameter(
                sky.clone(),
                "preview.directions",
                TerrainParameterValue::Number { value: 12. }
            )
            .is_err()
        );
        assert!(
            update_terrain_node_parameter(
                sky,
                "final_sampling.directions",
                TerrainParameterValue::Number { value: 32.5 }
            )
            .is_err()
        );
    }
}
