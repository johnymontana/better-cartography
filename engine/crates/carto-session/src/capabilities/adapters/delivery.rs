use super::data::{existing, job_request};
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, Started, invoke::Outcome};
use std::path::Path;

fn preview(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.describe_data_export(args.get("request")?)?;
    Ok(Reply::value(
        result_json(&report)?,
        format!(
            "Review {} output layers before writing",
            report.layers.len()
        ),
    ))
}
fn export(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let request = args.get("request")?;
    let path = args.local_path("path")?;
    let review = args.str("review")?;
    let replace = args.bool("replace")?;
    let result = s.export_data_job(
        request,
        &review,
        Path::new(&path),
        replace,
        job_request(args),
    )?;
    Ok(Reply::Outcome(match result {
        Started::New(report) => Outcome::Success {
            revision: s.revision(),
            result: result_json(&report)?,
            summary: format!(
                "Exported {} layers. The file is outside document Undo.",
                report.layers.len()
            ),
        },
        Started::Existing(record) => existing(s, &record),
    }))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.vector.preview", preview),
    ("data.vector.export", export),
];

#[cfg(test)]
#[test]
fn geographic_export_through_registry() {
    use crate::capabilities::conformance::{
        assert_inspect_matches, invoke_approved, session_with_layer,
    };
    use crate::invoke::InvokeRequest;
    use serde_json::json;
    let (mut s, dir, id) = session_with_layer();
    let request = json!({"format":"geojson","discard_zm":false,"layers":[{"layer_id":id,"name":"squares","fields":[{"source":"name","name":"title"}]}]});
    let report = s
        .describe_data_export(serde_json::from_value(request.clone()).unwrap())
        .unwrap();
    assert_inspect_matches(
        &mut s,
        "data.vector.preview",
        json!({"request":request}),
        json!(report),
    );
    let path = dir.path().join("output.geojson");
    let call = InvokeRequest::new(
        "data.vector.export",
        json!({"request":request,"review":report.review,"path":path,"replace":false}),
    )
    .with_idempotency_key(Some("data-export-1".into()));
    let Outcome::Success { result, .. } = invoke_approved(&mut s, call.clone()) else {
        panic!("expected export")
    };
    assert_eq!(result, json!(report));
    let read: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(read["features"][0]["properties"], json!({"title":"a"}));
    assert_eq!(read["features"][0]["geometry"]["type"], "Polygon");
    let Outcome::Success { result, .. } = invoke_approved(&mut s, call) else {
        panic!("expected retry")
    };
    assert_eq!(result["existing"], true);
    assert_eq!(s.revision(), report.revision);
}
