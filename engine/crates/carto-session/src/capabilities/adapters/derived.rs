//! Use the exact operation receipt returned by preview. No SQL or cache path
//! can be supplied by a caller.
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

fn list(session: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let results = session.derived_list()?;
    Ok(Reply::value(
        result_json(&results)?,
        format!("{} saved extracts", results.len()),
    ))
}

fn describe(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let estimate = session.derived_estimate(args.get("request")?)?;
    Ok(Reply::value(
        result_json(&estimate)?,
        format!("At most {} features", estimate.maximum_rows),
    ))
}

// The host may issue Stop without taking the session lock. Forward that
// run's signal while computing. History checks the same control at commit.
pub(super) fn controlled<T>(
    session: &mut Session,
    work: impl FnOnce(&mut Session, Arc<AtomicBool>) -> Result<T, SessionError>,
) -> Result<T, SessionError> {
    let token = Arc::new(AtomicBool::new(false));
    let Some(run) = session.active_agent_control.clone() else {
        return work(session, token);
    };
    std::thread::scope(|scope| {
        let (done, signal) = mpsc::channel::<()>();
        let cancel = token.clone();
        let _watcher = std::thread::Builder::new()
            .name("preparation-stop".into())
            .spawn_scoped(scope, move || {
                while !run.is_stopped() {
                    if !matches!(
                        signal.recv_timeout(Duration::from_millis(20)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        return;
                    }
                }
                cancel.store(true, Ordering::Release);
            })
            .map_err(|e| SessionError::Other(e.to_string()))?;
        let result = work(session, token);
        drop(done);
        result
    })
}

fn projection(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let key: String = args.get("key_column")?;
    let suggestion = session.suggest_spatial_crs(
        id.parse().map_err(|_| SessionError::LayerNotFound(id))?,
        &key,
    )?;
    Ok(Reply::value(result_json(&suggestion)?, suggestion.reason))
}

fn check(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let request = args.get("request")?;
    let report = controlled(session, |s, cancel| {
        s.geometry_check_with_cancel(request, cancel)
    })?;
    Ok(Reply::value(
        result_json(&report)?,
        format!(
            "{} invalid geometries and {} total diagnostics",
            report.findings.invalid, report.findings.problem_count
        ),
    ))
}

fn preview(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let request = args.get("request")?;
    let report = controlled(session, |s, cancel| {
        s.derived_prepare_with_cancel(request, cancel)
    })?;
    Ok(Reply::value(
        result_json(&report)?,
        format!(
            "{} rows, {} added, {} changed, {} removed, {} conflicts",
            report.rows,
            report.added,
            report.changed,
            report.removed,
            report.conflicts.len()
        ),
    ))
}

fn apply(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let report = args.get("report")?;
    let result = controlled(session, |s, cancel| {
        s.derived_apply_with_cancel(&report, cancel)
    })?;
    Ok(Reply::value(
        result_json(&result)?,
        format!("Extract layer {}", result.layer),
    ))
}

fn coverage_get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let state = controlled(s, |s, cancel| s.coverage_get(&id, cancel))?;
    Ok(Reply::value(
        result_json(&state)?,
        "Named scale variants and stale generations",
    ))
}
fn coverage_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let request = a.get("request")?;
    let preview = controlled(s, |s, cancel| s.coverage_preview(&id, request, cancel))?;
    Ok(Reply::value(
        result_json(&preview)?,
        "Review scale representation",
    ))
}
fn coverage_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let review = a.get("review")?;
    let result = controlled(s, |s, cancel| s.coverage_apply(&id, review, cancel))?;
    Ok(Reply::value(
        result_json(&result)?,
        "Published scale representation",
    ))
}

