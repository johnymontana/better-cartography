use super::*;
use crate::capabilities::registry::{Arguments, result_json};
use carto_data::derived_result::geographic::{GeographicPage, GeographicQuery};
use serde_json::Value;

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GeographicOutcome {
    Inspection { revision: u64, page: GeographicPage },
    Preview { review: Box<ForkReview> },
    Applied { layer: LayerId },
}
pub(crate) enum Call {
    Read(Box<GeographicInspection>, GeographicQuery),
    Change(BeginGeographicEdit, Option<String>),
}
pub(crate) enum Completion {
    Report(GeographicOutcome),
    Publish(Box<ReviewedGeographicEdit>, String),
}
impl Call {
    pub(crate) fn capture(
        s: &Session,
        args: &mut Arguments,
        row: &str,
    ) -> Result<Self, SessionError> {
        if row == "data.geographic.get" {
            return Ok(Self::Read(
                Box::new(s.snapshot_geographic_inspection(args.get("layer")?)?),
                args.get("query")?,
            ));
        }
        let request: GeographicRequest = args.get("request")?;
        let accepted = if row == "data.geographic.apply" {
            let targets = match request.action {
                GeographicAction::Fork { .. } => vec![],
                _ => vec![request.target()],
            };
            s.check_terrain_write_constraints(
                &targets,
                crate::constraint_edits::EditIntent::Capability,
            )?;
            Some(args.str("preview_digest")?)
        } else {
            None
        };
        Ok(Self::Change(s.begin_geographic_edit(request)?, accepted))
    }
    pub(crate) fn prepare(self) -> Result<Completion, SessionError> {
        match self {
            Self::Read(s, query) => {
                let (revision, page) = s.read(query, &TerrainReadControl::new(128 << 20)?)?;
                Ok(Completion::Report(GeographicOutcome::Inspection {
                    revision,
                    page,
                }))
            }
            Self::Change(BeginGeographicEdit::Applied(layer), _) => {
                Ok(Completion::Report(GeographicOutcome::Applied { layer }))
            }
            Self::Change(BeginGeographicEdit::New(work), accepted) => {
                let prepared = work.prepare()?;
                Ok(if let Some(digest) = accepted {
                    Completion::Publish(Box::new(prepared), digest)
                } else {
                    Completion::Report(GeographicOutcome::Preview {
                        review: Box::new(prepared.review.clone()),
                    })
                })
            }
        }
    }
}
impl Completion {
    pub(crate) fn finish(self, s: &mut Session) -> Result<(Value, &'static str), SessionError> {
        let outcome = match self {
            Self::Report(report) => report,
            Self::Publish(prepared, digest) => GeographicOutcome::Applied {
                layer: s.commit_geographic_edit(*prepared, &digest)?,
            },
        };
        let message = match &outcome {
            GeographicOutcome::Inspection { .. } => "Inspected the geographic layer",
            GeographicOutcome::Preview { .. } => "Prepared the geographic change for review",
            GeographicOutcome::Applied { .. } => "Published the reviewed geographic change",
        };
        Ok((result_json(&outcome)?, message))
    }
}
