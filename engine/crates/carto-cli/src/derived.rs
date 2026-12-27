//! A preview is a JSON receipt, not a staged table path. Saving happens only
//! after the candidate has been rebuilt and checked against that receipt.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use carto_session::{
    Session,
    derived::{DerivedReport, DerivedRequest, GeometryCheckRequest, SpatialProcess},
};
use clap::{Args, Subcommand};

use crate::{art_frame_override::resolve_layer, interrupt, open_cli_session, save_cli_session};

#[derive(Debug, Args)]
pub(crate) struct Recipe {
    /// Source layer name or UUID.
    #[arg(long, required_unless_present = "rerun", conflicts_with = "rerun")]
    source: Option<String>,
    /// A unique, non-null text or integer column.
    #[arg(long, required_unless_present = "rerun", conflicts_with = "rerun")]
    key_column: Option<String>,
    /// Include this exact key. Repeat to include more keys, omit for all features.
    #[arg(long, conflicts_with = "rerun", allow_hyphen_values = true)]
    key: Vec<String>,
    /// Run MakeValid Linework on invalid 2D polygons and lines in the selection.
    #[arg(long, conflicts_with = "rerun")]
    repair: bool,
    /// Projected spatial operation JSON (SpatialProcess in derived.schema.json).
    #[arg(long,conflicts_with_all=["repair","rerun"])]
    process: Option<PathBuf>,
    /// SampleOptions JSON for a local GeoTIFF band at point coordinates.
    #[arg(long,conflicts_with_all=["repair","process","rerun"])]
    sample: Option<PathBuf>,
    /// Name of the layer to create.
    #[arg(long, required_unless_present = "rerun", conflicts_with = "rerun")]
    name: Option<String>,
    /// Reuse the saved recipe of this result by name or UUID.
    #[arg(long)]
    rerun: Option<String>,
}

