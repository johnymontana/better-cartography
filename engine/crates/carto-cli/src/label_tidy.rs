//! `carto label tidy`: preview, measured diagnostics, the bounded repair and
//! an explicit decision in one Session. No model runs.
use anyhow::{Context, Result, bail};
use carto_session::{
    InvokeRequest, InvokeTransport, LabelOverlapReport, LabelOverlapState,
    LabelPlacementDiagnostics, LabelPreviewRecord, Outcome, PreparedInvocation,
    ProposalPreviewOptions, Session,
};
use clap::{Args, ValueEnum};
use std::path::PathBuf;
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Decision {
    Preview,
    Apply,
    Discard,
}
#[derive(Debug, PartialEq, Args)]
pub struct InspectArgs {
    package: PathBuf,
    #[arg(long,default_value_t=640,value_parser=clap::value_parser!(u32).range(1..=1024))]
    width: u32,
    #[arg(long,default_value_t=480,value_parser=clap::value_parser!(u32).range(1..=1024))]
    height: u32,
    #[arg(long, num_args = 4, allow_hyphen_values = true)]
    extent: Option<Vec<f64>>,
}

#[derive(Debug, PartialEq, Args)]
pub struct LabelTidyArgs {
    #[command(flatten)]
    view: InspectArgs,
    #[arg(long)]
    operation_id: String,
    #[arg(long, value_delimiter = ',', required = true)]
    layers: Vec<String>,
    #[arg(long,default_value_t=3,value_parser=clap::value_parser!(u8).range(1..=3))]
    max_iterations: u8,
    #[arg(long)]
    before: PathBuf,
    #[arg(long)]
    after: PathBuf,
    #[arg(long, value_enum, default_value = "preview")]
    decision: Decision,
    #[arg(long)]
    expected_revision: Option<u64>,
}
fn invoke(session: &mut Session, request: InvokeRequest) -> Result<InvokeTransport> {
    Ok(match session.prepare_invocation(request) {
        PreparedInvocation::Complete(result) => result,
        PreparedInvocation::LabelPreview(work) => match work
            .run()
            .and_then(|done| session.finish_label_preview(done))
        {
            Ok(preview) => preview.into(),
            Err(error) => error.into_outcome().into(),
        },
        PreparedInvocation::LabelOverlap(work) => match work
            .run()
            .and_then(|done| session.finish_label_overlap(done))
        {
            Ok(report) => Outcome::Success {
                revision: session.revision(),
                result: serde_json::to_value(report)?,
                summary: "Measured staged label repair".into(),
            }
            .into(),
            Err(error) => error.into_outcome().into(),
        },
        _ => bail!("Unexpected worker for label tidy"),
    })
}
pub fn inspect(args: InspectArgs) -> Result<()> {
    let mut session = crate::open_cli_session(&args.package)?;
    let report = measure(&mut session, &args)?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

fn measure(session: &mut Session, args: &InspectArgs) -> Result<LabelPlacementDiagnostics> {
    let extent = match &args.extent {
        Some(v) if v.len() == 4 => Some(carto_session::Bbox::new(v[0], v[1], v[2], v[3])),
        Some(_) => bail!("Extent requires four finite bounds"),
        None => None,
    };
    let mut request = InvokeRequest::new(
        "label.preview.render",
        serde_json::json!({"width":args.width,"height":args.height,"extent":extent}),
    );
    request.expected_revision = Some(session.revision());
    let preview = invoke(session, request)?;
    let record: LabelPreviewRecord = match preview.outcome() {
        Outcome::Success { result, .. } => serde_json::from_value(result["preview"].clone())?,
        other => {
            println!("{}", other.to_json());
            bail!("Label preview refused")
        }
    };
    // Read the actual revision-bound diagnostics through the same public
    // inspection used by the Assistant; do not infer them from PNG pixels.
    let diagnostics = invoke(
        session,
        InvokeRequest::new(
            "label.placed.list",
            serde_json::json!({"preview_id":record.preview_id}),
        ),
    )?;
    match diagnostics.outcome() {
        Outcome::Success { result, .. } => {
            let actual: LabelPlacementDiagnostics = serde_json::from_value(result.clone())?;
            if actual.preview.preview_id != record.preview_id
                || actual.preview.revision != record.revision
            {
                bail!("Label diagnostics do not match the actual preview");
            }
            Ok(actual)
        }
        other => {
            println!("{}", other.to_json());
            bail!("Label diagnostics refused")
        }
    }
}

pub fn run(args: LabelTidyArgs, events: bool) -> Result<()> {
    let mut session = crate::open_cli_session(&args.view.package)?;
    session.check_revision(args.expected_revision)?;
    let record = measure(&mut session, &args.view)?.preview;
    let report = invoke(
        &mut session,
        InvokeRequest::new(
            "agent.proposal.begin_labels",
            serde_json::json!({
        "operation_id":args.operation_id,"preview_id":record.preview_id,"layer_ids":args.layers,"max_iterations":args.max_iterations}),
        ),
    )?;
    let report: LabelOverlapReport = match report.outcome() {
        Outcome::Success { result, .. } => serde_json::from_value(result.clone())?,
        other => {
            println!("{}", other.to_json());
            bail!("Label repair refused")
        }
    };
    if report.state == LabelOverlapState::ProposalReady {
        let comparison = session.preview_proposal(
            &args.operation_id,
            ProposalPreviewOptions {
                width: args.view.width,
                height: args.view.height,
                extent: Some(record.extent),
            },
        )?;
        std::fs::write(&args.before, &comparison.before_png).context("write actual Before PNG")?;
        std::fs::write(&args.after, &comparison.after_png).context("write actual After PNG")?;
        match args.decision {
            Decision::Preview => (),
            Decision::Discard => {
                session.cancel_proposal(&args.operation_id)?;
            }
            Decision::Apply => {
                let revision = session.revision();
                let prior = session.change_origin();
                session.set_change_origin(carto_session::ChangeOrigin::Agent);
                let result = session.apply_proposal(&args.operation_id);
                session.set_change_origin(prior);
                let result = result?;
                if !matches!(
                    result,
                    carto_session::ChangeSetOutcome::Committed(_)
                        | carto_session::ChangeSetOutcome::Unchanged(_)
                ) {
                    println!("{}", result.into_outcome().to_json());
                    bail!("Explicit Apply refused");
                }
                if session.revision() != revision {
                    crate::save_cli_session(&mut session, &args.view.package, events)?;
                }
            }
        }
    }
    // The report describes real staging, while the final record states the
    // explicit decision. Unresolved/no_change writes no pretend comparison/save.
    let mut report = report;
    if report.proposal.is_some() {
        report.proposal = session.proposal(&args.operation_id);
    }
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
