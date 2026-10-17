//! A proposal's full ephemeral lifetime in one CLI process.
use anyhow::{Context, Result};
use carto_session::{Outcome, ProposalPreviewOptions, ProposalSpec};
use clap::{Args, ValueEnum};
use std::{io::Read, path::PathBuf};
#[derive(Clone, Copy, ValueEnum)]
pub enum Decision {
    Preview,
    Apply,
    Discard,
}
#[derive(Args)]
pub struct ProposalArgs {
    package: PathBuf,
    #[arg(long, allow_hyphen_values = true)]
    spec: String,
    #[arg(long)]
    before: PathBuf,
    #[arg(long)]
    after: PathBuf,
    #[arg(long, value_enum, default_value = "preview")]
    decision: Decision,
    #[arg(long)]
    expected_revision: Option<u64>,
}
pub fn run(args: ProposalArgs, events: bool) -> Result<()> {
    let mut text = args.spec;
    if text == "-" {
        text.clear();
        std::io::stdin().read_to_string(&mut text)?;
    }
    let spec: ProposalSpec = serde_json::from_str(&text).context("proposal spec")?;
    let mut s = crate::open_cli_session(&args.package)?;
    let execute = (|| -> Result<serde_json::Value> {
        if let Some(expected) = args.expected_revision
            && expected != s.revision()
        {
            return Err(
                carto_session::ProposalError::Outcome(Outcome::StaleRevision {
                    expected,
                    actual: s.revision(),
                })
                .into(),
            );
        }
        s.begin_proposal(spec.clone())?;
        let preview = s.preview_proposal(
            &spec.operation_id,
            ProposalPreviewOptions {
                width: 640,
                height: 480,
                extent: None,
            },
        )?;
        std::fs::write(&args.before, &preview.before_png)?;
        std::fs::write(&args.after, &preview.after_png)?;
        match args.decision {
            Decision::Preview => {}
            Decision::Discard => {
                s.cancel_proposal(&spec.operation_id)?;
            }
            Decision::Apply => {
                let revision = s.revision();
                let prior = s.change_origin();
                s.set_change_origin(carto_session::ChangeOrigin::Agent);
                let result = s.apply_proposal(&spec.operation_id);
                s.set_change_origin(prior);
                let result = result?;
                if !matches!(
                    result,
                    carto_session::ChangeSetOutcome::Committed(_)
                        | carto_session::ChangeSetOutcome::Unchanged(_)
                ) {
                    return Err(carto_session::ProposalError::Outcome(result.into_outcome()).into());
                }
                if s.revision() != revision {
                    crate::save_cli_session(&mut s, &args.package, events)?;
                }
            }
        }
        Ok(serde_json::to_value(s.proposal(&spec.operation_id))?)
    })();
    match execute {
        Ok(record) => {
            println!("{record}");
            Ok(())
        }
        Err(error) => {
            let text = match error.downcast::<carto_session::ProposalError>() {
                Ok(proposal) => proposal.into_outcome().to_json(),
                Err(error) => Outcome::Failed {
                    message: format!("{error:#}"),
                }
                .to_json(),
            };
            println!("{text}");
            anyhow::bail!("Proposal refused; see the structured outcome above")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_session::{ChangeStep, Session};
    use serde_json::json;
    #[test]
    fn cli_proposal_preview_and_discard_never_save_but_apply_persists() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("trail.geojson");
        std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#).unwrap();
        let package = dir.path().join("map.bcarto");
        let mut session = Session::new("CLI proposal");
        let id = session.import_vector(&source, Some("Trail")).unwrap().id;
        session.save_package(&package).unwrap();
        let original = std::fs::read(package.join("project.json")).unwrap();
        let spec = ProposalSpec {
            operation_id: "cli-proposal".into(),
            title: "Fade trail".into(),
            rationale: "Compare the actual result.".into(),
            base_revision: session.revision(),
            steps: vec![ChangeStep {
                operation: "layer.opacity.set".into(),
                arguments: json!({"layer_id":id,"opacity":0.5}),
            }],
        };
        for decision in [Decision::Preview, Decision::Discard, Decision::Apply] {
            run(
                ProposalArgs {
                    package: package.clone(),
                    spec: serde_json::to_string(&spec).unwrap(),
                    before: dir.path().join("before.png"),
                    after: dir.path().join("after.png"),
                    decision,
                    expected_revision: Some(spec.base_revision),
                },
                false,
            )
            .unwrap();
            if !matches!(decision, Decision::Apply) {
                assert_eq!(
                    std::fs::read(package.join("project.json")).unwrap(),
                    original
                );
            }
        }
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.layer(&id).unwrap().opacity, 0.5);
    }
}
