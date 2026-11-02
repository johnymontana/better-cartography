//! Conformance of the `style.*` and `layer.style.*` rows (#327): each
//! row's path through `invoke` against the direct `Session` call, on the
//! complex-style fixture shared with the label rows' tests.

use serde_json::{Value, json};

use crate::capabilities::conformance::{self, assert_inspect_matches, assert_reads_every_argument};
use crate::capabilities::registry::result_json;
use crate::changeset::{ChangeSetOutcome, ChangeSetSpec, ChangeStep};
use crate::invoke::{InvokeRequest, Outcome};
use crate::{Color, LabelOverride, RasterStyle, Session, SimpleStyle, StyleSqlKind};

/// Three squares with names and populations.
const SQUARES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"a","pop":30},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}},
  {"type":"Feature","properties":{"name":"b","pop":5},"geometry":{"type":"Polygon","coordinates":[[[2,0],[3,0],[3,1],[2,1],[2,0]]]}},
  {"type":"Feature","properties":{"name":"c","pop":15},"geometry":{"type":"Polygon","coordinates":[[[4,0],[5,0],[5,1],[4,1],[4,0]]]}}
]}"#;

/// Three rules: SQL filters, a SQL fill colour and stroke width, a
/// gradient fill, a marker with an outline and a label with a halo.
pub(in crate::capabilities) const COMPLEX_STYLE: &str = r##"{"rules": [
  {"name": "big", "filter": "pop > 10", "symbol": {"layers": [
    {"type": "fill", "color": {"sql": "CASE WHEN pop > 20 THEN '#ff0000' ELSE '#00ff00' END"}},
    {"type": "stroke", "color": "#333333", "width": 0.5}]}},
  {"name": "small", "filter": "pop <= 10", "symbol": {"layers": [
    {"type": "fill", "color": "#90caf9", "gradient": {"kind": {"type": "linear", "angle_deg": 90},
      "stops": [{"offset": 0, "color": "#bbdefb"}, {"offset": 1, "color": "#1e88e5"}]}},
    {"type": "stroke", "color": "#000000", "width": {"sql": "pop / 10.0"}}]}},
  {"name": "labels", "symbol": {"layers": [
    {"type": "marker", "shape": "circle", "size": 4.0, "fill": "#37474f",
     "stroke": {"color": "#ffffff", "width": 0.75}},
    {"type": "label", "text": {"sql": "name"}, "size": 9.0, "color": "#212121",
     "halo": {"color": "#ffffff", "width": 1.25}}]}}
]}"##;

/// A layer id no layer has.
pub(in crate::capabilities) const STALE: &str = "3f0c1b2a-0000-4000-8000-000000000001";

/// The complex-style fixture: two layers both named "Places" with
/// [`COMPLEX_STYLE`] and three label overrides each (feature ids 0, 1, 2:
/// moved, turned and hidden), the second one locked. Returns the session,
/// the directory holding the source, the unlocked layer and the locked one.
pub(in crate::capabilities) fn session_with_complex_styles()
-> (Session, tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("squares.geojson");
    std::fs::write(&path, SQUARES).expect("the squares are written");
    let mut s = Session::new("Complex styles");
    let mut ids = Vec::new();
    for _ in 0..2 {
        let id = s
            .import_vector(&path, Some("Places"))
            .expect("the squares import")
            .id;
        assert!(
            s.set_style_json(&id, COMPLEX_STYLE)
                .expect("the style is valid")
        );
        for (feature_id, o) in overrides() {
            assert!(s.set_label_override(&id, feature_id, o).unwrap());
        }
        ids.push(id);
    }
    let (a, b) = (ids[0].clone(), ids[1].clone());
    assert!(s.set_layer_locked(&b, true).unwrap());
    assert_eq!(s.list_layers()[0].name, s.list_layers()[1].name);
    s.take_change_events();
    (s, dir, a, b)
}

/// The fixture's three overrides.
pub(in crate::capabilities) fn overrides() -> Vec<(i64, LabelOverride)> {
    vec![
        (
            0,
            LabelOverride {
                position: Some([0.5, 0.25]),
                ..LabelOverride::default()
            },
        ),
        (
            1,
            LabelOverride {
                rotation_deg: Some(30.0),
                text: Some("Bee".into()),
                ..LabelOverride::default()
            },
        ),
        (
            2,
            LabelOverride {
                hidden: true,
                ..LabelOverride::default()
            },
        ),
    ]
}

pub(in crate::capabilities) fn invoke(s: &mut Session, id: &str, args: Value) -> Outcome {
    s.invoke(InvokeRequest::new(id, args))
}

/// `(path, code)` of a validation error's problems.
pub(in crate::capabilities) fn problems(outcome: &Outcome) -> Vec<(String, String)> {
    match outcome {
        Outcome::ValidationError { errors } => errors
            .iter()
            .map(|p| (p.path.clone(), p.code.clone()))
            .collect(),
        other => panic!("not a validation error: {}", other.to_json()),
    }
}

fn style_value(s: &Session, id: &str) -> Value {
    serde_json::from_str(&s.style_json(id).unwrap()).unwrap()
}

