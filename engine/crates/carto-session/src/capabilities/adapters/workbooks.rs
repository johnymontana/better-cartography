use crate::{
    InvokeRequest, Session, SessionError,
    analysis_invocation::AnalysisInvocation,
    capabilities::{
        Capability,
        registry::{Arguments, Handler, Registry, Reply, result_json},
    },
    joins::{JoinReviewCapture, JoinSource, ReviewedTableJoin, TableJoinRequest},
    local_intake::{
        InspectedIntake, LocalIntakeCapture, RangeRequest, ReviewedTableRefresh,
        TableRefreshCapture, TableRefreshRequest,
    },
};
use carto_terrain::TerrainReadControl;
use serde_json::Value;
use std::path::{Path, PathBuf};

enum Work {
    Join(JoinReviewCapture, Option<String>),
    Refresh(TableRefreshCapture, Option<String>),
    Range(LocalIntakeCapture, RangeRequest),
}
enum Completed {
    Review(Value, &'static str),
    Join(ReviewedTableJoin, String),
    Refresh(ReviewedTableRefresh, String),
}

impl Work {
    fn capture(
        s: &Session,
        row: &'static str,
        a: &mut Arguments,
        inline: bool,
    ) -> Result<Self, SessionError> {
        let control = TerrainReadControl::new(128 << 20)?;
        let apply = matches!(
            row,
            "data.join.apply_reviewed" | "data.intake.apply_refresh"
        );
        let digest = apply.then(|| a.str("preview_digest")).transpose()?;
        match row {
            "data.join.preview_keys" | "data.join.apply_reviewed" => {
                let request: TableJoinRequest = a.get("request")?;
                let layer = a.str("layer_id")?;
                let path = a.opt_str("path")?;
                let path_agrees = match (&request.source, path.as_deref()) {
                    (JoinSource::File { path: source }, Some(path)) => source == Path::new(path),
                    (JoinSource::Intake { .. }, None) => true,
                    _ => false,
                };
                if request.layer.to_string() != layer || !path_agrees {
                    return Err(SessionError::Other(
                        "The reviewed layer or source path differs from the explicit target."
                            .into(),
                    ));
                }
                if apply {
                    s.check_terrain_write_constraints(
                        &[request.layer],
                        crate::constraint_edits::EditIntent::Capability,
                    )?;
                }
                Ok(Self::Join(
                    s.capture_table_join_review(request, control)?,
                    digest,
                ))
            }
            _ => {
                let path = a.str("path")?;
                let scratch = a
                    .opt_str("scratch_directory")?
                    .map(PathBuf::from)
                    .unwrap_or_else(std::env::temp_dir);
                if row == "data.intake.preview_range" {
                    Ok(Self::Range(
                        s.capture_local_intake_for(
                            Path::new(&path),
                            &scratch,
                            uuid::Uuid::new_v4(),
                            control,
                            inline,
                            row,
                        )?,
                        a.get("range")?,
                    ))
                } else {
                    let request: TableRefreshRequest = a.get("request")?;
                    if apply {
                        let targets = s
                            .project
                            .local_intakes
                            .get(&request.intake_id)
                            .into_iter()
                            .flat_map(|d| &d.outputs)
                            .filter_map(|o| o.storage.layer_id())
                            .collect::<Vec<_>>();
                        s.check_terrain_write_constraints(
                            &targets,
                            crate::constraint_edits::EditIntent::Capability,
                        )?;
                    }
                    Ok(Self::Refresh(
                        s.capture_table_refresh_for(
                            request,
                            Path::new(&path),
                            &scratch,
                            control,
                            inline,
                            row,
                        )?,
                        digest,
                    ))
                }
            }
        }
    }
    fn run(self) -> Result<Completed, SessionError> {
        Ok(match self {
            Self::Range(capture, range) => {
                let source: InspectedIntake = capture.inspect()?;
                let data = source.preview_range(&range)?;
                source.finish_inspection()?;
                Completed::Review(
                    result_json(&data)?,
                    "Inspected the selected range with its saved-value policy",
                )
            }
            Self::Join(work, digest) => {
                let reviewed = work.run()?;
                match digest {
                    Some(accepted) => Completed::Join(reviewed, accepted),
                    None => Completed::Review(
                        result_json(&reviewed.review)?,
                        "Audited key matches, duplicates and field names",
                    ),
                }
            }
            Self::Refresh(work, digest) => {
                let reviewed = work.run()?;
                match digest {
                    Some(accepted) => Completed::Refresh(reviewed, accepted),
                    None => Completed::Review(
                        result_json(&reviewed.finish_preview()?)?,
                        "Compared saved and incoming workbook generations",
                    ),
                }
            }
        })
    }
}
impl Completed {
    fn finish(self, s: &mut Session) -> Result<(Value, &'static str), SessionError> {
        match self {
            Self::Review(data, label) => Ok((data, label)),
            Self::Join(staged, accepted) => Ok((
                result_json(&s.commit_reviewed_table_join(staged, &accepted)?)?,
                "Joined the reviewed source fields",
            )),
            Self::Refresh(staged, accepted) => Ok((
                result_json(&s.apply_table_refresh(staged, &accepted)?)?,
                "Refreshed the reviewed table generation",
            )),
        }
    }
}

pub(crate) fn prepare_workbook_invocation(
    s: &Session,
    row: &'static Capability,
    request: InvokeRequest,
    args: &mut Arguments,
    registry: Registry,
) -> Result<AnalysisInvocation, SessionError> {
    let work = Work::capture(s, row.id, args, false)?;
    Ok(AnalysisInvocation::new(
        s,
        row,
        request,
        registry,
        move || work.run(),
        |s, completed| completed.finish(s),
    ))
}

fn invoke(s: &mut Session, args: &mut Arguments, row: &'static str) -> Result<Reply, SessionError> {
    let work = Work::capture(s, row, args, true)?;
    let (result, label) = work.run()?.finish(s)?;
    Ok(Reply::value(result, label))
}
fn range(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    invoke(s, a, "data.intake.preview_range")
}
fn preview_join(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    invoke(s, a, "data.join.preview_keys")
}
fn apply_join(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    invoke(s, a, "data.join.apply_reviewed")
}
fn preview_refresh(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    invoke(s, a, "data.intake.preview_refresh")
}
fn apply_refresh(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    invoke(s, a, "data.intake.apply_refresh")
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("data.intake.preview_range", range),
    ("data.join.preview_keys", preview_join),
    ("data.join.apply_reviewed", apply_join),
    ("data.intake.preview_refresh", preview_refresh),
    ("data.intake.apply_refresh", apply_refresh),
];
