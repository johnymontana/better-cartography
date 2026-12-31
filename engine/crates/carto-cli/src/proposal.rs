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
    /// Destination for the alternative treatment on a two-layout comparison.
    #[arg(long)]
    alternative: Option<PathBuf>,
    /// Render a registered detail of a staged page into the three preview paths.
    #[arg(long, requires_all = ["detail", "detail_scale", "alternative"])]
    detail_page: Option<String>,
    /// Output pixels from top left, X,Y,WIDTH,HEIGHT (up to 2048 per side).
    #[arg(long, value_delimiter = ',', requires = "detail_page")]
    detail: Vec<u32>,
    /// Pixels per page point (0.125 to 64).
    #[arg(long, requires = "detail_page")]
    detail_scale: Option<f64>,
    /// Explicit layout choice for --decision apply.
    #[arg(long, value_parser=["A","B"])]
    variant: Option<String>,
    #[arg(long, value_enum, default_value = "preview")]
    decision: Decision,
    #[arg(long)]
    expected_revision: Option<u64>,
    #[arg(long, requires = "revert_operation_id", value_parser = clap::value_parser!(u32).range(0..64))]
    revert_step: Option<u32>,
    #[arg(long, requires = "revert_step")]
    revert_operation_id: Option<String>,
}
pub fn run(args: ProposalArgs, events: bool) -> Result<()> {
    anyhow::ensure!(
        args.revert_step.is_some() == args.revert_operation_id.is_some(),
        "Both revert flags are required together"
    );
    anyhow::ensure!(
        args.revert_step.is_none() || matches!(args.decision, Decision::Apply),
        "Row compensation requires --decision apply"
    );
    anyhow::ensure!(
        args.revert_step.is_none_or(|index| index < 64),
        "Engine row index must be 0..63"
    );
    let mut text = args.spec;
    if text == "-" {
        text.clear();
        std::io::stdin().read_to_string(&mut text)?;
    } else if !text.trim_start().starts_with('{') {
        text = std::fs::read_to_string(&text).context("read proposal spec file")?;
    }
    let spec: ProposalSpec = serde_json::from_str(&text).context("proposal spec")?;
    let mut s = crate::open_cli_session(&args.package)?;
    let mut compensation_refused = false;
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
        let mut preview = s.preview_proposal(
            &spec.operation_id,
            ProposalPreviewOptions {
                width: 640,
                height: 480,
                extent: None,
            },
        )?;
        if let Some(page) = &args.detail_page {
            let rect = <[u32; 4]>::try_from(args.detail.as_slice())
                .context("Supply --detail x,y,width,height")?;
            let scale = args
                .detail_scale
                .context("Supply --detail-scale in pixels per point")?;
            let owner = s.agent_document_control().incarnation_id().to_string();
            let control = carto_session::terrain::TerrainReadControl::new(128 << 20)?;
            let render = |variant| -> Result<Vec<u8>> {
                Ok(
                    s.capture_page_detail(&owner, s.revision(), &spec.operation_id, page, variant)?
                        .render_png(rect, scale, &control)?,
                )
            };
            preview.before_png = render("Original")?;
            preview.after_png = render("A")?;
            preview.alternative_png = Some(render("B")?);
        }
        if let Some(image) = preview.alternative_png.as_ref() {
            let path = args
                .alternative
                .as_ref()
                .context("Choose --alternative for the B preview")?;
            anyhow::ensure!(
                path != &args.before && path != &args.after,
                "The alternative needs a separate preview path"
            );
            std::fs::write(path, image)?;
        }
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
                let result = s.apply_proposal_variant(&spec.operation_id, args.variant.as_deref());
                s.set_change_origin(prior);
                let result = result?;
                if !matches!(
                    result,
                    carto_session::ChangeSetOutcome::Committed(_)
                        | carto_session::ChangeSetOutcome::Unchanged(_)
                ) {
                    return Err(carto_session::ProposalError::Outcome(result.into_outcome()).into());
                }
                let applied = result.into_outcome();
                if s.revision() != revision {
                    crate::save_cli_session(&mut s, &args.package, events)?;
                }
                if let (Some(row_id), Some(operation_id)) =
                    (args.revert_step, args.revert_operation_id.as_ref())
                {
                    // Apply is durably saved first. A refused compensation must
                    // truthfully leave/report that saved state, never claim Undo.
                    let before_revert = s.revision();
                    let prior = s.change_origin();
                    s.set_change_origin(carto_session::ChangeOrigin::Agent);
                    let reverted = s.revert_proposal_row(carto_session::ProposalRowRevertSpec {
                        operation_id: operation_id.clone(),
                        proposal_operation_id: spec.operation_id.clone(),
                        row_id,
                        expected_revision: before_revert,
                    });
                    s.set_change_origin(prior);
                    let reverted = match reverted {
                        Ok(result) => result.into_outcome(),
                        Err(error) => error.into_outcome(),
                    };
                    compensation_refused = !matches!(
                        reverted,
                        Outcome::Success { .. } | Outcome::Unchanged { .. }
                    );
                    if s.revision() != before_revert {
                        crate::save_cli_session(&mut s, &args.package, events)?;
                    }
                    return Ok(
                        serde_json::json!({"proposal":s.proposal(&spec.operation_id), "apply":applied, "revert":reverted}),
                    );
                }
            }
        }
        Ok(serde_json::to_value(s.proposal(&spec.operation_id))?)
    })();
    match execute {
        Ok(record) => {
            println!("{record}");
            anyhow::ensure!(
                !compensation_refused,
                "Apply was saved; row compensation refused. See the actual outcomes above"
            );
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
            alternative_steps: None,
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
                    detail_page: None,
                    detail: Vec::new(),
                    detail_scale: None,
                    variant: None,
                    alternative: None,
                    decision,
                    expected_revision: Some(spec.base_revision),
                    revert_step: None,
                    revert_operation_id: None,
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
    #[test]
    fn cli_row_compensation_saves_actual_apply_then_compensation_or_refusal() {
        for row in [0, 63] {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("trail.geojson");
            std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#).unwrap();
            let package = dir.path().join("map.bcarto");
            let mut session = Session::new("CLI compensation");
            let id = session.import_vector(&source, Some("Trail")).unwrap().id;
            session.save_package(&package).unwrap();
            let revision = session.revision();
            let spec = ProposalSpec {
                alternative_steps: None,
                operation_id: "cli-applied".into(),
                title: "Fade trail".into(),
                rationale: "Compare".into(),
                base_revision: revision,
                steps: vec![ChangeStep {
                    operation: "layer.opacity.set".into(),
                    arguments: json!({"layer_id":id,"opacity":0.5}),
                }],
            };
            let file = dir.path().join("proposal.json");
            std::fs::write(&file, serde_json::to_vec(&spec).unwrap()).unwrap();
            let result = run(
                ProposalArgs {
                    package: package.clone(),
                    spec: file.to_string_lossy().into_owned(),
                    before: dir.path().join("before.png"),
                    after: dir.path().join("after.png"),
                    detail_page: None,
                    detail: Vec::new(),
                    detail_scale: None,
                    variant: None,
                    alternative: None,
                    decision: Decision::Apply,
                    expected_revision: Some(revision),
                    revert_step: Some(row),
                    revert_operation_id: Some("compensation".into()),
                },
                false,
            );
            assert_eq!(result.is_ok(), row == 0);
            let reopened = Session::open_package(&package).unwrap();
            assert_eq!(
                reopened.layer(&id).unwrap().opacity,
                if row == 0 { 1.0 } else { 0.5 }
            );
            assert_eq!(reopened.revision(), revision + if row == 0 { 2 } else { 1 });
            assert!(
                std::fs::read(dir.path().join("before.png"))
                    .unwrap()
                    .starts_with(b"\x89PNG")
            );
            assert!(
                std::fs::read(dir.path().join("after.png"))
                    .unwrap()
                    .starts_with(b"\x89PNG")
            );
        }
    }
}