fn success(outcome: &Outcome) -> u64 {
    match outcome {
        Outcome::Success {
            revision, result, ..
        } => {
            assert_eq!(*result, json!(true), "{}", outcome.to_json());
            *revision
        }
        other => panic!("not a success: {}", other.to_json()),
    }
}

#[test]
fn style_simple_get_matches_session() {
    let (mut s, _dir, layer) = conformance::session_with_layer();
    let direct = result_json(&s.simple_style(&layer).unwrap()).unwrap();
    assert!(
        direct["fill"].is_string() && direct["width"].is_number(),
        "{direct}"
    );
    assert_eq!(
        direct.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["fill", "stroke", "width"]
    );
    assert_inspect_matches(
        &mut s,
        "style.simple.get",
        json!({"layer_id": layer}),
        direct,
    );
    assert_reads_every_argument(&mut s, "style.simple.get", json!({"layer_id": layer}));
    // SQL in the first rule: null, as the inspector shows it.
    let (mut c, _dir, a, _) = session_with_complex_styles();
    assert!(c.simple_style(&a).unwrap().is_none());
    assert_inspect_matches(
        &mut c,
        "style.simple.get",
        json!({"layer_id": a}),
        Value::Null,
    );
}

#[test]
fn style_simple_set_matches_session_and_undoes() {
    let (mut s, _dir, layer) = conformance::session_with_layer();
    let (mut direct, _dir2, other) = conformance::session_with_layer();
    let before = style_value(&s, &layer);
    let args = json!({"layer_id": layer, "fill": "#ff0000", "stroke": "#00ff00", "width": 2});
    let start = s.revision();
    assert_eq!(
        success(&invoke(&mut s, "style.simple.set", args.clone())),
        start + 1
    );
    assert!(
        direct
            .set_simple_style(
                &other,
                &SimpleStyle {
                    fill: Some(Color::rgb(255, 0, 0)),
                    stroke: Some(Color::rgb(0, 255, 0)),
                    stroke_width: Some(2.0),
                },
            )
            .unwrap()
    );
    assert_eq!(style_value(&s, &layer), style_value(&direct, &other));
    assert_eq!(s.take_change_events().len(), 1);
    // The same again: unchanged, no undo step.
    let revision = s.revision();
    assert_eq!(
        invoke(&mut s, "style.simple.set", args.clone()),
        Outcome::Unchanged { revision }
    );
    s.undo().unwrap();
    assert_eq!(style_value(&s, &layer), before, "one undo step");
    // One of the three is required; a width is finite and not negative.
    let revision = s.revision();
    let none = invoke(&mut s, "style.simple.set", json!({"layer_id": layer}));
    assert_eq!(problems(&none), [("".into(), "missing_required".into())]);
    let negative = invoke(
        &mut s,
        "style.simple.set",
        json!({"layer_id": layer, "width": -1}),
    );
    assert_eq!(problems(&negative), [("/width".into(), "range".into())]);
    assert_eq!(s.revision(), revision);
    assert_reads_every_argument(&mut s, "style.simple.set", args);
}

#[test]
fn style_sql_check_matches_session() {
    let (mut s, _dir, a, _) = session_with_complex_styles();
    for (kind, name, sql) in [
        (StyleSqlKind::Filter, "filter", "pop > 10"),
        (
            StyleSqlKind::Color,
            "color",
            "color_ramp('viridis', pop / 30.0)",
        ),
        (StyleSqlKind::Number, "number", "pop / 10.0"),
        (StyleSqlKind::Text, "text", "name || '!'"),
        (StyleSqlKind::Number, "number", "POPULATION * 2"),
        (StyleSqlKind::Filter, "filter", "pop >"),
    ] {
        let direct = result_json(&s.check_style_sql(&a, kind, sql).unwrap()).unwrap();
        assert_inspect_matches(
            &mut s,
            "style.sql.check",
            json!({"layer_id": a, "kind": name, "sql": sql}),
            direct,
        );
    }
    let missing = s.check_style_sql(&a, StyleSqlKind::Number, "POPULATION * 2");
    assert!(missing.unwrap().unwrap().contains("POPULATION"));
    assert_reads_every_argument(
        &mut s,
        "style.sql.check",
        json!({"layer_id": a, "kind": "filter", "sql": "pop > 1"}),
    );
}

#[test]
fn style_library_lists_match_session() {
    let (mut s, _dir, _) = conformance::session_with_layer();
    let helpers = result_json(&crate::style_sql_helpers()).unwrap();
    assert!(helpers.as_array().unwrap().contains(&json!("color_ramp")));
    let presets = result_json(&s.list_style_presets()).unwrap();
    assert_eq!(
        presets[0].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["id", "name", "description", "geometry"]
    );
    let ramps = result_json(&s.color_ramps()).unwrap();
    let swatches = result_json(&s.swatches()).unwrap();
    for (id, direct) in [
        ("style.sql_helper.list", helpers),
        ("style.preset.list", presets),
        ("style.ramp.list", ramps),
        ("style.swatch.list", swatches),
    ] {
        assert!(!direct.as_array().unwrap().is_empty(), "{id}");
        assert_inspect_matches(&mut s, id, json!({}), direct);
        assert_reads_every_argument(&mut s, id, json!({}));
    }
}

