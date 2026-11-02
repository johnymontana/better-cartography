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
// Native and controlled jobs both prepare privately. The synchronous CLI
// adapter drives the same calls without an app-owned document lock.
enum Request {
    Header(RasterSourceSnapshot),
    Estimate(RasterSourceSnapshot, Box<RasterPreparation>),
    Prepare(BeginRaster, Option<String>),
    Export(BeginRasterDelivery),
}
enum Completion {
    Report(serde_json::Value, &'static str),
    Publish(Box<StagedRaster>, String),
    Deliver(Box<StagedRasterDelivery>),
}
impl Request {
    fn capture(
        s: &Session,
        id: &str,
        a: &mut Arguments,
        inline: bool,
    ) -> Result<Self, SessionError> {
        Ok(match id {
            "data.raster.describe_source" => {
                Self::Header(s.snapshot_raster_input(a.get("input")?)?)
            }
            "data.raster.check_grid" => Self::Estimate(
                s.snapshot_raster_input(a.get("input")?)?,
                Box::new(a.get("spec")?),
            ),
            "data.raster.export" => Self::Export(s.begin_raster_delivery(
                a.get("result_id")?,
                a.get("expected_revision")?,
                a.str("path")?.into(),
                super::data::job_request(a),
                TerrainReadControl::new(64 << 20)?,
                inline,
            )?),
            "data.raster.preview_preparation" | "data.raster.apply_preparation" => {
                let request: PrepareRasterRequest = a.get("request")?;
                let accepted = (id == "data.raster.apply_preparation")
                    .then(|| a.str("preview_digest"))
                    .transpose()?;
                if accepted.is_some() {
                    let mut targets = vec![request.input.layer];
                    if let Some(old) = request
                        .replace
                        .and_then(|id| s.project.derived_results.get(&id))
                    {
                        targets.extend(old.outputs.iter().filter_map(|o| o.layer_id));
                    }
                    s.check_terrain_write_constraints(
                        &targets,
                        crate::constraint_edits::EditIntent::Capability,
                    )?;
                }
                Self::Prepare(
                    s.begin_raster_for(request, accepted.is_none(), inline)?,
                    accepted,
                )
            }
            _ => {
                return Err(SessionError::Other(
                    "Unknown raster analysis operation".into(),
                ));
            }
        })
    }
    fn prepare(self) -> Result<Completion, SessionError> {
        let (value, label) = match self {
            Self::Header(src) => (
                json!({"revision":src.revision,"header":src.header(&TerrainReadControl::new(256<<20)?)?}),
                "Read source bands and grid",
            ),
            Self::Estimate(src, spec) => (
                json!({"revision":src.revision,"info":src.inspect(*spec,&TerrainReadControl::new(256<<20)?)?.info}),
                "Estimated aligned raster preparation",
            ),
            Self::Export(started) => match started {
                BeginRasterDelivery::Previous(r) => (result_json(&r)?, "Previous GeoTIFF delivery"),
                BeginRasterDelivery::New(work) => {
                    return Ok(Completion::Deliver(Box::new(work.stage()?)));
                }
            },
            Self::Prepare(begun, accepted) => {
                let outcome = match begun {
                    BeginRaster::Existing(job) => RasterRunOutcome::ExistingJob {
                        id: job.id.to_string(),
                        state: job.state,
                        diagnostic: job.diagnostic,
                    },
                    BeginRaster::Applied(receipt) => RasterRunOutcome::Applied { receipt },
                    BeginRaster::New(w) => {
                        let staged = w.prepare()?;
                        if let Some(digest) = accepted {
                            return Ok(Completion::Publish(Box::new(staged), digest));
                        }
                        RasterRunOutcome::Preview {
                            preview: Box::new(staged.finish_preview()?),
                        }
                    }
                };
                (result_json(&outcome)?, "Prepared raster request settled")
            }
        };
        Ok(Completion::Report(value, label))
    }
}
impl Completion {
    fn finish(self, s: &mut Session) -> Result<(serde_json::Value, &'static str), SessionError> {
        Ok(match self {
            Self::Report(v, t) => (v, t),
            Self::Publish(stage, digest) => (
                result_json(&RasterRunOutcome::Applied {
                    receipt: s.commit_prepared_raster(*stage, &digest)?,
                })?,
                "Published the reviewed raster",
            ),
            Self::Deliver(stage) => (
                result_json(&stage.publish()?)?,
                "Analytical GeoTIFF delivery",
            ),
        })
    }
}
impl Session {
    pub(crate) fn prepare_raster_invocation(
        &self,
        row: &'static crate::capabilities::Capability,
        request: crate::InvokeRequest,
        args: &mut Arguments,
        registry: crate::capabilities::registry::Registry,
    ) -> Result<crate::analysis_invocation::AnalysisInvocation, SessionError> {
        let operation = Request::capture(self, row.id, args, false)?;
        Ok(crate::analysis_invocation::AnalysisInvocation::new(
            self,
            row,
            request,
            registry,
            move || operation.prepare(),
            |s, completion| completion.finish(s),
        ))
    }
}
fn dispatch(s: &mut Session, a: &mut Arguments, id: &str) -> Result<Reply, SessionError> {
    let (v, t) = Request::capture(s, id, a, true)?.prepare()?.finish(s)?;
    Ok(Reply::value(v, t))
}
fn estimate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    dispatch(s, a, "data.raster.check_grid")
}
fn header(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    dispatch(s, a, "data.raster.describe_source")
}
fn export(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    dispatch(s, a, "data.raster.export")
}
fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    dispatch(s, a, "data.raster.preview_preparation")
}
fn apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    dispatch(s, a, "data.raster.apply_preparation")
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.raster.list_inputs", inputs),
    ("data.raster.describe_source", header),
    ("data.raster.check_grid", estimate),
    ("data.raster.preview_preparation", preview),
    ("data.raster.apply_preparation", apply),
    ("data.raster.export", export),
];
