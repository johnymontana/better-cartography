//! `label.*` (#327): label overrides by feature id, the labels the last
//! canvas frame placed, and `view.feature.query`, the feature hit-test that
//! gives the stable `(layer_id, feature_id)` pairs these rows take.

use serde_json::json;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{Bbox, FeatureProbe, LabelOverride, Session, SessionError};

/// The most features `view.feature.query` returns, and its default.
pub(crate) const MAX_FEATURE_HITS: u64 = 1000;
pub(crate) const DEFAULT_FEATURE_HITS: u64 = 100;

fn changed(changed: bool, yes: &str, no: &str) -> Reply {
    Reply::value(changed, if changed { yes } else { no })
}

fn list(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let overrides = s.label_overrides(&id)?;
    let summary = format!("{} label override(s)", overrides.len());
    let rows: Vec<_> = overrides
        .iter()
        .map(|(feature_id, o)| Ok(json!({"feature_id": feature_id, "override": result_json(o)?})))
        .collect::<Result<_, SessionError>>()?;
    Ok(Reply::value(rows, summary))
}

fn simple_get(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let simple = s.simple_label(&id)?;
    let summary = if simple.is_some() {
        "The first label layer's size, colour and halo width"
    } else {
        "The first rule has no label layer, or its size, colour or halo width is SQL"
    };
    Ok(Reply::value(result_json(&simple)?, summary))
}

fn simple_set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let simple = crate::changeset::simple_label_arguments(args)?;
    let command = s.prepare_simple_label(&id, &simple)?;
    Ok(changed(
        s.execute_command(command)?,
        "Labels changed",
        "Labels unchanged",
    ))
}

fn set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let feature_id: i64 = args.get("feature_id")?;
    let label_override: LabelOverride = args.get("override")?;
    // JSON cannot carry a non-finite number, but a caller building the
    // value in code can: refuse it where it is, before the engine does.
    if label_override
        .position
        .is_some_and(|p| p.iter().any(|v| !v.is_finite()))
    {
        return Ok(Reply::Outcome(Outcome::problem(
            "/override/position",
            "nonfinite",
            "a label's position is two finite numbers",
        )));
    }
    if label_override.rotation_deg.is_some_and(|r| !r.is_finite()) {
        return Ok(Reply::Outcome(Outcome::problem(
            "/override/rotation_deg",
            "nonfinite",
            "a label's rotation is a finite number of degrees",
        )));
    }
    let command = s.prepare_label_override(&id, feature_id, label_override)?;
    Ok(changed(
        s.execute_command(command)?,
        "Label override set",
        "Label override unchanged",
    ))
}

fn remove(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let feature_id: i64 = args.get("feature_id")?;
    let command = s.prepare_clear_label_override(&id, feature_id)?;
    Ok(changed(
        s.execute_command(command)?,
        "Label back to automatic placement",
        "The label had no override",
    ))
}

fn remove_all(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let command = s.prepare_clear_label_overrides(&id)?;
    Ok(changed(
        s.execute_command(command)?,
        "Every label of the layer back to automatic placement",
        "The layer had no label overrides",
    ))
}

/// Empty before the first canvas frame, as `Session::placed_labels` is.
fn placed(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    if let Some(id) = args.opt::<Option<String>>("preview_id")?.flatten() {
        return Ok(match s.label_placement_diagnostics(&id) {
            Ok(diagnostics) => Reply::value(
                result_json(&diagnostics)?,
                "Measured CPU/Final preview diagnostics; not the Metal canvas",
            ),
            Err(error) => Reply::Outcome(error.into_outcome()),
        });
    }
    let labels = s.placed_labels();
    let summary = if s.canvas_frame_drawn() {
        format!("{} label(s) on the last canvas frame", labels.len())
    } else {
        "No canvas frame has been drawn yet".to_string()
    };
    Ok(Reply::value(result_json(&labels)?, summary))
}

fn anchor(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let x = args.f64("x")?;
    let y = args.f64("y")?;
    if !s.canvas_frame_drawn() {
        // A layer that is not there is still the caller's to fix first.
        s.style(&id)?;
        return Ok(Reply::Outcome(Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.metal_device".into(),
            scope: "label.anchor.get".into(),
        }));
    }
    let point = s.label_anchor_from_canvas(&id, x, y)?;
    Ok(Reply::value(
        result_json(&point)?,
        "The canvas point in the layer's CRS",
    ))
}

fn query(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let layer_ids: Option<Vec<String>> = args.opt("layer_ids")?;
    let point: Option<Vec<f64>> = args.opt("point")?;
    let tolerance = args.opt_f64("tolerance")?;
    let rect: Option<Bbox> = args.opt("rect")?;
    let limit = args.opt_u64("limit")?;
    let probe = match (point, rect) {
        (Some(p), None) => {
            let [x, y] = p[..] else {
                return Err(args.refuse(
                    "point",
                    "range",
                    format!("a point is [x, y], not {} number(s)", p.len()),
                ));
            };
            let tolerance = tolerance.unwrap_or(0.0);
            if !(tolerance.is_finite() && tolerance >= 0.0) {
                return Err(args.refuse(
                    "tolerance",
                    "range",
                    format!("a tolerance is 0 or more map units, not {tolerance}"),
                ));
            }
            FeatureProbe::Point { x, y, tolerance }
        }
        (None, Some(b)) => {
            if tolerance.is_some() {
                return Err(args.refuse(
                    "tolerance",
                    "format",
                    "a tolerance goes with a point, not a rect".into(),
                ));
            }
            if b.min_x > b.max_x || b.min_y > b.max_y {
                return Err(args.refuse(
                    "rect",
                    "range",
                    "a rect has min_x <= max_x and min_y <= max_y".into(),
                ));
            }
            FeatureProbe::Rect(b)
        }
        _ => {
            return Ok(Reply::Outcome(Outcome::problem(
                "/point",
                "missing_required",
                "give exactly one of point ([x, y] in the map CRS) and rect",
            )));
        }
    };
    let limit = limit.unwrap_or(DEFAULT_FEATURE_HITS);
    if !(1..=MAX_FEATURE_HITS).contains(&limit) {
        return Err(args.refuse(
            "limit",
            "range",
            format!("a limit is 1 to {MAX_FEATURE_HITS}, not {limit}"),
        ));
    }
    let hits = s.features_at(layer_ids.as_deref(), probe, limit as usize)?;
    let summary = format!(
        "{} feature(s){}",
        hits.features.len(),
        if hits.truncated {
            ", more not listed"
        } else {
            ""
        }
    );
    Ok(Reply::value(result_json(&hits)?, summary))
}

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let options = crate::LabelPreviewOptions {
        width: a.get("width")?,
        height: a.get("height")?,
        extent: a.opt::<Option<Bbox>>("extent")?.flatten(),
    };
    let result = (|| {
        let completed = s.capture_label_preview(options)?.run()?;
        s.finish_label_preview(completed)
    })();
    Ok(match result {
        Ok(preview) => Reply::Transport(preview.into()),
        Err(error) => Reply::Outcome(error.into_outcome()),
    })
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("label.preview.render", preview),
    ("label.anchor.get", anchor),
    ("label.layer_overrides.remove", remove_all),
    ("label.override.list", list),
    ("label.override.remove", remove),
    ("label.override.set", set),
    ("label.placed.list", placed),
    ("label.simple.get", simple_get),
    ("label.simple.set", simple_set),
    ("view.feature.query", query),
];

#[cfg(test)]
mod tests;
