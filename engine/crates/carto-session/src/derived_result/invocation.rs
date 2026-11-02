//! The synchronous dispatcher and host worker use the same extraction.
use super::*;
use crate::{
    InvokeRequest,
    analysis_invocation::AnalysisInvocation,
    capabilities::{
        Capability,
        registry::{Arguments, Registry, result_json},
    },
};
use serde_json::Value;

pub(crate) struct ExtractCall {
    begin: BeginExtract,
    accepted: Option<String>,
}
pub(crate) enum ExtractCompletion {
    Report(ResultRunOutcome, &'static str),
    Apply(Box<PreparedResult>, String),
}

impl ExtractCall {
    pub(crate) fn capture(
        session: &Session,
        args: &mut Arguments,
        operation: &str,
        inline: bool,
    ) -> Result<Self, SessionError> {
        let apply = matches!(
            operation,
            "data.result.apply" | "data.geometry.apply_repair"
        );
        let accepted = apply.then(|| args.str("preview_digest")).transpose()?;
        let check = |source: LayerId, replace: Option<ResultId>| -> Result<(), SessionError> {
            if apply {
                let mut targets = vec![source];
                if let Some(old) = replace.and_then(|id| session.project.derived_results.get(&id)) {
                    targets.extend(old.outputs.iter().filter_map(|o| o.layer_id));
                }
                session.check_terrain_write_constraints(
                    &targets,
                    crate::constraint_edits::EditIntent::Capability,
                )?;
            }
            Ok(())
        };
        let begin = match operation {
            "data.geometry.preview_repair" | "data.geometry.apply_repair" => {
                let spec: RepairGeometryRequest = args.get("request")?;
                check(spec.source, spec.replace)?;
                session.begin_geometry_repair(spec, !apply, inline)?
            }
            _ => {
                let spec: ExtractResultRequest = args.get("request")?;
                check(spec.source, spec.replace)?;
                session.begin_extract_for(spec, !apply, inline)?
            }
        };
        Ok(Self { begin, accepted })
    }

    pub(crate) fn prepare(self) -> Result<ExtractCompletion, SessionError> {
        let (outcome, summary) = match self.begin {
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
                let staged = snapshot.prepare()?;
                if let Some(digest) = self.accepted {
                    return Ok(ExtractCompletion::Apply(Box::new(staged), digest));
                }
                (
                    ResultRunOutcome::Preview {
                        preview: Box::new(staged.finish_preview()?),
                    },
                    "Prepared result for review",
                )
            }
        };
        Ok(ExtractCompletion::Report(outcome, summary))
    }
}
impl ExtractCompletion {
    pub(crate) fn finish(
        self,
        session: &mut Session,
    ) -> Result<(Value, &'static str), SessionError> {
        let (outcome, summary) = match self {
            Self::Report(outcome, summary) => (outcome, summary),
            Self::Apply(staged, digest) => (
                ResultRunOutcome::Applied {
                    receipt: session.commit_extract_result(*staged, &digest)?,
                },
                "Published the reviewed result",
            ),
        };
        Ok((result_json(&outcome)?, summary))
    }
}
impl Session {
    pub(crate) fn prepare_extract_invocation(
        &self,
        row: &'static Capability,
        request: InvokeRequest,
        args: &mut Arguments,
        registry: Registry,
    ) -> Result<AnalysisInvocation, SessionError> {
        match row.id {
            "data.geometry.check" => {
                let snapshot = self.snapshot_extract_table(args.get("source")?)?;
                let key = args.str("key_column")?;
                let gap = args.opt_f64("coverage_gap_width")?;
                Ok(AnalysisInvocation::new(
                    self,
                    row,
                    request,
                    registry,
                    move || {
                        snapshot.inspect_geometry(&key, gap, &TerrainReadControl::new(256 << 20)?)
                    },
                    |_, report| {
                        Ok((
                            result_json(&report)?,
                            "Inspected individual geometries and requested coverage",
                        ))
                    },
                ))
            }
            "data.result.check" => {
                let snapshot = self.snapshot_result_status(args.get("result_id")?)?;
                Ok(AnalysisInvocation::new(
                    self,
                    row,
                    request,
                    registry,
                    move || snapshot.read(&TerrainReadControl::new(256 << 20)?),
                    |_, report| {
                        Ok((
                            result_json(&report)?,
                            "Compared current inputs with the result",
                        ))
                    },
                ))
            }
            "data.result.check_estimate" => {
                let snapshot =
                    self.snapshot_extract_inspection(args.get("source")?, args.str("key_column")?)?;
                Ok(AnalysisInvocation::new(
                    self,
                    row,
                    request,
                    registry,
                    move || snapshot.estimate(&TerrainReadControl::new(256 << 20)?),
                    |_, (_, report)| {
                        Ok((result_json(&report)?, "Estimated features and source bytes"))
                    },
                ))
            }
            _ => {
                let call = ExtractCall::capture(self, args, row.id, false)?;
                Ok(AnalysisInvocation::new(
                    self,
                    row,
                    request,
                    registry,
                    move || call.prepare(),
                    |s, completed| completed.finish(s),
                ))
            }
        }
    }
}