#[test]
fn style_preset_apply_matches_session_and_refuses_unknown_presets() {
    let (mut s, _dir, layer) = conformance::session_with_layer();
    let (mut direct, _dir2, other) = conformance::session_with_layer();
    let before = style_value(&s, &layer);
    let args = json!({"layer_id": layer, "preset_id": "water"});
    let start = s.revision();
    assert_eq!(
        success(&invoke(&mut s, "style.preset.apply", args.clone())),
        start + 1
    );
    assert!(direct.apply_style_preset(&other, "water").unwrap());
    assert_eq!(style_value(&s, &layer), style_value(&direct, &other));
    let revision = s.revision();
    assert_eq!(
        invoke(&mut s, "style.preset.apply", args.clone()),
        Outcome::Unchanged { revision }
    );
    let unknown = invoke(
        &mut s,
        "style.preset.apply",
        json!({"layer_id": layer, "preset_id": "neon"}),
    );
    assert_eq!(
        problems(&unknown),
        [("/preset_id".into(), "missing_target".into())]
    );
    assert_eq!(s.revision(), revision);
    s.undo().unwrap();
    assert_eq!(style_value(&s, &layer), before, "one undo step");
    assert_reads_every_argument(&mut s, "style.preset.apply", args);
}

#[test]
fn style_symbol_default_get_matches_session() {
    use crate::SymbolLayerKind as K;
    let (mut s, _dir, layer) = conformance::session_with_layer();
    for (kind, name) in [
        (K::Fill, "fill"),
        (K::Hatch, "hatch"),
        (K::Knockout, "knockout"),
        (K::Pattern, "pattern"),
        (K::Stroke, "stroke"),
        (K::Marker, "marker"),
        (K::Label, "label"),
    ] {
        let direct = result_json(&s.new_symbol_layer(&layer, kind).unwrap()).unwrap();
        // Tagged, as a style takes it back.
        assert_eq!(direct["type"], name);
        assert_inspect_matches(
            &mut s,
            "style.symbol_default.get",
            json!({"layer_id": layer, "kind": name}),
            direct,
        );
    }
    // The square has a name column: the label's text is it.
    let label = s.new_symbol_layer(&layer, K::Label).unwrap();
    assert_eq!(result_json(&label).unwrap()["text"], json!({"sql": "name"}));
    assert_reads_every_argument(
        &mut s,
        "style.symbol_default.get",
        json!({"layer_id": layer, "kind": "marker"}),
    );
}

/// A session with one GeoTIFF raster layer.
pub(in crate::capabilities) fn raster_session(dir: &std::path::Path) -> (Session, String) {
    let path = dir.join("dem.tif");
    carto_data::raster::test_rasters::write_gradient(&path);
    let mut s = Session::new("Rasters");
    let id = s.import_raster(&path, None).unwrap().id;
    s.take_change_events();
    (s, id)
}

#[test]
fn style_raster_get_and_set_match_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, id) = raster_session(dir.path());
    let other_dir = tempfile::tempdir().unwrap();
    let (mut direct, other) = raster_session(other_dir.path());
    let direct_style = result_json(&s.raster_style(&id).unwrap()).unwrap();
    assert_inspect_matches(
        &mut s,
        "style.raster.get",
        json!({"layer_id": id}),
        direct_style,
    );
    assert_reads_every_argument(&mut s, "style.raster.get", json!({"layer_id": id}));
    let style = json!({"bands": {"type": "single_band", "band": 1, "ramp": "hypsometric",
                                 "min": 0, "max": 400}});
    let args = json!({"layer_id": id, "style": style});
    let start = s.revision();
    assert_eq!(
        success(&invoke(&mut s, "style.raster.set", args.clone())),
        start + 1
    );
    let typed: RasterStyle = serde_json::from_value(style).unwrap();
    assert!(direct.set_raster_style(&other, typed.clone()).unwrap());
    assert_eq!(
        s.raster_style(&id).unwrap(),
        direct.raster_style(&other).unwrap()
    );
    assert_eq!(s.raster_style(&id).unwrap(), typed);
    // A band the raster does not have is the caller's problem, under /style.
    let revision = s.revision();
    let bad = invoke(
        &mut s,
        "style.raster.set",
        json!({"layer_id": id, "style": {"bands": {"type": "single_band", "band": 2}}}),
    );
    assert_eq!(problems(&bad), [("/style".into(), "range".into())]);
    assert_eq!(s.revision(), revision);
    s.undo().unwrap();
    assert_eq!(
        s.raster_style(&id).unwrap(),
        RasterStyle::default(),
        "one undo step"
    );
    // A raster layer is no vector layer.
    let (vector_dir, vector) = {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("square.geojson");
        std::fs::write(&p, SQUARES).unwrap();
        let v = s.import_vector(&p, None).unwrap().id;
        (d, v)
    };
    let denied = invoke(&mut s, "style.raster.get", json!({"layer_id": vector}));
    assert_eq!(
        denied,
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.raster_layer".into(),
            scope: "style.raster.get".into()
        }
    );
    drop(vector_dir);
    assert_reads_every_argument(&mut s, "style.raster.set", args);
}

