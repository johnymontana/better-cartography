use crate::{open_cli_session, save_cli_session};
use anyhow::{Context, Result, bail};
use carto_core::print_preset::ExportPreset;
use carto_session::{JobRequest, PrintReview, SessionError, Started};
use clap::Subcommand;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Subcommand)]
pub(crate) enum PresetAction {
    /// List available templates and document presets.
    List { package: PathBuf },
    /// Inspect this preset and print its preflight and resource fingerprints as JSON.
    Review { package: PathBuf, name: String },
    /// Acknowledge one warning (1-based row in the findings), emitting updated review JSON.
    Accept {
        package: PathBuf,
        review: PathBuf,
        #[arg(long)]
        row: u32,
    },
    /// Save a validated ExportPreset JSON file to the document.
    Set {
        package: PathBuf,
        name: String,
        spec: PathBuf,
    },
    /// Remove a stored preset. A built-in name reverts to its default.
    Remove { package: PathBuf, name: String },
}

pub(super) fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    const LIMIT: u64 = 32 << 20;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        bail!("Review or preset JSON exceeds 32 MiB.");
    }
    Ok(bytes)
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read_bytes(path)?)
        .with_context(|| format!("reading {}", path.display()))
}

pub(crate) fn run(action: PresetAction, events: bool) -> Result<()> {
    match action {
        PresetAction::List { package } => println!(
            "{}",
            serde_json::to_string(&open_cli_session(&package)?.export_preset_list())?
        ),
        PresetAction::Review { package, name } => println!(
            "{}",
            serde_json::to_string(&open_cli_session(&package)?.review_export_preset(&name)?)?
        ),
        PresetAction::Accept {
            package,
            review,
            row,
        } => {
            let s = open_cli_session(&package)?;
            let mut old: PrintReview = read(&review)?;
            if !old.preflight.is_current(s.document_id(), s.revision()) {
                bail!("The export review is out of date.");
            }
            old.accept(row.checked_sub(1).context("Use a 1-based finding row.")?)?;
            println!("{}", serde_json::to_string(&old)?);
        }
        PresetAction::Set {
            package,
            name,
            spec,
        } => {
            let data: ExportPreset = read(&spec)?;
            let mut s = open_cli_session(&package)?;
            if s.set_export_preset(s.revision(), name, Some(data))? {
                save_cli_session(&mut s, &package, events)?;
            }
        }
        PresetAction::Remove { package, name } => {
            let mut s = open_cli_session(&package)?;
            if s.set_export_preset(s.revision(), name, None)? {
                save_cli_session(&mut s, &package, events)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn export(
    package: &Path,
    name: &str,
    review: Option<&Path>,
    out: &Path,
    key: Option<String>,
    json: bool,
) -> Result<()> {
    let s = open_cli_session(package)?;
    let review: Option<PrintReview> = review.map(read).transpose()?;
    let job = match s.prepare_reviewed_export(name, review.as_ref()) {
        Err(e @ SessionError::Validation(_)) if json => {
            if let SessionError::Validation(problems) = &e {
                println!(
                    "{}",
                    serde_json::json!({"status":"refused","problems":problems})
                );
            }
            return Err(e.into());
        }
        other => other?,
    };
    let done = job.run(
        &s.jobs(),
        JobRequest {
            idempotency_key: key,
            label: None,
        },
        out,
        &mut |_| true,
        &|| false,
    )?;
    match done {
        Started::New(result) if json => println!("{}", serde_json::to_string(&result)?),
        Started::New(_) => println!(
            "Wrote {} and {}",
            out.display(),
            carto_session::manifest_path(out)?.display()
        ),
        Started::Existing(record) => println!("{}", serde_json::to_string(&record)?),
    }
    Ok(())
}
