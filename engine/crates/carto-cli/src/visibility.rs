//! Inspect or edit the document's visibility declaration.
use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_session::VisibilityAssumptions;
use clap::Subcommand;

use crate::{open_cli_session, save_cli_session};

#[derive(Debug, Subcommand)]
pub(crate) enum VisibilityAction {
    /// Show the saved declaration or the proposed Montana atlas preset as JSON.
    Show { package: PathBuf },
    /// Save a declaration. Reads no source data and calculates no viewshed.
    Set {
        package: PathBuf,
        /// JSON with observer_height_m (number or null), target_height_m,
        /// max_distance_m and curvature_coefficient.
        #[arg(long)]
        assumptions: String,
        /// The document_revision from 'visibility show'.
        #[arg(long)]
        expected_revision: u64,
    },
}

pub(crate) fn run(action: VisibilityAction, events: bool) -> Result<()> {
    match action {
        VisibilityAction::Show { package } => {
            let s = open_cli_session(&package)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&s.visibility_settings())?
            );
        }
        VisibilityAction::Set {
            package,
            assumptions,
            expected_revision,
        } => {
            let assumptions: VisibilityAssumptions =
                serde_json::from_str(&assumptions).context("invalid visibility assumptions")?;
            let mut s = open_cli_session(&package)?;
            if s.set_visibility_settings(assumptions, expected_revision)? {
                save_cli_session(&mut s, &package, events)?;
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&s.visibility_settings())?
            );
        }
    }
    Ok(())
}
