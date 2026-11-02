use crate::{
    Session, SessionError,
    capabilities::registry::{Arguments, Handler, Reply, result_json},
    raster_analysis::*,
};
use carto_terrain::TerrainReadControl;
use serde_json::json;

fn inputs(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.raster_preparation_inputs())?,
        "Local analytical raster sources",
    ))
}
fn header(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let src = s.snapshot_raster_input(a.get("input")?)?;
    Ok(Reply::value(
        json!({"revision":src.revision, "header":src.header(&TerrainReadControl::new(256<<20)?)?}),
        "Read source bands and grid",
    ))
}
fn estimate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let src = s.snapshot_raster_input(a.get("input")?)?;
    Ok(Reply::value(
        json!({"revision":src.revision,"info":src.inspect(a.get("spec")?,&TerrainReadControl::new(256<<20)?)?.info}),
        "Estimated aligned raster preparation",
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
    r: PrepareRasterRequest,
    digest: Option<String>,
) -> Result<Reply, SessionError> {
    if digest.is_some() {
        let mut targets = vec![r.input.layer];
        if let Some(old) = r.replace.and_then(|id| s.project.derived_results.get(&id)) {
            targets.extend(old.outputs.iter().filter_map(|o| o.layer_id))
        }
        s.check_terrain_write_constraints(
            &targets,
            crate::constraint_edits::EditIntent::Capability,
        )?;
    }
    let outcome = match s.begin_raster_for(r, digest.is_none(), true)? {
        BeginRaster::Existing(job) => RasterRunOutcome::ExistingJob {
            id: job.id.to_string(),
            state: job.state,
            diagnostic: job.diagnostic,
        },
        BeginRaster::Applied(receipt) => RasterRunOutcome::Applied { receipt },
        BeginRaster::New(work) => {
            let p = work.prepare()?;
            if let Some(d) = digest {
                RasterRunOutcome::Applied {
                    receipt: s.commit_prepared_raster(p, &d)?,
                }
            } else {
                RasterRunOutcome::Preview {
                    preview: Box::new(p.finish_preview()?),
                }
            }
        }
    };
    Ok(Reply::value(
        result_json(&outcome)?,
        "Prepared raster request settled",
    ))
}
fn export(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let outcome = s.begin_raster_delivery(
        a.get("result_id")?,
        a.get("expected_revision")?,
        a.str("path")?.into(),
        super::data::job_request(a),
        TerrainReadControl::new(64 << 20)?,
        true,
    )?;
    let receipt = match outcome {
        BeginRasterDelivery::Previous(r) => r,
        BeginRasterDelivery::New(work) => work.run()?,
    };
    Ok(Reply::value(
        result_json(&receipt)?,
        "Analytical GeoTIFF delivery",
    ))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.raster.list_inputs", inputs),
    ("data.raster.describe_source", header),
    ("data.raster.check_grid", estimate),
    ("data.raster.preview_preparation", preview),
    ("data.raster.apply_preparation", apply),
    ("data.raster.export", export),
];