/// `layer.style.get` is `style_json`, a vector or a raster style; the
/// complex style round-trips through it and `layer.style.set` unchanged.
#[test]
fn layer_style_get_matches_style_json() {
    let (mut s, _dir, a, b) = session_with_complex_styles();
    let direct = style_value(&s, &a);
    assert_eq!(direct["rules"].as_array().unwrap().len(), 3);
    assert_inspect_matches(
        &mut s,
        "layer.style.get",
        json!({"layer_id": a}),
        direct.clone(),
    );
    // Every variant of the fixture survives agent → session → agent.
    let revision = s.revision();
    assert_eq!(
        invoke(
            &mut s,
            "layer.style.set",
            json!({"layer_id": a, "style": direct})
        ),
        Outcome::Unchanged { revision }
    );
    let locked = style_value(&s, &b);
    assert_inspect_matches(&mut s, "layer.style.get", json!({"layer_id": b}), locked);
    let dir = tempfile::tempdir().unwrap();
    let (mut r, id) = raster_session(dir.path());
    let raster = style_value(&r, &id);
    assert!(raster.get("bands").is_some(), "{raster}");
    assert_inspect_matches(&mut r, "layer.style.get", json!({"layer_id": id}), raster);
    assert_reads_every_argument(&mut s, "layer.style.get", json!({"layer_id": a}));
}

/// The engine contract the Swift bridge's fix (#588) must meet: a symbol
/// layer carries its `"type"` tag; one without it is a `type` problem at
/// its own pointer, nothing is committed, and the call never `failed`.
#[test]
fn layer_style_set_refuses_untagged_symbol_layers_at_their_pointer() {
    let (mut s, _dir, a, _) = session_with_complex_styles();
    let before = style_value(&s, &a);
    // Tagged: accepted.
    let mut tagged = before.clone();
    tagged["rules"][1]["symbol"]["layers"][0] = json!({"type": "fill", "color": "#ff8800"});
    let start = s.revision();
    let set = invoke(
        &mut s,
        "layer.style.set",
        json!({"layer_id": a, "style": tagged}),
    );
    assert_eq!(success(&set), start + 1);
    assert_eq!(
        style_value(&s, &a)["rules"][1]["symbol"]["layers"][0],
        json!({"type": "fill", "color": "#ff8800"})
    );
    // Untagged: refused where it is.
    let mut untagged = before.clone();
    untagged["rules"][0]["symbol"]["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("type");
    let revision = s.revision();
    let refused = invoke(
        &mut s,
        "layer.style.set",
        json!({"layer_id": a, "style": untagged}),
    );
    assert_eq!(
        problems(&refused),
        [("/style/rules/0/symbol/layers/0".into(), "type".into())]
    );
    // A wrong field inside a tagged layer is reported at that field.
    let mut wrong = before.clone();
    wrong["rules"][0]["symbol"]["layers"][1]["width"] = json!(true);
    let refused = invoke(
        &mut s,
        "layer.style.set",
        json!({"layer_id": a, "style": wrong}),
    );
    assert!(
        problems(&refused)
            .iter()
            .all(|(p, _)| p.starts_with("/style/rules/0/symbol/layers/1/width")),
        "{}",
        refused.to_json()
    );
    // What only the engine checks: a range problem at the width field.
    let mut negative = before.clone();
    negative["rules"][0]["symbol"]["layers"][1]["width"] = json!(-1);
    let refused = invoke(
        &mut s,
        "layer.style.set",
        json!({"layer_id": a, "style": negative}),
    );
    assert_eq!(
        problems(&refused),
        [(
            "/style/rules/0/symbol/layers/1/width".into(),
            "range".into()
        )]
    );
    assert_eq!(s.revision(), revision, "nothing committed");
    // A raster layer's style is style.raster.set's.
    let dir = tempfile::tempdir().unwrap();
    let (mut r, id) = raster_session(dir.path());
    let denied = invoke(
        &mut r,
        "layer.style.set",
        json!({"layer_id": id, "style": before}),
    );
    assert_eq!(
        denied,
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.vector_layer".into(),
            scope: "layer.style.set".into()
        }
    );
    let current = style_value(&s, &a);
    assert_reads_every_argument(
        &mut s,
        "layer.style.set",
        json!({"layer_id": a, "style": current}),
    );
}

/// #731 review: an optional object (an `Option<T>`, one candidate once its
/// `null` is left out) with a bad enum member reports the `enum` problem at
/// the member, not an opaque `type` at the object as if the member were a
/// union tag.
#[test]
fn layer_style_set_reports_an_optional_objects_enum_member_where_it_is() {
    let (mut s, _dir, a, _) = session_with_complex_styles();
    let mut style = style_value(&s, &a);
    style["rules"][2]["symbol"]["layers"][0]["stroke"]["cap"] = json!("pointy");
    let revision = s.revision();
    let refused = invoke(
        &mut s,
        "layer.style.set",
        json!({"layer_id": a, "style": style}),
    );
    let Outcome::ValidationError { errors } = &refused else {
        panic!("not a validation error: {}", refused.to_json())
    };
    assert_eq!(errors.len(), 1, "{}", refused.to_json());
    assert_eq!(errors[0].path, "/style/rules/2/symbol/layers/0/stroke/cap");
    assert_eq!(errors[0].code, "enum");
    assert_eq!(
        errors[0].message,
        r#""pointy" is not one of "butt", "round" or "square""#
    );
    assert_eq!(s.revision(), revision, "nothing committed");
}

