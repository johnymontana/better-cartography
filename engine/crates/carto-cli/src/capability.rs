//! `carto capability list|describe|invoke|check` (#43, #322, ADR 0012): the
//! capability registry, its one typed entry as the agent reaches it through
//! `Engine.invoke`, and the policy's decision for a call.

use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_session::capabilities::registry;
use carto_session::{InvokeRequest, Outcome, Session};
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
        /// Approve the call: the `approval_id` a `needs_approval` outcome
        /// (or `carto capability check`) printed for exactly this call. It
        /// runs only when the id is that of this call now (#322).
        #[arg(long = "approval")]
        approval: Option<String>,
        /// A JSON file holding one host context (`schemas/context.schema.json#/$defs/HostContext`:
        /// selection, view extent, canvas size), applied before the operation as
        /// the app pushes its own (#323). Another document's context is the one
        /// `failed` outcome line.
        #[arg(long)]
        host_context: Option<PathBuf>,
    },
    /// Print what the policy (#322) decides for one call without running it
    /// (`capability.policy.check`): `{"decision": "allow"}`,
    /// `{"decision": "needs_approval", "approval_id": …}` or
    /// `{"decision": "deny", …}`; another outcome line when the call is
    /// unknown, unavailable or invalid (exit status 1).
    Check {
        package: PathBuf,
        id: String,
        /// The arguments as a JSON object, or `-` to read them from stdin.
        #[arg(long, default_value = "{}", allow_hyphen_values = true)]
        args: String,
        /// The revision the call would be built against.
        #[arg(long)]
        expected_revision: Option<u64>,
    },
}

/// `--args`: the text, or stdin for `-`.
fn arguments_text(args: String) -> Result<String> {
    if args == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("reading the arguments from stdin")?;
        Ok(text)
    } else {
        Ok(args)
    }
}

/// Construct the capability request after reading --args or stdin. Retry keys
/// stay opaque; the shared parser retains JSON and expected-revision behavior.
fn request(
    operation_id: &str,
    arguments_json: &str,
    expected_revision: Option<u64>,
    idempotency_key: Option<String>,
) -> std::result::Result<InvokeRequest, Outcome> {
    InvokeRequest::from_json(operation_id, arguments_json, expected_revision)
        .map(|request| request.with_idempotency_key(idempotency_key))
}

/// Print `line`, and leave with status 1 unless `ok`.
fn finish(line: &str, ok: bool) {
    println!("{line}");
    if !ok {
        use std::io::Write;
        std::io::stdout().flush().ok();
        std::process::exit(1);
    }
}

/// Run `request` in `s`; with `approval`, as the user approving it: the
/// call is staged as the policy would stage it, and granted only when
/// `approval` is the id it was staged under, so a typed id approves exactly
/// the call it was printed for and nothing else.
fn invoke_approved(
    s: &mut Session,
    mut request: InvokeRequest,
    approval: Option<String>,
) -> Outcome {
    let Some(approval) = approval else {
        return s.invoke(request);
    };
    match s.invoke(request.clone()) {
        Outcome::NeedsApproval { approval_id, .. } if approval_id == approval => {
            if let Err(e) = s.grant_approval(&approval_id) {
                return Outcome::Failed {
                    message: e.to_string(),
                };
            }
            request.approval_id = Some(approval_id);
            s.invoke(request)
        }
        // A different decision stays pending. An already completed call is
        // returned as observed, never invoked for a second effect.
        outcome => outcome,
    }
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
            approval,
            host_context,
        } => {
            let text = arguments_text(args)?;
            let request = request(&id, &text, expected_revision, idempotency_key);
            let outcome = match request {
                Err(invalid) => invalid,
                // Every failure, opening and saving the package included, is
                // still one outcome line on stdout: a caller parsing it
                // never gets only stderr.
                Ok(request) => match open_cli_session(&package) {
                    Err(e) => Outcome::Failed {
                        message: format!("{e:#}"),
                    },
                    Ok(mut s) => match apply_host_context(&mut s, host_context.as_deref()) {
                        Err(e) => Outcome::Failed {
                            message: format!("{e:#}"),
                        },
                        Ok(()) => {
                            let before = s.revision();
                            let outcome = invoke_approved(&mut s, request, approval);
                            // `--events` prints the commit lines before the outcome.
                            if matches!(outcome, Outcome::Success { .. }) && s.revision() != before
                            {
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
                },
            };
            finish(&outcome.to_json(), outcome.is_ok());
        }
        CapabilityAction::Check {
            package,
            id,
            args,
            expected_revision,
        } => {
            let text = arguments_text(args)?;
            let decided = InvokeRequest::from_json(&id, &text, expected_revision).and_then(|r| {
                let mut s = open_cli_session(&package).map_err(|e| Outcome::Failed {
                    message: format!("{e:#}"),
                })?;
                s.policy_check(&r)
            });
            match decided {
                Ok(decision) => finish(&serde_json::to_string(&decision)?, true),
                Err(outcome) => finish(&outcome.to_json(), false),
            }
        }
    }
    Ok(())
}

/// Push the host context of `--host-context` into the session.
fn apply_host_context(
    s: &mut carto_session::Session,
    path: Option<&std::path::Path>,
) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading the host context {}", path.display()))?;
    let context: carto_session::HostContext = serde_json::from_str(&text)
        .with_context(|| format!("{} is not a host context", path.display()))?;
    s.set_host_context(context)?;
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

#[cfg(test)]
mod approval_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cli_approval_wrapper_invokes_free_history_action_once() {
        let mut session = Session::new("Single actual effect");
        session.set_crs("EPSG:4326").unwrap();
        session.set_crs("EPSG:8857").unwrap();
        let before = session.revision();
        let outcome = invoke_approved(
            &mut session,
            InvokeRequest::new("document.history.undo", json!({})),
            Some("irrelevant approval".into()),
        );
        assert!(outcome.is_ok());
        assert_eq!(session.revision(), before + 1);
        assert_eq!(session.crs(), "EPSG:4326");
        assert!(session.can_redo());
    }
}

#[cfg(test)]
mod request_tests {
    use super::request;
    use carto_session::Outcome;
    use serde_json::json;

    #[test]
    fn cli_request_builder_preserves_supplied_and_absent_idempotency_keys() {
        for key in [
            None,
            Some("op:cli:1".into()),
            Some(String::new()),
            Some("  op:cli:α\\\"\n\0  ".into()),
        ] {
            for revision in [None, Some(17), Some(u64::MAX)] {
                let request = request(
                    "layer.opacity.set",
                    r#"{"layer_id":"target","opacity":0.5}"#,
                    revision,
                    key.clone(),
                )
                .unwrap();
                assert_eq!(request.idempotency_key, key);
                assert_eq!(request.expected_revision, revision);
                assert_eq!(request.operation_id, "layer.opacity.set");
                assert_eq!(
                    request.arguments,
                    json!({"layer_id":"target","opacity":0.5})
                );
                assert_eq!(request.approval_id, None);
            }
        }
    }

    #[test]
    fn cli_request_builder_preserves_invalid_json_and_defers_shape_validation() {
        for text in ["{", "NaN", "1e999"] {
            let Err(Outcome::ValidationError { errors }) =
                request("document.revision.get", text, Some(7), Some("retry".into()))
            else {
                panic!("invalid JSON became a request: {text}");
            };
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].path, "");
            assert_eq!(errors[0].code, "invalid_json");
        }
        let request = request("document.revision.get", "[]", None, None).unwrap();
        assert_eq!(request.arguments, json!([]));
        assert_eq!(request.idempotency_key, None);
    }
}
