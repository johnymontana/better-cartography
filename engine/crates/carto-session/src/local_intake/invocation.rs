//! One capture/worker/completion path for headless and controlled invocation.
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

pub(crate) enum IntakeCall {
    Describe(LocalIntakeCapture),
    Prepare(LocalIntakeCapture, LocalSelection, Option<String>),
    Existing(Uuid),
}
pub(crate) enum IntakeCompletion {
    Report(Value, &'static str),
    Apply(Box<PreparedIntake>, String),
}
impl IntakeCall {
    pub(crate) fn capture(
        session: &Session,
        args: &mut Arguments,
        operation: &'static str,
        inline: bool,
    ) -> Result<Self, SessionError> {
        let path = args.str("path")?;
        let scratch = args
            .opt_str("scratch_directory")?
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let describe = operation == "data.intake.describe";
        let id = if describe {
            Uuid::new_v4()
        } else {
            args.get("operation_id")?
        };
        let stage = if describe {
            None
        } else {
            let selection = args.get("selection")?;
            let approved = if operation == "data.intake.import" {
                session.check_terrain_write_constraints(
                    &[],
                    crate::constraint_edits::EditIntent::Capability,
                )?;
                let digest = args.str("preview_digest")?;
                if session.local_intake_applied(id, &selection, &digest)? {
                    return Ok(Self::Existing(id));
                }
                Some(digest)
            } else {
                None
            };
            Some((selection, approved))
        };
        let capture = session.capture_local_intake_for(
            Path::new(&path),
            &scratch,
            id,
            TerrainReadControl::new(128 << 20)?,
            inline,
            operation,
        )?;
        Ok(match stage {
            Some((choices, accepted)) => Self::Prepare(capture, choices, accepted),
            None => Self::Describe(capture),
        })
    }
    pub(crate) fn prepare(self) -> Result<IntakeCompletion, SessionError> {
        let (result, summary) = match self {
            Self::Existing(id) => (
                Value::String(id.to_string()),
                "Local intake was already published",
            ),
            Self::Describe(c) => (
                result_json(&c.inspect()?.finish_inspection()?)?,
                "Inspected original dataset and sidecars",
            ),
            Self::Prepare(c, choices, approved) => {
                let staged = c.inspect()?.prepare(choices)?;
                if let Some(digest) = approved {
                    return Ok(IntakeCompletion::Apply(Box::new(staged), digest));
                }
                (
                    result_json(&staged.finish_review()?)?,
                    "Prepared selected source outputs",
                )
            }
        };
        Ok(IntakeCompletion::Report(result, summary))
    }
}
impl IntakeCompletion {
    pub(crate) fn finish(
        self,
        session: &mut Session,
    ) -> Result<(Value, &'static str), SessionError> {
        match self {
            Self::Report(value, summary) => Ok((value, summary)),
            Self::Apply(staged, digest) => Ok((
                Value::String(session.commit_local_intake(*staged, &digest)?.to_string()),
                "Published local intake",
            )),
        }
    }
}
impl Session {
    pub(crate) fn prepare_intake_invocation(
        &self,
        row: &'static Capability,
        request: InvokeRequest,
        args: &mut Arguments,
        registry: Registry,
    ) -> Result<AnalysisInvocation, SessionError> {
        let call = IntakeCall::capture(self, args, row.id, false)?;
        Ok(AnalysisInvocation::new(
            self,
            row,
            request,
            registry,
            move || call.prepare(),
            |s, c| c.finish(s),
        ))
    }
}