/// `value` without the member at `pointer`.
fn without(mut value: Value, pointer: &str) -> Value {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    value
        .pointer_mut(parent)
        .and_then(Value::as_object_mut)
        .unwrap()
        .remove(key)
        .expect("the pointer exists");
    value
}

/// One stroke width: every other value of the style, and every label
/// override, is what it was.
#[test]
fn layer_style_set_patch_changes_only_what_it_names() {
    let (mut s, _dir, a, b) = session_with_complex_styles();
    let before = style_value(&s, &a);
    let before_text = s.style_json(&a).unwrap();
    let labels = s.label_overrides(&a).unwrap();
    let other_layer = s.style_json(&b).unwrap();
    let pointer = "/rules/0/symbol/layers/1/width";
    let patch = json!([{"op": "replace", "path": pointer, "value": 3}]);
    let args = json!({"layer_id": a, "patch": patch});
    let start = s.revision();
    assert_eq!(
        success(&invoke(&mut s, "layer.style.set_patch", args.clone())),
        start + 1
    );
    let after = style_value(&s, &a);
    assert_eq!(after.pointer(pointer).and_then(Value::as_f64), Some(3.0));
    assert_eq!(without(after, pointer), without(before.clone(), pointer));
    // Byte for byte: only the width's text changed.
    let after_text = s.style_json(&a).unwrap();
    assert_eq!(
        after_text.replacen("\"width\": 3.0", "\"width\": 0.5", 1),
        before_text
    );
    assert_eq!(s.label_overrides(&a).unwrap(), labels);
    assert_eq!(s.style_json(&b).unwrap(), other_layer);
    assert_eq!(s.take_change_events().len(), 1);
    s.undo().unwrap();
    assert_eq!(s.style_json(&a).unwrap(), before_text, "one undo step");
    // Add and remove, in order: a third symbol layer, then the gradient.
    let patch = json!([
        {"op": "add", "path": "/rules/2/symbol/layers/1",
         "value": {"type": "hatch", "color": "#607d8b", "width": 0.5, "spacing": 4, "angle_deg": 45}},
        {"op": "remove", "path": "/rules/1/symbol/layers/0/gradient"},
        {"op": "add", "path": "/rules/1/max_scale", "value": 5000000}
    ]);
    let revision = s.revision();
    assert_eq!(
        success(&invoke(
            &mut s,
            "layer.style.set_patch",
            json!({"layer_id": a, "patch": patch})
        )),
        revision + 1
    );
    let after = style_value(&s, &a);
    assert_eq!(after["rules"][2]["symbol"]["layers"][1]["type"], "hatch");
    assert_eq!(after["rules"][2]["symbol"]["layers"][2]["type"], "label");
    assert!(
        after["rules"][1]["symbol"]["layers"][0]
            .get("gradient")
            .is_none()
    );
    assert_eq!(after["rules"][1]["max_scale"].as_f64(), Some(5_000_000.0));
    assert_eq!(after["rules"][0], before["rules"][0]);
    // Patching what is already there: unchanged.
    let revision = s.revision();
    let same = json!([{"op": "replace", "path": "/rules/0/name", "value": "big"}]);
    assert_eq!(
        invoke(
            &mut s,
            "layer.style.set_patch",
            json!({"layer_id": a, "patch": same})
        ),
        Outcome::Unchanged { revision }
    );
    assert_reads_every_argument(&mut s, "layer.style.set_patch", args);
}

/// Unknown paths, types and tags are refused at their pointers before
/// anything changes.
#[test]
fn layer_style_set_patch_refuses_before_mutation() {
    let (mut s, _dir, a, _) = session_with_complex_styles();
    let before = s.style_json(&a).unwrap();
    let revision = s.revision();
    for (patch, expected) in [
        (
            json!([{"op": "replace", "path": "/rules/0/symbol/layers/0",
                    "value": {"color": "#ff0000"}}]),
            ("/style/rules/0/symbol/layers/0", "type"),
        ),
        (
            json!([{"op": "replace", "path": "/rules/0/symbol/layers/1/width",
                    "value": "not a number at all ("}]),
            ("/style/rules/0/symbol/layers/1/width", "type"),
        ),
        (
            json!([{"op": "replace", "path": "/rules/5/name", "value": "x"}]),
            ("/patch/0/path", "missing_target"),
        ),
        (
            json!([{"op": "add", "path": "/rules/0/symbol/layers/0/colour", "value": "#ff0000"}]),
            ("/style/rules/0/symbol/layers/0/colour", "unknown_field"),
        ),
        (
            json!([{"op": "replace", "path": "/symbol_levels", "value": "yes"}]),
            ("/patch/0/path", "missing_target"),
        ),
        (
            json!([{"op": "add", "path": "/symbol_levels", "value": "yes"}]),
            ("/style/symbol_levels", "type"),
        ),
        (
            json!([{"op": "replace", "path": "/rules/0/symbol/layers/1/width", "value": -4}]),
            ("/style/rules/0/symbol/layers/1/width", "range"),
        ),
    ] {
        let outcome = invoke(
            &mut s,
            "layer.style.set_patch",
            json!({"layer_id": a, "patch": patch}),
        );
        assert_eq!(
            problems(&outcome),
            [(expected.0.to_string(), expected.1.to_string())],
            "{patch}"
        );
    }
    // An op the schema does not know is refused before the handler runs.
    let outcome = invoke(
        &mut s,
        "layer.style.set_patch",
        json!({"layer_id": a, "patch": [{"op": "move", "path": "/rules/0", "from": "/rules/1"}]}),
    );
    assert!(
        problems(&outcome)
            .iter()
            .all(|(p, _)| p.starts_with("/patch/0")),
        "{}",
        outcome.to_json()
    );
    assert_eq!(s.revision(), revision);
    assert_eq!(s.style_json(&a).unwrap(), before);
    assert!(s.take_change_events().is_empty());
}

