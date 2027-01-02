//! Recovery is a verified fork from the selected backup. Never replace a
//! damaged original or downgrade editable content.
use crate::open_cli_session;
use anyhow::Result;
use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct Destination {
    package: PathBuf,
    /// New .bcarto path outside the source package.
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    expected_revision: u64,
}
#[derive(Debug, Subcommand)]
pub(crate) enum CompatibilityAction {
    /// Check minimum reader schema, identities and independent assets.
    Check { package: PathBuf },
    /// Create a new, independently reopened package. Keep the original untouched.
    Protect(Destination),
    /// Reopen the selected intact backup and recover to a new package.
    Recover(Destination),
}

pub(crate) fn run(action: CompatibilityAction) -> Result<()> {
    let report = match action {
        CompatibilityAction::Check { package } => {
            let session = open_cli_session(&package)?;
            session
                .scene_compatibility(&session.document_id().to_string(), session.revision())?
                .verify()?
        }
        CompatibilityAction::Protect(d) | CompatibilityAction::Recover(d) => {
            let session = open_cli_session(&d.package)?;
            let captured = session.snapshot_protected_scene_copy(
                &session.document_id().to_string(),
                d.expected_revision,
            )?;
            let content = session.complete_package_write(captured.prepare()?)?;
            let output = std::path::absolute(&d.output)?;
            content
                .write_protected_scene_copy(&output, || content.check_portable_origin(&session))?
        }
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
