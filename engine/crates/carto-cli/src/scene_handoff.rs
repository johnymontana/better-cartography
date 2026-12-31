//! This command can never save, upgrade or replace a project.
use crate::{open_cli_session, scene_view::Edit};
use anyhow::Result;
use carto_session::terrain::TerrainReadControl;
use clap::Args;
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct Handoff {
    #[command(flatten)]
    edit: Edit,
    /// Reviewed page profile with a saved color view.
    #[arg(long)]
    profile_id: String,
    /// Completed local credit and rights template from 'scene transfer plan'.
    #[arg(long)]
    approval: String,
    /// Accept a flat 960 × 640 preview without editable data, geography,
    /// overlays, lettering, leaders, page layout or print resolution.
    #[arg(long)]
    accept_losses: bool,
    /// New folder for scene.png and losses.json. Existing paths are refused.
    #[arg(long)]
    output: PathBuf,
}

pub(crate) fn run(args: Handoff) -> Result<()> {
    let approval = serde_json::from_str(&args.approval)?;
    let session = open_cli_session(&args.edit.scene.package)?;
    let capture = session.capture_scene_handoff(
        &args.edit.scene.scene_id,
        &args.profile_id,
        args.edit.expected_revision,
        &approval,
        args.accept_losses,
        TerrainReadControl::new(128 << 20)?,
    )?;
    let ready = capture.prepare(&args.output)?;
    let report = session.finish_scene_handoff(ready)?.publish()?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