/// Every edit row of #327 against a stale layer id and the locked layer:
/// `missing_target` and `denied prerequisite.unlocked`, with nothing
/// changed and the revision where it was.
#[test]
fn style_edits_refuse_stale_and_locked_layers() {
    let (mut s, _dir, a, b) = session_with_complex_styles();
    let style = style_value(&s, &a);
    let edits: Vec<(&str, ArgsOf)> = vec![
        (
            "style.simple.set",
            Box::new(|id| json!({"layer_id": id, "width": 2})),
        ),
        (
            "style.preset.apply",
            Box::new(|id| json!({"layer_id": id, "preset_id": "water"})),
        ),
        (
            "layer.style.set",
            Box::new(move |id| {
                let mut st = style.clone();
                st["rules"][0]["name"] = json!("renamed");
                json!({"layer_id": id, "style": st})
            }),
        ),
        (
            "layer.style.set_patch",
            Box::new(|id| {
                json!({"layer_id": id, "patch": [
                    {"op": "replace", "path": "/rules/0/symbol/layers/1/width", "value": 3}]})
            }),
        ),
        (
            "label.override.set",
            Box::new(|id| json!({"layer_id": id, "feature_id": 1, "override": {"hidden": true}})),
        ),
        (
            "label.override.remove",
            Box::new(|id| json!({"layer_id": id, "feature_id": 0})),
        ),
        (
            "label.layer_overrides.remove",
            Box::new(|id| json!({"layer_id": id})),
        ),
    ];
    let revision = s.revision();
    let styles = (s.style_json(&a).unwrap(), s.style_json(&b).unwrap());
    let labels = (
        s.label_overrides(&a).unwrap(),
        s.label_overrides(&b).unwrap(),
    );
    for (row, args) in &edits {
        let stale = invoke(&mut s, row, args(STALE));
        assert_eq!(
            problems(&stale),
            [("/layer_id".into(), "missing_target".into())],
            "{row}"
        );
        let locked = invoke(&mut s, row, args(&b));
        assert_eq!(
            locked,
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.unlocked".into(),
                scope: (*row).into()
            },
            "{row}"
        );
        assert_eq!(s.revision(), revision, "{row}");
    }
    let stale = invoke(
        &mut s,
        "style.raster.set",
        json!({"layer_id": STALE, "style": {"bands": {"type": "single_band", "band": 1}}}),
    );
    assert_eq!(
        problems(&stale),
        [("/layer_id".into(), "missing_target".into())]
    );
    assert_eq!(s.revision(), revision);
    assert_eq!(
        (s.style_json(&a).unwrap(), s.style_json(&b).unwrap()),
        styles
    );
    assert_eq!(
        (
            s.label_overrides(&a).unwrap(),
            s.label_overrides(&b).unwrap()
        ),
        labels
    );
    // A bad argument is the layer's problem first: stale, then locked.
    let bad: Vec<(&str, ArgsOf)> = vec![
        (
            "style.preset.apply",
            Box::new(|id| json!({"layer_id": id, "preset_id": "no-such-preset"})),
        ),
        (
            "layer.style.set_patch",
            Box::new(|id| {
                json!({"layer_id": id, "patch": [
                    {"op": "replace", "path": "/rules/0/symbol/layers/1/width", "value": "x"}]})
            }),
        ),
        (
            "layer.style.set_patch",
            Box::new(
                |id| json!({"layer_id": id, "patch": [{"op": "replace", "path": "/nope", "value": 1}]}),
            ),
        ),
    ];
    for (row, args) in &bad {
        let stale = invoke(&mut s, row, args(STALE));
        assert_eq!(
            problems(&stale),
            [("/layer_id".into(), "missing_target".into())],
            "{row}"
        );
        let locked = invoke(&mut s, row, args(&b));
        assert_eq!(
            locked,
            Outcome::Denied {
                diagnostic: None,
                reason_code: "prerequisite.unlocked".into(),
                scope: (*row).into()
            },
            "{row}"
        );
        let refused = invoke(&mut s, row, args(&a));
        assert!(
            matches!(refused, Outcome::ValidationError { .. }),
            "{row}: {}",
            refused.to_json()
        );
        assert_eq!(s.revision(), revision, "{row}");
    }
    assert!(s.take_change_events().is_empty());
    // The unlocked twin with the same name takes each edit.
    for (row, args) in &edits {
        let outcome = invoke(&mut s, row, args(&a));
        assert!(outcome.is_ok(), "{row}: {}", outcome.to_json());
    }
}

