//! `carto changeset apply` (#44): prepare an agent change-set on a package
//! and commit it as one undo step, through the `agent.changeset.begin` and
//! `agent.changeset.commit` rows of the registry. Change-sets live in the
//! session, so begin and commit run in one process; revert, cancel, get and
//! list are `carto capability invoke … agent.changeset.<verb>` within a
//! process that has the record (the app, #331's runner).

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use carto_session::{InvokeRequest, Outcome, Session};
use clap::Subcommand;
use serde_json::{Value, json};

use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand)]
pub enum ChangesetAction {
    /// Prepare a change-set (`schemas/changeset.schema.json#/$defs/ChangeSetSpec`)
    /// and commit it as one undo step labelled with its label, printing the
    /// `ChangeSetRecord` as one JSON line; a refusal prints the outcome line
    /// (`validation_error`, `stale_revision`, `denied`, …). The package is
    /// saved only after a commit that changed it. Exit status 0 for a commit
    /// or a change-set that changes nothing, 1 otherwise.
    Apply {
        package: PathBuf,
        /// The spec as JSON, or `-` to read it from stdin.
        #[arg(long, allow_hyphen_values = true)]
        spec: String,
        /// Prepare only: print the prepared record and save nothing.
        #[arg(long)]
        dry_run: bool,
        /// Refuse with `stale_revision` unless the package is at this revision.
        #[arg(long)]
        expected_revision: Option<u64>,
    },
}

fn spec_text(spec: String) -> Result<String> {
    if spec == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("reading the spec from stdin")?;
        Ok(text)
    } else {
        Ok(spec)
    }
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

/// What `apply` prints and whether it succeeded.
pub(crate) fn apply(
    s: &mut Session,
    package: &Path,
    spec: &str,
    dry_run: bool,
    expected_revision: Option<u64>,
    events: bool,
) -> (String, bool) {
    let begin = match InvokeRequest::from_json("agent.changeset.begin", spec, expected_revision) {
        Ok(request) => s.invoke(request),
        Err(invalid) => return (invalid.to_json(), false),
    };
    let Outcome::Success { result, .. } = begin else {
        return (begin.to_json(), false);
    };
    if dry_run {
        return (result.to_string(), true);
    }
    let operation_id = result["operation_id"].clone();
    let before = s.revision();
    let commit = s.invoke(InvokeRequest::new(
        "agent.changeset.commit",
        json!({ "operation_id": operation_id }),
    ));
    let record = |s: &Session| {
        operation_id
            .as_str()
            .and_then(|op| s.change_set(op))
            .and_then(|r| serde_json::to_value(r).ok())
            .unwrap_or(Value::Null)
            .to_string()
    };
    match commit {
        Outcome::Success { .. } if s.revision() != before => {
            match save_cli_session(s, package, events) {
                Ok(()) => (record(s), true),
                Err(e) => (
                    Outcome::Failed {
                        message: format!("{e:#}"),
                    }
                    .to_json(),
                    false,
                ),
            }
        }
        Outcome::Unchanged { .. } => (record(s), true),
        other => (other.to_json(), other.is_ok()),
    }
}

pub fn run(action: ChangesetAction, events: bool) -> Result<()> {
    match action {
        ChangesetAction::Apply {
            package,
            spec,
            dry_run,
            expected_revision,
        } => {
            let text = spec_text(spec)?;
            let (line, ok) = match open_cli_session(&package) {
                Err(e) => (
                    Outcome::Failed {
                        message: format!("{e:#}"),
                    }
                    .to_json(),
                    false,
                ),
                Ok(mut s) => apply(&mut s, &package, &text, dry_run, expected_revision, events),
            };
            finish(&line, ok);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::apply;
    use crate::open_cli_session_in;

    fn package_with_layer() -> (tempfile::TempDir, std::path::PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("square.geojson");
        std::fs::write(
            &source,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = carto_session::Session::new("Changeset");
        let layer = s.import_vector(&source, Some("Square")).unwrap().id;
        s.save_package(&package).unwrap();
        (dir, package, layer)
    }

    /// `apply` commits one undo step and saves it; a dry run and a refused
    /// spec save nothing.
    #[test]
    fn changeset_apply_commits_saves_and_refuses() {
        let (_dir, package, layer) = package_with_layer();
        let spec = json!({
            "operation_id": "cli-1",
            "label": "Fade",
            "steps": [{"operation": "layer.opacity.set",
                       "arguments": {"layer_id": layer, "opacity": 0.25}}],
        })
        .to_string();
        let mut s = open_cli_session_in(&package, None).unwrap();
        let revision = s.revision();
        let (line, ok) = apply(&mut s, &package, &spec, true, None, false);
        assert!(ok, "{line}");
        let record: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(record["state"], "prepared");
        assert_eq!(s.revision(), revision, "a dry run applies nothing");

        let mut s = open_cli_session_in(&package, None).unwrap();
        let (line, ok) = apply(&mut s, &package, &spec, false, Some(revision), false);
        assert!(ok, "{line}");
        let record: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(record["state"], "committed");
        assert_eq!(record["committed_revision"], revision + 1);
        let reopened = open_cli_session_in(&package, None).unwrap();
        assert_eq!(reopened.layer(&layer).unwrap().opacity, 0.25);

        // A stale expected revision and a step outside the vocabulary are
        // outcome lines, and save nothing.
        let mut s = open_cli_session_in(&package, None).unwrap();
        let (line, ok) = apply(&mut s, &package, &spec, false, Some(revision), false);
        assert!(!ok);
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap()["outcome"],
            "stale_revision"
        );
        let bad = json!({"operation_id": "cli-2", "label": "Move", "steps": [
            {"operation": "layer.tree.move", "arguments": {}}]})
        .to_string();
        let (line, ok) = apply(&mut s, &package, &bad, false, None, false);
        assert!(!ok);
        let outcome: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(outcome["outcome"], "validation_error");
        assert_eq!(outcome["errors"][0]["path"], "/steps/0/operation");
    }
}
