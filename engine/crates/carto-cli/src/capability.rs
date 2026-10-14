//! `carto capability list|describe|invoke` (#43, ADR 0012): the capability
//! registry and its one typed entry, as the agent reaches them through
//! `Engine.invoke`.

use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_session::capabilities::registry;
use carto_session::{InvokeRequest, Outcome};
use clap::Subcommand;

use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand)]
pub enum CapabilityAction {
    /// List the operations of the capability manifest: one line each
    /// (`<id> <state> [owner|milestone] <summary>`), or the manifest JSON.
    List {
        #[arg(long)]
        json: bool,
        /// Only this domain (an id's first segment), e.g. `layer`.
        #[arg(long)]
        domain: Option<String>,
        /// Only rows in this availability state.
        #[arg(long, value_parser = ["implemented", "pending-adapter", "host-only", "unavailable"])]
        state: Option<String>,
    },
    /// Show one operation and its arguments' JSON Schema.
    Describe {
        id: String,
        /// Print `{"capability": …, "argument_schema": …}`.
        #[arg(long)]
        json: bool,
    },
    /// Run one operation on a package through the registry and print its
    /// outcome as one JSON line. The package is saved only when the
    /// operation succeeded and committed a change; exit status 0 for
    /// `success` and `unchanged`, 1 for every other outcome.
    Invoke {
        package: PathBuf,
        id: String,
        /// The arguments as a JSON object, or `-` to read them from stdin.
        #[arg(long, default_value = "{}", allow_hyphen_values = true)]
        args: String,
        /// Refuse with `stale_revision` unless the package is at this revision.
        #[arg(long)]
        expected_revision: Option<u64>,
        /// The retry key a repeated call reuses; a job row with a live or
        /// recorded job under it returns that job (#497). Passed to the
        /// engine unchanged; rows that start no job ignore it.
        #[arg(long)]
        idempotency_key: Option<String>,
    },
}

pub fn run(action: CapabilityAction, events: bool) -> Result<()> {
    match action {
        CapabilityAction::List {
            json,
            domain,
            state,
        } => {
            let doc = registry::listing(domain.as_deref(), state.as_deref());
            if json {
                println!("{}", serde_json::to_string_pretty(&doc)?);
                return Ok(());
            }
            for op in doc["operations"].as_array().into_iter().flatten() {
                let availability = &op["availability"];
                let detail = availability["owner"]
                    .as_str()
                    .or(availability["milestone"].as_str())
                    .map(|d| format!(" {d}"))
                    .unwrap_or_default();
                println!(
                    "{}\t{}{detail}\t{}",
                    op["id"].as_str().unwrap_or_default(),
                    availability["state"].as_str().unwrap_or_default(),
                    op["summary"].as_str().unwrap_or_default()
                );
            }
        }
        CapabilityAction::Describe { id, json } => {
            let Some(described) = registry::describe(&id) else {
                bail!("no operation has the id {id:?} (carto capability list lists them)");
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&described)?);
                return Ok(());
            }
            for line in describe_lines(&described) {
                println!("{line}");
            }
        }
        CapabilityAction::Invoke {
            package,
            id,
            args,
            expected_revision,
            idempotency_key,
        } => {
            let text = if args == "-" {
                let mut text = String::new();
                std::io::stdin()
                    .read_to_string(&mut text)
                    .context("reading the arguments from stdin")?;
                text
            } else {
                args
            };
            let request = InvokeRequest::from_json(&id, &text, expected_revision)
                .map(|r| r.with_idempotency_key(idempotency_key));
            let outcome = match request {
                Err(invalid) => invalid,
                // Every failure, opening and saving the package included, is
                // still one outcome line on stdout: a caller parsing it
                // never gets only stderr.
                Ok(request) => match open_cli_session(&package) {
                    Err(e) => Outcome::Failed {
                        message: format!("{e:#}"),
                    },
                    Ok(mut s) => {
                        let before = s.revision();
                        let outcome = s.invoke(request);
                        // `--events` prints the commit lines before the outcome.
                        if matches!(outcome, Outcome::Success { .. }) && s.revision() != before {
                            match save_cli_session(&mut s, &package, events) {
                                Ok(()) => outcome,
                                Err(e) => Outcome::Failed {
                                    message: format!("{e:#}"),
                                },
                            }
                        } else {
                            outcome
                        }
                    }
                },
            };
            println!("{}", outcome.to_json());
            if !outcome.is_ok() {
                use std::io::Write;
                std::io::stdout().flush().ok();
                std::process::exit(1);
            }
        }
    }
    Ok(())
}

/// `carto capability describe <id>` without `--json`.
fn describe_lines(described: &serde_json::Value) -> Vec<String> {
    let row = &described["capability"];
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let availability = &row["availability"];
    let mut lines = vec![
        format!("id {}", text(&row["id"])),
        format!("version {}", row["version"]),
        format!("kind {}", text(&row["kind"])),
        format!("effect {}", text(&row["effect"])),
        format!(
            "availability {}{}",
            text(&availability["state"]),
            availability["owner"]
                .as_str()
                .or(availability["milestone"].as_str())
                .map(|d| format!(" {d}"))
                .unwrap_or_default()
        ),
        format!("summary {}", text(&row["summary"])),
    ];
    for p in row["arguments"].as_array().into_iter().flatten() {
        lines.push(format!(
            "argument {} {} unit {}{} {}",
            text(&p["name"]),
            text(&p["type"]),
            text(&p["unit"]),
            if p["required"] == true {
                " required"
            } else {
                ""
            },
            text(&p["doc"])
        ));
    }
    lines
}
