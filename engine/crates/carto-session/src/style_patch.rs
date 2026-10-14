//! Partial style edits (#327): `layer.style.set_patch`'s operations, a
//! JSON Patch-like list of `replace`, `add` and `remove` at RFC 6901
//! pointers into a vector layer's style document.
//!
//! The patch is applied in order to the style JSON as
//! [`Session::style_json`](crate::Session::style_json) shows it; the result
//! is validated as every style surface validates a style: against
//! `schemas/style.schema.json` (the registry's codes, each problem at
//! `/style<pointer>`, a symbol layer without its `"type"` tag a `type`
//! problem at the layer), for field names the style schema does not know
//! (`unknown_field`, since the serde model would drop them), then as
//! [`VectorStyle`] with [`VectorStyle::validate`]. Nothing is committed
//! here: [`Session::prepare_style_patch`](crate::Session) turns the result
//! into the same command `layer.style.set` records, with its lock checks.
//! Values the patch does not touch are serialized again exactly as they
//! were.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use carto_core::{StyleError, VectorStyle};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ValidationProblem;
use crate::capabilities::registry::schema_problems;

/// What one operation does at its `path`: `replace` sets the value there,
/// which must exist; `add` sets a member of an existing object (adding or
/// replacing it) or inserts into an existing array at an index (`-`
/// appends); `remove` removes the member or array item there, which must
/// exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StylePatchKind {
    Replace,
    Add,
    Remove,
}

/// One operation of a style patch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StylePatchOp {
    pub op: StylePatchKind,
    /// An RFC 6901 JSON pointer into the style document, such as
    /// `/rules/0/symbol/layers/1/width`; `""` is the whole document.
    pub path: String,
    /// The new value, for `replace` and `add`; absent for `remove`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// The `$defs` of `schemas/style-patch.schema.json`.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(crate) struct StylePatchSchemas {
    op: StylePatchOp,
}

/// `schemas/style-patch.schema.json`: the draft 2020-12 JSON Schema whose
/// `$defs` hold [`StylePatchOp`] and [`StylePatchKind`].
pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<StylePatchSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

fn problem(path: String, code: &str, message: impl Into<String>) -> ValidationProblem {
    ValidationProblem {
        path,
        code: code.into(),
        message: message.into(),
    }
}

/// The reference tokens of `pointer`, unescaped; `None` when it is not a
/// JSON pointer (non-empty without a leading `/`).
fn tokens(pointer: &str) -> Option<Vec<String>> {
    if pointer.is_empty() {
        return Some(Vec::new());
    }
    let rest = pointer.strip_prefix('/')?;
    Some(
        rest.split('/')
            .map(|t| t.replace("~1", "/").replace("~0", "~"))
            .collect(),
    )
}

/// `token` as an index into an array of `len` items (`-` is `len`), when
/// it is one: digits without a leading zero.
fn index(token: &str, len: usize) -> Option<usize> {
    if token == "-" {
        return Some(len);
    }
    let digits = !token.is_empty() && token.chars().all(|c| c.is_ascii_digit());
    if !digits || (token.len() > 1 && token.starts_with('0')) {
        return None;
    }
    token.parse().ok()
}

/// Applies one operation to `doc`; the problem is at `/patch/<i>/…`.
fn apply_op(doc: &mut Value, i: usize, op: &StylePatchOp) -> Result<(), ValidationProblem> {
    let at = |field: &str| format!("/patch/{i}/{field}");
    let Some(mut tokens) = tokens(&op.path) else {
        return Err(problem(
            at("path"),
            "format",
            format!("{:?} is not a JSON pointer (\"\" or /a/b)", op.path),
        ));
    };
    let value = match (op.op, &op.value) {
        (StylePatchKind::Remove, Some(_)) => {
            return Err(problem(
                at("value"),
                "unknown_field",
                "remove takes no value",
            ));
        }
        (StylePatchKind::Remove, None) => None,
        (_, None) => {
            return Err(problem(
                at("value"),
                "missing_required",
                "replace and add take a value",
            ));
        }
        (_, Some(v)) => Some(v.clone()),
    };
    let Some(last) = tokens.pop() else {
        // The whole document.
        return match value {
            Some(v) => {
                *doc = v;
                Ok(())
            }
            None => Err(problem(
                at("path"),
                "range",
                "the whole style cannot be removed",
            )),
        };
    };
    let parent_pointer: String = tokens
        .iter()
        .map(|t| format!("/{}", t.replace('~', "~0").replace('/', "~1")))
        .collect();
    let missing = |what: &str| {
        problem(
            at("path"),
            "missing_target",
            format!("{} {what} in the style", op.path),
        )
    };
    let Some(parent) = doc.pointer_mut(&parent_pointer) else {
        return Err(missing("has no parent"));
    };
    match parent {
        Value::Object(map) => match (op.op, value) {
            (StylePatchKind::Add, Some(v)) => {
                map.insert(last, v);
                Ok(())
            }
            (StylePatchKind::Replace, Some(v)) => match map.get_mut(&last) {
                Some(slot) => {
                    *slot = v;
                    Ok(())
                }
                None => Err(missing("does not exist")),
            },
            _ => map
                .remove(&last)
                .map(|_| ())
                .ok_or_else(|| missing("does not exist")),
        },
        Value::Array(items) => {
            let len = items.len();
            let Some(n) = index(&last, len) else {
                return Err(problem(
                    at("path"),
                    "format",
                    format!("{last:?} is not an array index"),
                ));
            };
            match (op.op, value) {
                (StylePatchKind::Add, Some(v)) if n <= len => {
                    items.insert(n, v);
                    Ok(())
                }
                (StylePatchKind::Replace, Some(v)) if n < len => {
                    items[n] = v;
                    Ok(())
                }
                (StylePatchKind::Remove, None) if n < len => {
                    items.remove(n);
                    Ok(())
                }
                _ => Err(problem(
                    at("path"),
                    "range",
                    format!("index {last} is past the end of an array of {len}"),
                )),
            }
        }
        _ => Err(problem(
            at("path"),
            "type",
            format!("{parent_pointer} is not an object or an array"),
        )),
    }
}