/// A row's arguments for a layer id.
type ArgsOf = Box<dyn Fn(&str) -> Value>;

fn spec(operation_id: &str, steps: Vec<(&str, Value)>) -> ChangeSetSpec {
    ChangeSetSpec {
        operation_id: operation_id.into(),
        label: "Restyle".into(),
        expected_revision: None,
        reads: Vec::new(),
        steps: steps
            .into_iter()
            .map(|(operation, arguments)| ChangeStep {
                operation: operation.into(),
                arguments,
            })
            .collect(),
    }
}

/// Each new step row (#327) begins, commits as one undo step and reverts
/// to the values it recorded: the whole style, the raster style, and every
/// label override of the layer.
#[test]
fn style_and_label_step_rows_commit_and_revert() {
    let (mut s, _dir, a, _) = session_with_complex_styles();
    let style = s.style_json(&a).unwrap();
    let labels = s.label_overrides(&a).unwrap();
    assert_eq!(labels.len(), 3);
    for (op, step) in [
        (
            "op-simple",
            ("style.simple.set", json!({"layer_id": a, "width": 2})),
        ),
        (
            "op-preset",
            (
                "style.preset.apply",
                json!({"layer_id": a, "preset_id": "land"}),
            ),
        ),
        (
            "op-patch",
            (
                "layer.style.set_patch",
                json!({"layer_id": a, "patch": [
                    {"op": "replace", "path": "/rules/2/symbol/layers/1/size", "value": 12}]}),
            ),
        ),
    ] {
        let record = s.begin_change_set(spec(op, vec![step])).unwrap();
        assert_eq!(record.steps[0].path, "/style", "{op}");
        assert_eq!(
            record.steps[0].before,
            serde_json::from_str::<Value>(&style).unwrap(),
            "{op}"
        );
        let start = s.revision();
        assert!(matches!(
            s.commit_change_set(op).unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(s.revision(), start + 1, "{op}: one undo step");
        assert_ne!(s.style_json(&a).unwrap(), style, "{op}");
        assert!(matches!(
            s.revert_change_set(op).unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(s.style_json(&a).unwrap(), style, "{op}: reverted");
        assert_eq!(s.label_overrides(&a).unwrap(), labels, "{op}");
    }
    // Every override of the layer, and back.
    let record = s
        .begin_change_set(spec(
            "op-labels",
            vec![("label.layer_overrides.remove", json!({"layer_id": a}))],
        ))
        .unwrap();
    assert_eq!(record.steps[0].path, "/labels");
    assert_eq!(
        record.steps[0].before.as_object().unwrap().len(),
        3,
        "{}",
        record.steps[0].before
    );
    s.commit_change_set("op-labels").unwrap();
    assert!(s.label_overrides(&a).unwrap().is_empty());
    let start = s.revision();
    assert!(matches!(
        s.revert_change_set("op-labels").unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.revision(), start + 1, "the revert is one undo step");
    assert_eq!(s.label_overrides(&a).unwrap(), labels, "all three are back");
    // label.simple.set (#731): a layer whose first rule carries a label; the
    // step is a /style step and its manual overrides stay as they are.
    let mut labelled: Value = serde_json::from_str(&style).unwrap();
    labelled["rules"][0]["symbol"]["layers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type": "label", "text": {"sql": "name"}, "size": 9}));
    s.set_style_json(&a, &labelled.to_string()).unwrap();
    let labelled = s.style_json(&a).unwrap();
    let record = s
        .begin_change_set(spec(
            "op-label-size",
            vec![("label.simple.set", json!({"layer_id": a, "size": 12}))],
        ))
        .unwrap();
    assert_eq!(record.steps[0].path, "/style");
    let start = s.revision();
    assert!(matches!(
        s.commit_change_set("op-label-size").unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.revision(), start + 1, "one undo step");
    assert_eq!(s.simple_label(&a).unwrap().unwrap().size, Some(12.0));
    assert_eq!(
        s.label_overrides(&a).unwrap(),
        labels,
        "manual overrides kept"
    );
    assert!(matches!(
        s.revert_change_set("op-label-size").unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    assert_eq!(s.style_json(&a).unwrap(), labelled, "reverted");
    // A raster style.
    let dir = tempfile::tempdir().unwrap();
    let (mut r, id) = raster_session(dir.path());
    let step = (
        "style.raster.set",
        json!({"layer_id": id, "style": {"bands": {"type": "single_band", "band": 1,
               "ramp": "hypsometric", "min": 0, "max": 400}}}),
    );
    let record = r.begin_change_set(spec("op-raster", vec![step])).unwrap();
    assert_eq!(record.steps[0].path, "/raster_style");
    assert_eq!(
        record.steps[0].before,
        result_json(&RasterStyle::default()).unwrap()
    );
    r.commit_change_set("op-raster").unwrap();
    assert_ne!(r.raster_style(&id).unwrap(), RasterStyle::default());
    r.revert_change_set("op-raster").unwrap();
    assert_eq!(r.raster_style(&id).unwrap(), RasterStyle::default());
    // A step that would fail is refused at begin with its problems' paths.
    let bad = s
        .begin_change_set(spec(
            "op-bad",
            vec![(
                "layer.style.set_patch",
                json!({"layer_id": a, "patch": [
                    {"op": "replace", "path": "/rules/0/symbol/layers/0", "value": {"color": "#000000"}}]}),
            )],
        ))
        .unwrap_err();
    let crate::changeset::ChangeSetError::Invalid(found) = bad else {
        panic!("{bad:?}");
    };
    assert_eq!(
        found
            .iter()
            .map(|p| (p.path.as_str(), p.code.as_str()))
            .collect::<Vec<_>>(),
        [("/steps/0/arguments/style/rules/0/symbol/layers/0", "type")]
    );
}

/// Semantic failures keep the same field pointer on whole-style and
/// patch edits, including when either is prepared as a change-set step.
#[test]
fn semantic_style_problems_keep_field_pointers_on_every_surface() {
    let (mut s, _dir, id, _) = session_with_complex_styles();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let original: Value = serde_json::from_str(COMPLEX_STYLE).unwrap();
    let gradient = json!({"kind": {"type": "linear", "angle_deg": 0},
        "stops": [{"offset": 0.8, "color": "#ffffff"}, {"offset": 0.2, "color": "#000000"}]});
    for (layer, suffix) in [
        (json!({"type": "fill", "color": {"sql": " "}}), "/color/sql"),
        (
            json!({"type": "fill", "color": "#ffffff", "gradient": gradient}),
            "/gradient/stops/1/offset",
        ),
        (
            json!({"type": "stroke", "color": "#ffffff", "width": -2}),
            "/width",
        ),
        (
            json!({"type": "stroke", "color": "#ffffff", "width": 2, "dash": [2, -1]}),
            "/dash/1",
        ),
        (
            json!({"type": "stroke", "color": "#ffffff", "width": 2, "smooth": 99}),
            "/smooth",
        ),
        (
            json!({"type": "stroke", "color": "#ffffff", "width": 2,
            "arrows": {"start": false, "end": true, "size": 0}}),
            "/arrows/size",
        ),
        (
            json!({"type": "hatch", "color": "#ffffff", "width": 2, "spacing": 0, "angle_deg": 0}),
            "/spacing",
        ),
        (json!({"type": "pattern", "asset": "../tile.png"}), "/asset"),
        (
            json!({"type": "pattern", "asset": "tile.png", "scale": 0}),
            "/scale",
        ),
        (
            json!({"type": "pattern", "asset": "tile.png", "opacity": 2}),
            "/opacity",
        ),
        (
            json!({"type": "marker", "shape": "circle", "size": -1, "fill": "#ffffff"}),
            "/size",
        ),
        (
            json!({"type": "marker", "shape": "circle", "size": 1, "fill": "#ffffff",
            "stroke": {"color": "#ffffff", "width": -1}}),
            "/stroke/width",
        ),
        (
            json!({"type": "marker", "shape": "circle", "size": 1, "fill": "#ffffff",
            "placement": {"type": "interval", "spacing": 0}}),
            "/placement/spacing",
        ),
        (
            json!({"type": "svg_marker", "asset": "../pin.svg", "size": 1}),
            "/asset",
        ),
        (json!({"type": "label", "text": "x", "size": -1}), "/size"),
        (
            json!({"type": "label", "text": "x", "font": {"family": " "}}),
            "/font/family",
        ),
        (
            json!({"type": "label", "text": "x", "halo": {"color": "#ffffff", "width": -1}}),
            "/halo/width",
        ),
        (
            json!({"type": "label", "text": "x", "placement": {"type": "point", "offset": -1}}),
            "/placement/offset",
        ),
        (
            json!({"type": "label", "text": "x", "placement": {"type": "line", "repeat": -1}}),
            "/placement/repeat",
        ),
    ] {
        let mut style = original.clone();
        // Duplicate rule names must not make the pointer ambiguous.
        style["rules"][2]["name"] = style["rules"][0]["name"].clone();
        style["rules"][2]["symbol"]["layers"][0] = layer;
        let expected = format!("/style/rules/2/symbol/layers/0{suffix}");
        for (operation, arguments) in [
            ("layer.style.set", json!({"layer_id": id, "style": style})),
            (
                "layer.style.set_patch",
                json!({"layer_id": id, "patch": [
                {"op": "replace", "path": "", "value": style}]}),
            ),
        ] {
            let outcome = invoke(&mut s, operation, arguments.clone());
            assert_eq!(
                problems(&outcome),
                [(expected.clone(), "range".into())],
                "{operation} {suffix}: {outcome:?}"
            );
            let error = s
                .begin_change_set(spec("invalid-semantic", vec![(operation, arguments)]))
                .unwrap_err();
            let crate::changeset::ChangeSetError::Invalid(found) = error else {
                panic!("{error:?}")
            };
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].path, format!("/steps/0/arguments{expected}"));
            assert_eq!(found[0].code, "range");
            assert_eq!(s.revision(), revision);
            assert_eq!(s.project_json().unwrap(), before);
            assert!(s.take_change_events().is_empty());
        }
    }
}
