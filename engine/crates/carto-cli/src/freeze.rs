//! Cross-process review receipts. Only the bounded JSON report survives
//! prepare, in a randomly named private temporary file outside the package.
//! No artwork, source rows, package path or image bytes are cached here.

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use carto_session::{FreezeReport, FreezeRequest};
use clap::Subcommand;

use crate::{art_frame_override::resolve_layer, open_cli_session, save_cli_session};

const PREFIX: &str = "carto-freeze-";
const TICKET_LEN: usize = 24;
const MAX_RECEIPT: u64 = 1 << 20;

#[derive(Debug, Subcommand)]
pub(crate) enum Action {
    /// Review the conversion. Returns a temporary ticket for apply or cancel.
    Prepare {
        package: PathBuf,
        /// Unique name or layer UUID. Repeat for additional layers.
        #[arg(long, required = true)]
        layer: Vec<String>,
        /// Map frame UUID from carto art list.
        #[arg(long)]
        frame: String,
        /// Keep the frame's box as an editable clipping rectangle.
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        clip: bool,
        /// Suppress the original in this frame only when applying.
        #[arg(long)]
        hide_original: bool,
        #[arg(long)]
        json: bool,
    },
    /// Verify a reviewed ticket then save a single, undoable change.
    Apply {
        package: PathBuf,
        #[arg(long)]
        ticket: String,
        #[arg(long)]
        json: bool,
    },
    /// Discard a pending ticket. The package is never opened.
    Cancel {
        #[arg(long)]
        ticket: String,
        #[arg(long)]
        json: bool,
    },
}

fn receipt(ticket: &str) -> Result<(PathBuf, FreezeReport)> {
    ensure!(
        ticket.len() == TICKET_LEN && ticket.bytes().all(|b| b.is_ascii_alphanumeric()),
        "invalid freeze ticket"
    );
    let path = std::env::temp_dir().join(format!("{PREFIX}{ticket}"));
    let meta = path
        .symlink_metadata()
        .context("no pending freeze with this ticket")?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_RECEIPT,
        "invalid freeze receipt"
    );
    let report =
        serde_json::from_slice(&std::fs::read(&path)?).context("invalid freeze receipt")?;
    Ok((path, report))
}

pub(crate) fn run(action: Action, events: bool) -> Result<()> {
    match action {
        Action::Prepare {
            package,
            layer,
            frame,
            clip,
            hide_original,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let layers = layer
                .iter()
                .map(|name| Ok(resolve_layer(&s, name)?.parse()?))
                .collect::<Result<Vec<_>>>()?;
            let report = s.freeze_prepare(FreezeRequest {
                layers,
                frame: frame.parse().context("invalid map frame id")?,
                clip,
                hide_original,
            })?;
            let bytes = serde_json::to_vec(&report)?;
            ensure!(
                bytes.len() as u64 <= MAX_RECEIPT,
                "freeze report exceeds 1 MiB"
            );
            let mut file = tempfile::Builder::new()
                .prefix(PREFIX)
                .rand_bytes(TICKET_LEN)
                .tempfile()?;
            file.write_all(&bytes)?;
            file.flush()?;
            let ticket = file
                .path()
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix(PREFIX))
                .context("creating a freeze ticket")?
                .to_owned();
            file.keep()?;
            if json {
                let mut value = serde_json::to_value(&report)?;
                value["ticket"] = ticket.into();
                println!("{value}");
            } else {
                println!("Freeze ticket {ticket} at revision {}", report.revision);
                println!(
                    "{} features, {} excluded, {} clipped, {} paths, {} labels, {} images",
                    report.feature_count,
                    report.excluded_features,
                    report.clipped_features,
                    report.paths,
                    report.labels,
                    report.images
                );
                for loss in report.losses {
                    println!("Expected change — {loss}");
                }
                for reason in report.unavailable {
                    println!("Cannot apply — {reason}");
                }
            }
        }
        Action::Apply {
            package,
            ticket,
            json,
        } => {
            let (path, report) = receipt(&ticket)?;
            let mut s = open_cli_session(&package)?;
            let result = s.freeze_apply(&report)?;
            save_cli_session(&mut s, &package, events)?;
            // Once saved, the old revision itself prevents replay.
            if let Err(e) = std::fs::remove_file(path) {
                eprintln!("Artwork saved. Could not retire the spent ticket ({e}).");
            }
            if json {
                println!("{}", serde_json::to_string(&result)?);
            } else {
                println!("Added frozen artwork group {}", result.group);
            }
        }
        Action::Cancel { ticket, json } => {
            let (path, _) = receipt(&ticket)?;
            std::fs::remove_file(path)?;
            if json {
                println!("{}", serde_json::json!({"cancelled":true}));
            } else {
                println!("Freeze cancelled");
            }
        }
    }
    Ok(())
}