fn style_validator() -> Result<&'static jsonschema::Validator, String> {
    static VALIDATOR: OnceLock<Result<jsonschema::Validator, String>> = OnceLock::new();
    VALIDATOR
        .get_or_init(|| {
            let schema =
                serde_json::to_value(carto_core::schema::style()).map_err(|e| e.to_string())?;
            jsonschema::validator_for(&schema).map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Every property name the style schema declares, anywhere.
fn known_fields() -> &'static BTreeSet<String> {
    static FIELDS: OnceLock<BTreeSet<String>> = OnceLock::new();
    FIELDS.get_or_init(|| {
        fn collect(v: &Value, out: &mut BTreeSet<String>) {
            match v {
                Value::Object(map) => {
                    if let Some(Value::Object(props)) = map.get("properties") {
                        out.extend(props.keys().cloned());
                    }
                    map.values().for_each(|v| collect(v, out));
                }
                Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
                _ => {}
            }
        }
        let mut out = BTreeSet::new();
        if let Ok(schema) = serde_json::to_value(carto_core::schema::style()) {
            collect(&schema, &mut out);
        }
        out
    })
}

/// The members of objects in `v` (at `pointer`) whose name the style schema
/// does not know: what serde would drop without a word.
fn unknown_fields(v: &Value, pointer: &str, out: &mut Vec<ValidationProblem>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                let p = format!("{pointer}/{}", k.replace('~', "~0").replace('/', "~1"));
                if known_fields().contains(k) {
                    unknown_fields(child, &p, out);
                } else {
                    out.push(problem(p, "unknown_field", format!("unknown field {k:?}")));
                }
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                unknown_fields(child, &format!("{pointer}/{i}"), out);
            }
        }
        _ => {}
    }
}