impl Recipe {
    fn request(self, s: &Session) -> Result<DerivedRequest> {
        if let Some(result) = self.rerun {
            let id = resolve_layer(s, &result)?;
            return s
                .derived_list()?
                .into_iter()
                .find(|status| status.layer.to_string() == id)
                .map(|status| status.request)
                .context("That layer has no saved extract recipe");
        }
        let process = if let Some(path) = self.process {
            ensure!(path.is_file(), "Expected a regular process JSON file");
            let mut data = vec![];
            std::fs::File::open(path)?
                .take(65537)
                .read_to_end(&mut data)?;
            ensure!(data.len() <= 65536, "Spatial recipe exceeds 64 KiB");
            Some(
                serde_json::from_slice::<SpatialProcess>(&data)
                    .context("Expected a SpatialProcess JSON object")?,
            )
        } else {
            None
        };
        let sample = if let Some(path) = self.sample {
            ensure!(path.is_file(), "Expected a regular sampling JSON file");
            let mut data = vec![];
            std::fs::File::open(path)?
                .take(65537)
                .read_to_end(&mut data)?;
            ensure!(data.len() <= 65536, "Sampling recipe exceeds 64 KiB");
            Some(serde_json::from_slice(&data).context("Expected a SampleOptions JSON object")?)
        } else {
            None
        };
        Ok(DerivedRequest {
            source: resolve_layer(s, &self.source.context("missing source")?)?.parse()?,
            key_column: self.key_column.context("missing key column")?,
            keys: (!self.key.is_empty()).then_some(self.key),
            name: self.name.context("missing output name")?,
            replace: None,
            repair: self.repair,
            sample,
            process,
        })
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum Action {
    /// Suggest a projected CRS covering the full extent of a layer.
    Projection {
        package: PathBuf,
        #[arg(long)]
        source: String,
        #[arg(long)]
        key_column: String,
        #[arg(long)]
        json: bool,
    },
    /// Check individual geometries and optionally shared polygon edges.
    Check {
        package: PathBuf,
        #[arg(long)]
        source: String,
        #[arg(long)]
        key_column: String,
        /// Check shared edges and gaps up to this width in source coordinates.
        #[arg(long)]
        coverage_tolerance: Option<f64>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect saved recipes, including out-of-date results.
    List {
        package: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Inspect columns, CRS and upper limits before running.
    Estimate {
        package: PathBuf,
        #[command(flatten)]
        recipe: Recipe,
        #[arg(long)]
        json: bool,
    },
    /// Review the outcome without saving. Redirect --json to a file for apply.
    Preview {
        package: PathBuf,
        #[command(flatten)]
        recipe: Recipe,
        #[arg(long)]
        json: bool,
    },
    /// Check and publish one complete preview. Replaying the same receipt is safe.
    Apply {
        package: PathBuf,
        #[arg(long)]
        report: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

fn read_report(path: &Path) -> Result<DerivedReport> {
    const LIMIT: u64 = 8 << 20;
    ensure!(path.is_file(), "Expected a regular preview file");
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "Preview exceeds 8 MiB");
    serde_json::from_slice(&data).context("Expected the JSON output of derived preview")
}

pub(crate) fn cancellable<T>(work: impl FnOnce(Arc<AtomicBool>) -> Result<T>) -> Result<T> {
    let token = Arc::new(AtomicBool::new(interrupt::interrupted()));
    let cancel = token.clone();
    let (done, rx) = mpsc::channel::<()>();
    let watcher = std::thread::Builder::new()
        .name("preparation-stop".into())
        .spawn(move || {
            while !interrupt::interrupted() {
                if !matches!(
                    rx.recv_timeout(Duration::from_millis(20)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    return;
                }
            }
            cancel.store(true, Ordering::Release);
        })?;
    let result = work(token);
    drop(done);
    watcher
        .join()
        .map_err(|_| anyhow::anyhow!("Preparation cancellation worker failed"))?;
    ensure!(!interrupt::interrupted(), "Preparation cancelled");
    result
}

pub(crate) fn run(action: Action, events: bool) -> Result<()> {
    let _signals = interrupt::SignalGuard::install()?;
    match action {
        Action::Projection {
            package,
            source,
            key_column,
            json,
        } => {
            let session = open_cli_session(&package)?;
            let suggestion = session
                .suggest_spatial_crs(resolve_layer(&session, &source)?.parse()?, &key_column)?;
            if json {
                println!("{}", serde_json::to_string(&suggestion)?);
            } else {
                println!("{} — {}", suggestion.target_crs, suggestion.reason);
            }
        }
        Action::Check {
            package,
            source,
            key_column,
            coverage_tolerance,
            json,
        } => {
            let session = open_cli_session(&package)?;
            let request = GeometryCheckRequest {
                source: resolve_layer(&session, &source)?.parse()?,
                key_column,
                coverage_tolerance,
            };
            let report =
                cancellable(|cancel| Ok(session.geometry_check_with_cancel(request, cancel)?))?;
            if json {
                println!("{}", serde_json::to_string(&report)?);
            } else {
                let findings = report.findings;
                println!(
                    "{} features, {} invalid, {} empty or missing, {} diagnostics in {}",
                    findings.rows,
                    findings.invalid,
                    findings.empty_or_missing,
                    findings.problem_count,
                    report.crs
                );
                println!("Coverage checked — {}", findings.coverage_checked);
                for issue in findings.diagnostics {
                    println!(
                        "{}  {:?}  neighbor {:?}  bounds {:?}",
                        issue.key, issue.reason, issue.neighbor, issue.bounds
                    );
                }
                for warning in findings.warnings {
                    println!("Warning — {warning}");
                }
            }
        }
        Action::List { package, json } => {
            let statuses = open_cli_session(&package)?.derived_list()?;
            if json {
                println!("{}", serde_json::to_string(&statuses)?);
            } else {
                for status in statuses {
                    let state = if status.stale { "stale" } else { "current" };
                    println!(
                        "{}  {}  {} rows  {state}",
                        status.layer, status.request.name, status.rows
                    );
                    for warning in status.warnings {
                        println!("Warning — {warning}");
                    }
                }
            }
        }
        Action::Estimate {
            package,
            recipe,
            json,
        } => {
            let session = open_cli_session(&package)?;
            let estimate = session.derived_estimate(recipe.request(&session)?)?;
            if json {
                println!("{}", serde_json::to_string(&estimate)?);
            } else {
                println!(
                    "{} input rows, at most {} output rows, {} byte limit",
                    estimate.source_rows, estimate.maximum_rows, estimate.max_output_bytes
                );
                println!("{} — {}", estimate.crs, estimate.columns.join(", "));
            }
        }
        Action::Preview {
            package,
            recipe,
            json,
        } => {
            let session = open_cli_session(&package)?;
            let request = recipe.request(&session)?;
            let report =
                cancellable(|token| Ok(session.derived_prepare_with_cancel(request, token)?))?;
            if json {
                println!("{}", serde_json::to_string(&report)?);
            } else {
                println!(
                    "{} rows, {} added, {} changed, {} removed",
                    report.rows, report.added, report.changed, report.removed
                );
                println!(
                    "{} labels and {} overrides affected",
                    report.affected_labels, report.affected_overrides
                );
                if let Some(review) = report.sample {
                    println!(
                        "{} of {} points valid. Output fields {}",
                        review.valid,
                        review.rows.len(),
                        review.recipe.fields.join(", ")
                    );
                    for row in review.rows {
                        println!(
                            "{:?}  {}",
                            row.key,
                            row.value.map_or_else(
                                || row.reason.map_or("unknown", |v| v.code()).to_owned(),
                                |v| v.to_string()
                            )
                        );
                    }
                }
                if let Some(review) = report.process {
                    println!(
                        "Processing in {} — {} primary rows, {} secondary rows, {} empty results omitted",
                        report.crs, review.left_rows, review.right_rows, review.empty_omitted
                    );
                    if let Some(matches) = review.location {
                        println!(
                            "{} pairs, {} matched primary rows, {} with multiple matches, {} unmatched, {} unused secondary rows",
                            matches.pairs,
                            matches.matched,
                            matches.multiple,
                            matches.unmatched,
                            matches.unused_secondary
                        );
                        println!(
                            "Selected source keys {}",
                            serde_json::to_string(&matches.selected_keys)?
                        );
                        for field in matches.nulls {
                            println!("{} — {} null values excluded", field.field, field.excluded);
                        }
                    }
                    if let Some(distance) = review.distance {
                        println!(
                            "Source revision {} — {:?} in {:?}",
                            report.revision, distance.method, distance.unit
                        );
                        if let Some(p) = distance.projection {
                            println!("{}", p.reason);
                        }
                        if let Some(error) = distance.max_chord_error {
                            println!(
                                "Maximum chord error {error}, collapsed keys {:?}",
                                distance.collapsed_keys
                            );
                        }
                        println!(
                            "{} unmatched rows, {} rows with nearest ties",
                            distance.unmatched, distance.tied
                        );
                        for item in distance.samples {
                            println!("{}", serde_json::to_string(&item)?);
                        }
                    }
                    for field in review.fields {
                        println!("{}  {}", field.name, field.data_type);
                    }
                }
                if let Some(review) = report.repair {
                    println!(
                        "{} — {} repairs, {} with collapsed pieces, {} empty or missing",
                        review.algorithm, review.changed, review.collapsed, review.empty_or_missing
                    );
                    for change in review.changes {
                        println!(
                            "{} — {:?} to {:?}, {} collapsed pieces",
                            change.key, change.before, change.after, change.collapsed_pieces
                        );
                    }
                }
                if report.schema_changed {
                    println!("Output schema changed");
                }
                for warning in report.warnings {
                    println!("Warning — {warning}");
                }
                for conflict in report.conflicts {
                    println!("Cannot apply — {conflict}");
                }
            }
        }
        Action::Apply {
            package,
            report,
            json,
        } => {
            let report = read_report(&report)?;
            let mut session = open_cli_session(&package)?;
            let before = session.revision();
            let result =
                cancellable(|token| Ok(session.derived_apply_with_cancel(&report, token)?))?;
            if before != session.revision() {
                save_cli_session(&mut session, &package, events)?;
            }
            if json {
                println!("{}", serde_json::to_string(&result)?);
            } else {
                println!("Extract {} ({} rows)", result.layer, result.report.rows);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    #[derive(Parser)]
    struct TestCommand {
        #[command(subcommand)]
        action: Action,
    }
    #[test]
    fn rerun_and_new_extract_are_mutually_exclusive() {
        for (args, valid) in [
            (
                vec![
                    "preview",
                    "p",
                    "--source",
                    "a",
                    "--key-column",
                    "id",
                    "--name",
                    "result",
                    "--process",
                    "op.json",
                ],
                true,
            ),
            (
                vec![
                    "preview",
                    "p",
                    "--source",
                    "a",
                    "--key-column",
                    "id",
                    "--name",
                    "result",
                    "--process",
                    "op.json",
                    "--repair",
                ],
                false,
            ),
            (
                vec![
                    "check",
                    "p",
                    "--source",
                    "roads",
                    "--key-column",
                    "id",
                    "--coverage-tolerance",
                    "0",
                ],
                true,
            ),
            (
                vec![
                    "preview",
                    "p",
                    "--source",
                    "parcels",
                    "--key-column",
                    "code",
                    "--name",
                    "fixed",
                    "--repair",
                ],
                true,
            ),
            (vec!["preview", "p", "--rerun", "saved", "--repair"], false),
            (vec!["preview", "p", "--rerun", "saved"], true),
            (
                vec!["preview", "p", "--rerun", "saved", "--key", "A"],
                false,
            ),
            (
                vec!["preview", "p", "--source", "roads", "--name", "subset"],
                false,
            ),
            (
                vec![
                    "estimate",
                    "p",
                    "--source",
                    "roads",
                    "--key-column",
                    "code",
                    "--name",
                    "subset",
                    "--key",
                    "-3",
                ],
                true,
            ),
        ] {
            assert_eq!(
                TestCommand::try_parse_from(std::iter::once("carto").chain(args)).is_ok(),
                valid
            );
        }
    }
}
