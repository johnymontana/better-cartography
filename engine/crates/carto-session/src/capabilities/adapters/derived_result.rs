use crate::{
    Session, SessionError,
    capabilities::registry::{Arguments, Handler, Reply, result_json},
    derived_result::*,
};
use carto_terrain::TerrainReadControl;

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.result_summaries())?,
        "Saved analysis results",
    ))
}
fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id: ResultId = a.get("result_id")?;
    let r = s
        .inspect_results()
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| SessionError::Other("Unknown result ID".into()))?;
    Ok(Reply::value(
        result_json(r)?,
        "Saved recipe, inputs and outputs",
    ))
}
fn status(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let r = s
        .snapshot_result_status(a.get("result_id")?)?
        .read(&TerrainReadControl::new(256 << 20)?)?;
    Ok(Reply::value(
        result_json(&r)?,
        "Compared current inputs with the result",
    ))
}
fn estimate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let (_, r) = s
        .snapshot_extract_inspection(a.get("source")?, a.str("key_column")?)?
        .estimate(&TerrainReadControl::new(256 << 20)?)?;
    Ok(Reply::value(
        result_json(&r)?,
        "Estimated features and source bytes",
    ))
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a.get("request")?, None)
}
fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run(s, a.get("request")?, Some(a.str("preview_digest")?))
}
fn run(
    s: &mut Session,
    request: ExtractResultRequest,
    accepted: Option<String>,
) -> Result<Reply, SessionError> {
    if accepted.is_some() {
        let mut targets = vec![request.source];
        if let Some(id) = request.replace
            && let Some(result) = s.project.derived_results.get(&id)
        {
            targets.extend(result.outputs.iter().filter_map(|o| o.layer_id));
        }
        s.check_terrain_write_constraints(
            &targets,
            crate::constraint_edits::EditIntent::Capability,
        )?;
    }
    let (outcome, label) = match s.begin_extract_for(request, accepted.is_none(), true)? {
        BeginExtract::Existing(job) => (
            ResultRunOutcome::ExistingJob {
                id: job.id.to_string(),
                state: job.state,
                diagnostic: job.diagnostic,
            },
            "Previous analysis request",
        ),
        BeginExtract::Applied(receipt) => (
            ResultRunOutcome::Applied { receipt },
            "Previously published result",
        ),
        BeginExtract::New(snapshot) => {
            let prepared = snapshot.prepare()?;
            match accepted {
                Some(digest) => (
                    ResultRunOutcome::Applied {
                        receipt: s.commit_extract_result(prepared, &digest)?,
                    },
                    "Published the reviewed result",
                ),
                None => (
                    ResultRunOutcome::Preview {
                        preview: Box::new(prepared.finish_preview()?),
                    },
                    "Prepared result for review",
                ),
            }
        }
    };
    Ok(Reply::value(result_json(&outcome)?, label))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.result.list", list),
    ("data.result.get", get),
    ("data.result.check", status),
    ("data.result.check_estimate", estimate),
    ("data.result.preview", preview),
    ("data.result.apply", apply),
];