fn editable_get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let state = controlled(s, |s, cancel| s.editable_get(&id, cancel))?;
    Ok(Reply::value(
        result_json(&state)?,
        "Local features and source changes",
    ))
}
fn editable_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let request = a.get("request")?;
    let preview = controlled(s, |s, cancel| s.editable_preview(&id, request, cancel))?;
    Ok(Reply::value(
        result_json(&preview)?,
        "Review local geographic edit",
    ))
}
fn editable_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let review = a.get("review")?;
    let result = controlled(s, |s, cancel| s.editable_apply(&id, review, cancel))?;
    Ok(Reply::value(
        result_json(&result)?,
        "Published local geographic edit",
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.coverage.get", coverage_get),
    ("data.coverage.preview", coverage_preview),
    ("data.coverage.apply", coverage_apply),
    ("data.editable.get", editable_get),
    ("data.editable.preview", editable_preview),
    ("data.editable.apply", editable_apply),
    ("data.projection.describe", projection),
    ("data.geometry.check", check),
    ("data.derived.list", list),
    ("data.derived.describe", describe),
    ("data.derived.preview", preview),
    ("data.derived.apply", apply),
];

#[cfg(test)]
mod tests {
    use crate::capabilities::conformance::{
        assert_inspect_matches, assert_reads_every_argument, invoke_approved, session_with_layer,
    };
    use crate::derived::DerivedRequest;
    use crate::{InvokeRequest, Outcome};
    use serde_json::json;

    #[test]
    fn measurement_tools_through_the_registry() {
        let (mut s, _dir, id) = session_with_layer();
        let suggestion = s.suggest_spatial_crs(id.parse().unwrap(), "name").unwrap();
        let args = json!({"layer_id":id,"key_column":"name"});
        assert_inspect_matches(
            &mut s,
            "data.projection.describe",
            args.clone(),
            json!(suggestion),
        );
        assert_reads_every_argument(&mut s, "data.projection.describe", args);
        let input:DerivedRequest=serde_json::from_value(json!({
            "source":id,"name":"Measured","key_column":"name","process":{
                "processing_epsg":3857,"operation":{"kind":"measure","method":"planar","unit":"metres"}
            }
        })).unwrap();
        let report = s.derived_prepare(input.clone()).unwrap();
        assert!(
            report
                .process
                .as_ref()
                .unwrap()
                .distance
                .as_ref()
                .unwrap()
                .samples[0]
                .area
                .unwrap()
                > 0.
        );
        assert_inspect_matches(
            &mut s,
            "data.derived.preview",
            json!({"request":input}),
            json!(report),
        );
    }

    #[test]
    fn geometry_check_through_the_registry() {
        let (mut s, _dir, id) = session_with_layer();
        let input = crate::derived::GeometryCheckRequest {
            source: id.parse().unwrap(),
            key_column: "name".into(),
            coverage_tolerance: Some(0.),
        };
        let expected = s.geometry_check(input.clone()).unwrap();
        assert!(expected.findings.coverage_checked);
        let args = json!({"request":input});
        assert_inspect_matches(&mut s, "data.geometry.check", args.clone(), json!(expected));
        assert_reads_every_argument(&mut s, "data.geometry.check", args);
    }

    #[test]
    fn spatial_join_through_the_registry() {
        let fixtures =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/m5.5");
        let mut s = crate::Session::new("Location joins");
        let id = s
            .import_vector(&fixtures.join("join-points.geojson"), Some("Sites"))
            .unwrap()
            .id;
        let second = s
            .import_vector(&fixtures.join("join-zones.geojson"), Some("Zones"))
            .unwrap()
            .id;
        s.take_change_events();
        let input:DerivedRequest=serde_json::from_value(json!({
            "source":id,"name":"Spatial join","key_column":"point_id","process":{
                "processing_epsg":3857,"operation":{"kind":"by_location","predicate":"covered_by",
                "other":{"layer":second,"key_column":"area_id"},"output":{"mode":"summary","aggregates":[
                  {"field":"value","function":"sum","output":"zone_sum"}
                ]}}
            }
        })).unwrap();
        let report = s.derived_prepare(input.clone()).unwrap();
        let matches = report.process.as_ref().unwrap().location.as_ref().unwrap();
        assert_eq!(matches.selected_keys, ["corner", "edge", "inside", "tie"]);
        assert_eq!(
            (
                matches.pairs,
                matches.multiple,
                matches.unmatched,
                matches.nulls[0].excluded
            ),
            (6, 2, 1, 2)
        );
        assert_eq!(report.rows, 5);
        assert_inspect_matches(
            &mut s,
            "data.derived.preview",
            json!({"request":input}),
            json!(report),
        );
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new("data.derived.apply", json!({"report":report})),
        );
        let Outcome::Success { result, .. } = outcome else {
            panic!("approved join failed")
        };
        assert_eq!(result["report"], json!(report));
    }

    #[test]
    fn vector_tools_through_the_registry() {
        let (mut s, _dir, id) = session_with_layer();
        let input:DerivedRequest=serde_json::from_value(json!({
            "source":id,"name":"Projected","key_column":"name","process":{
                "processing_epsg":3857,"decimal_places":3,"operation":{"kind":"extract","filter":{"field":"name","comparison":"equal","value":"a"}}
            }
        })).unwrap();
        let report = s.derived_prepare(input.clone()).unwrap();
        assert_eq!(report.rows, 1);
        assert_eq!(report.crs, "EPSG:3857");
        assert_inspect_matches(
            &mut s,
            "data.derived.preview",
            json!({"request":input}),
            json!(report),
        );
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new("data.derived.apply", json!({"report":report})),
        );
        assert!(matches!(outcome, Outcome::Success { .. }));
    }

    #[test]
    fn derived_extract_round_trip_through_the_registry() {
        let (mut s, _dir, id) = session_with_layer();
        let input = DerivedRequest {
            source: id.parse().unwrap(),
            key_column: "name".into(),
            keys: Some(vec!["a".into()]),
            name: "Selected squares".into(),
            replace: None,
            repair: false,
            sample: None,
            process: None,
        };
        let args = json!({"request":input});
        let estimate = s.derived_estimate(input.clone()).unwrap();
        let report = s.derived_prepare(input.clone()).unwrap();
        assert_inspect_matches(&mut s, "data.derived.list", json!({}), json!([]));
        assert_inspect_matches(
            &mut s,
            "data.derived.describe",
            args.clone(),
            json!(estimate),
        );
        assert_inspect_matches(&mut s, "data.derived.preview", args.clone(), json!(report));
        assert_reads_every_argument(&mut s, "data.derived.describe", args.clone());
        assert_reads_every_argument(&mut s, "data.derived.preview", args);
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new("data.derived.apply", json!({"report": report})),
        );
        let Outcome::Success { result, .. } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(result["report"], json!(report));
        assert_eq!(s.list_layers().len(), 2);
        assert_eq!(s.derived_list().unwrap().len(), 1);
        s.undo().unwrap();
        assert_eq!(s.list_layers().len(), 1);
        let report = s.derived_prepare(input).unwrap();
        assert_reads_every_argument(&mut s, "data.derived.apply", json!({"report":report}));
    }
}