/// The style document `current` with `ops` applied in order, validated as a
/// vector style. A problem with an operation (not a JSON pointer, a
/// `replace` or `remove` of a value that does not exist, an `add` whose
/// parent does not) is reported at `/patch/<i>/path` (or `/value`) and the
/// later operations are not tried; problems of the patched document are at
/// `/style<pointer>` with the registry's codes (`type`, `unknown_field`,
/// `enum`, `range`, `format`, `missing_required`); a style
/// [`VectorStyle::validate`] refuses is a `range` problem at `/style`.
pub fn apply_style_patch(
    current: &Value,
    ops: &[StylePatchOp],
) -> Result<Value, Vec<ValidationProblem>> {
    let mut doc = current.clone();
    for (i, op) in ops.iter().enumerate() {
        apply_op(&mut doc, i, op).map_err(|p| vec![p])?;
    }
    let validator = style_validator().map_err(|e| vec![problem("/style".into(), "engine", e)])?;
    let mut problems = schema_problems(validator, &doc, "/style");
    if problems.is_empty() {
        unknown_fields(&doc, "/style", &mut problems);
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let style: VectorStyle = serde_json::from_value(doc.clone()).map_err(|e| {
        vec![problem(
            "/style".into(),
            "type",
            StyleError::from(e).to_string(),
        )]
    })?;
    style
        .validate()
        .map_err(|e| vec![problem("/style".into(), "range", e.to_string())])?;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn op(kind: StylePatchKind, path: &str, value: Option<Value>) -> StylePatchOp {
        StylePatchOp {
            op: kind,
            path: path.into(),
            value,
        }
    }

    fn polygon() -> Value {
        serde_json::to_value(VectorStyle::default_polygon()).unwrap()
    }

    fn codes(problems: &[ValidationProblem]) -> Vec<(&str, &str)> {
        problems
            .iter()
            .map(|p| (p.path.as_str(), p.code.as_str()))
            .collect()
    }

    #[test]
    fn replace_add_and_remove_follow_rfc_6901() {
        use StylePatchKind::*;
        let current = polygon();
        let patched = apply_style_patch(
            &current,
            &[
                op(Replace, "/rules/0/symbol/layers/1/width", Some(json!(3))),
                op(
                    Add,
                    "/rules/0/symbol/layers/-",
                    Some(json!({"type": "fill", "color": "#ff0000"})),
                ),
                op(Add, "/rules/0/filter", Some(json!("pop > 1"))),
                op(Remove, "/rules/0/symbol/layers/0", None),
            ],
        )
        .unwrap();
        let layers = &patched["rules"][0]["symbol"]["layers"];
        assert_eq!(layers.as_array().unwrap().len(), 2);
        assert_eq!(layers[0]["width"], 3);
        assert_eq!(layers[1]["color"], "#ff0000");
        assert_eq!(patched["rules"][0]["filter"], "pop > 1");
        assert_eq!(patched["rules"][0]["name"], current["rules"][0]["name"]);
    }

    #[test]
    fn operation_problems_point_into_the_patch() {
        use StylePatchKind::*;
        let current = polygon();
        for (ops, expected) in [
            (
                vec![op(Replace, "/rules/0/nope", Some(json!(1)))],
                ("/patch/0/path", "missing_target"),
            ),
            (
                vec![op(Add, "/rules/7/filter", Some(json!("x")))],
                ("/patch/0/path", "missing_target"),
            ),
            (
                vec![op(Remove, "/rules/0/symbol/layers/9", None)],
                ("/patch/0/path", "range"),
            ),
            (
                vec![op(Replace, "rules", Some(json!([])))],
                ("/patch/0/path", "format"),
            ),
            (
                vec![
                    op(Replace, "/rules/0/name", Some(json!("x"))),
                    op(Replace, "/rules/0/symbol/layers/x", Some(json!(1))),
                ],
                ("/patch/1/path", "format"),
            ),
            (
                vec![op(Replace, "/rules/0/name", None)],
                ("/patch/0/value", "missing_required"),
            ),
            (
                vec![op(Remove, "/rules/0/name", Some(json!(1)))],
                ("/patch/0/value", "unknown_field"),
            ),
            (vec![op(Remove, "", None)], ("/patch/0/path", "range")),
        ] {
            let problems = apply_style_patch(&current, &ops).unwrap_err();
            assert_eq!(codes(&problems), [expected], "{ops:?}");
        }
    }

    #[test]
    fn document_problems_point_into_the_style() {
        use StylePatchKind::*;
        let current = polygon();
        let refused = |ops: Vec<StylePatchOp>| apply_style_patch(&current, &ops).unwrap_err();
        // A symbol layer without its tag: a type problem at the layer.
        let problems = refused(vec![op(
            Replace,
            "/rules/0/symbol/layers/0",
            Some(json!({"color": "#ff0000"})),
        )]);
        assert_eq!(
            codes(&problems),
            [("/style/rules/0/symbol/layers/0", "type")]
        );
        assert!(problems[0].message.contains("\"type\" tag"), "{problems:?}");
        // An unknown tag is a type problem there too.
        let problems = refused(vec![op(
            Replace,
            "/rules/0/symbol/layers/0/type",
            Some(json!("glow")),
        )]);
        assert_eq!(
            codes(&problems),
            [("/style/rules/0/symbol/layers/0", "type")]
        );
        // Inside a tagged layer, the problem is at its own field.
        let problems = refused(vec![op(
            Replace,
            "/rules/0/symbol/layers/1/width",
            Some(json!(true)),
        )]);
        assert!(
            problems
                .iter()
                .all(|p| p.path.starts_with("/style/rules/0/symbol/layers/1/width")),
            "{problems:?}"
        );
        // A field the schema does not know is not dropped silently.
        let problems = refused(vec![op(
            Add,
            "/rules/0/symbol/layers/0/colour",
            Some(json!("#ff0000")),
        )]);
        assert_eq!(
            codes(&problems),
            [("/style/rules/0/symbol/layers/0/colour", "unknown_field")]
        );
        // What only VectorStyle::validate checks: a range problem.
        let problems = refused(vec![op(
            Replace,
            "/rules/0/symbol/layers/1/width",
            Some(json!(-2)),
        )]);
        assert_eq!(codes(&problems), [("/style", "range")]);
        // The whole document's shape.
        let problems = refused(vec![op(Replace, "/rules", Some(json!(3)))]);
        assert_eq!(codes(&problems), [("/style/rules", "type")]);
    }

    #[test]
    fn the_schema_file_holds_the_op() {
        let schema: Value = serde_json::from_str(&schema_file_contents()).unwrap();
        let def = &schema["$defs"]["StylePatchOp"];
        assert_eq!(def["additionalProperties"], false);
        assert_eq!(def["required"], json!(["op", "path"]));
    }
}
