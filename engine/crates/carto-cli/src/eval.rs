//! `carto eval validate|fixture|check` (#498, #545): checks eval tasks and
//! fixture recipes, generates fixture packages, and resolves a task's layer
//! references (`$layer:<name>`) against a generated package, through
//! `carto_session::eval`.
//! This module only reads the YAML files and prints; what a task must meet
//! and how a fixture is generated live in the session crate.
//!
//! `carto eval run` is the headless runner's (#331), with the JSONL
//! protocol `evals/README.md` describes; it is not defined here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use carto_core::eval::{EvalTask, FixtureRecipe};
use carto_session::eval::{
    EvalProblem, FixtureReceipt, ValidationReport, generate_fixture, parse_fixture_recipe,
    parse_task, resolve_task, task_references, validate_fixture_recipe, validate_task,
    validate_task_references,
};
use clap::Subcommand;
use serde_json::{Value, json};

mod runner;
mod suite;

#[derive(Subcommand)]
pub enum EvalAction {
    /// Run a task through an explicitly selected production macOS executable,
    /// then check its actual saved package and output artifacts. Mock results
    /// remain mock-only; missing prerequisites never qualify a model.
    Run {
        /// A task file or a directory of immediate task YAMLs.
        #[arg(required_unless_present = "task", conflicts_with = "task")]
        path: Option<PathBuf>,
        #[arg(long, required_unless_present = "path")]
        task: Option<PathBuf>,
        /// Only run task IDs with this literal prefix in a directory.
        #[arg(long, requires = "path")]
        filter: Option<String>,
        /// Explicit mock configuration per task ID; never a provider fallback.
        #[arg(long)]
        mock_config_dir: Option<PathBuf>,
        #[arg(long)]
        runner: PathBuf,
        /// Explicit host arguments, repeated; never interpreted by a shell.
        #[arg(long = "runner-arg", allow_hyphen_values = true)]
        runner_arguments: Vec<std::ffi::OsString>,
        /// A fresh output directory; existing results are never overwritten.
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Check eval tasks and fixture recipes against their schema, the
    /// capability manifest (assertions use implemented inspections only) and
    /// the files they name, and each task's layer references
    /// (`$layer:<name>`) against its recipe's import steps: one line per
    /// problem (`<file>:<pointer> <code> <message>`), exit status 1 on any.
    /// Without paths, every `evals/tasks/*.yaml` and
    /// `evals/fixtures/*.fixture.yaml`.
    Validate {
        /// Task files, or recipe files (`*.fixture.yaml`).
        paths: Vec<PathBuf>,
        /// Print `[{"file": …, "problems": […]}]` instead.
        #[arg(long)]
        json: bool,
        /// The repository root; found above the first path, or above the
        /// current directory, when left out.
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Generate fixture packages from their recipes,
    /// `evals/fixtures/<id>.fixture.yaml` → `evals/fixtures/<id>.bcarto`
    /// (every recipe when no id is given), printing each package's
    /// `project_sha256`.
    Fixture {
        /// Recipe ids, e.g. `empty`.
        ids: Vec<String>,
        /// Write `<dir>/<id>.bcarto` instead.
        #[arg(long, conflicts_with = "check")]
        out: Option<PathBuf>,
        /// Generate into a temporary directory and exit 1 when a hash
        /// differs from the recipe's recorded `project_sha256`.
        #[arg(long)]
        check: bool,
        /// The repository root; found above the current directory when
        /// left out.
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Validate tasks, generate each task's fixture into a temporary
    /// directory and resolve its layer references (`$layer:<name>`) against
    /// the package: `ok <file> (<n> reference(s) resolved)` per task, or one
    /// line per problem, exit status 1 on any. Without paths, every
    /// `evals/tasks/*.yaml`.
    Check {
        /// Task files.
        paths: Vec<PathBuf>,
        /// Print `[{"file": …, "problems": […], "resolved": <task or null>}]`
        /// instead.
        #[arg(long)]
        json: bool,
        /// The repository root; found above the first path, or above the
        /// current directory, when left out.
        #[arg(long)]
        root: Option<PathBuf>,
    },
}

/// The nearest ancestor of `start` (itself included) holding `evals/tasks`.
fn find_root(start: &Path) -> Option<PathBuf> {
    let start = start.canonicalize().ok()?;
    start
        .ancestors()
        .find(|dir| dir.join("evals").join("tasks").is_dir())
        .map(Path::to_path_buf)
}

fn root_of(root: Option<PathBuf>, near: Option<&Path>) -> Result<PathBuf> {
    if let Some(root) = root {
        return Ok(root);
    }
    let cwd = std::env::current_dir().context("the current directory")?;
    let start = near
        .and_then(|p| {
            let p = if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            };
            p.parent().map(Path::to_path_buf)
        })
        .unwrap_or(cwd.clone());
    find_root(&start)
        .or_else(|| find_root(&cwd))
        .with_context(|| {
            format!(
                "no evals/tasks directory above {}; pass --root <repository root>",
                start.display()
            )
        })
}

/// `*.yaml` files of `dir` whose name ends in `suffix`, sorted.
fn yaml_files(dir: &Path, suffix: &str) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    for entry in entries {
        let path = entry?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(suffix) {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn is_recipe(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".fixture.yaml"))
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> ValidationReport {
    ValidationReport {
        problems: vec![EvalProblem {
            path: path.into(),
            code: code.into(),
            message: message.into(),
        }],
    }
}

/// A YAML file as JSON, or its `schema` problem.
fn read_yaml(path: &Path) -> Result<Value, ValidationReport> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| problem("", "schema", format!("cannot read the file: {e}")))?;
    serde_yaml_ng::from_str::<Value>(&text)
        .map_err(|e| problem("", "schema", format!("not YAML: {e}")))
}

/// The file's name without `suffix`, which must be the document's id.
fn check_id(path: &Path, suffix: &str, id: &str, report: &mut ValidationReport) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let stem = name.strip_suffix(suffix).unwrap_or(name);
    if stem != id {
        report.problems.push(EvalProblem {
            path: "/id".into(),
            code: "schema".into(),
            message: format!("the id is {id:?} but the file is {name}; name it {id}{suffix}"),
        });
    }
}

/// The parsed recipe `evals/fixtures/<id>.fixture.yaml`, or `None` when it
/// is absent or invalid (its own validation reports that).
fn load_recipe(root: &Path, id: &str) -> Option<FixtureRecipe> {
    let path = root
        .join("evals")
        .join("fixtures")
        .join(format!("{id}.fixture.yaml"));
    parse_fixture_recipe(&read_yaml(&path).ok()?).ok()
}

/// Every problem of a parsed task: [`validate_task`], its file name, and
/// its references against its recipe (unless the recipe is missing, which
/// is already reported as `fixture_missing`).
fn validate_parsed_task(path: &Path, task: &EvalTask, root: &Path) -> ValidationReport {
    let mut report = validate_task(task, root);
    check_id(path, ".yaml", &task.id, &mut report);
    if !report.problems.iter().any(|p| p.code == "fixture_missing")
        && let Some(recipe) = load_recipe(root, &task.fixture)
    {
        report
            .problems
            .extend(validate_task_references(task, &recipe).problems);
    }
    report
}

/// Every problem of one task or recipe file.
fn validate_file(path: &Path, root: &Path) -> ValidationReport {
    let doc = match read_yaml(path) {
        Ok(doc) => doc,
        Err(report) => return report,
    };
    if is_recipe(path) {
        match parse_fixture_recipe(&doc) {
            Ok(recipe) => {
                let mut report = validate_fixture_recipe(&recipe, root);
                check_id(path, ".fixture.yaml", &recipe.id, &mut report);
                report
            }
            Err(report) => report,
        }
    } else {
        match parse_task(&doc) {
            Ok(task) => validate_parsed_task(path, &task, root),
            Err(report) => report,
        }
    }
}

/// `path` relative to `root` when it is under it, for messages.
fn shown(path: &Path, root: &Path) -> String {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    canonical
        .strip_prefix(&root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// `carto eval check` of one task file: how many references it has and the
/// resolved task, or its problems. `packages` holds each recipe's actual receipt,
/// generated once per run.
fn check_file(
    path: &Path,
    root: &Path,
    scratch: &Path,
    packages: &mut BTreeMap<String, Result<FixtureReceipt, String>>,
) -> Result<(usize, EvalTask), ValidationReport> {
    let doc = read_yaml(path)?;
    let task = parse_task(&doc)?;
    let report = validate_parsed_task(path, &task, root);
    if !report.is_ok() {
        return Err(report);
    }
    let Some(recipe) = load_recipe(root, &task.fixture) else {
        return Err(problem(
            "/fixture",
            "fixture_missing",
            format!(
                "evals/fixtures/{}.fixture.yaml does not parse: `carto eval validate` it",
                task.fixture
            ),
        ));
    };
    let receipt = packages
        .entry(recipe.id.clone())
        .or_insert_with(|| {
            let package = scratch.join(format!("{}.bcarto", recipe.id));
            generate_fixture(&recipe, root, &package).map_err(|e| e.to_string())
        })
        .clone()
        .map_err(|e| {
            problem(
                "/fixture",
                "fixture_missing",
                format!("fixture {} could not be generated: {e}", recipe.id),
            )
        })?;
    let resolved = resolve_task(&task, &recipe, Path::new(&receipt.package), &receipt)?;
    Ok((task_references(&task).len(), resolved))
}

pub fn run(action: EvalAction) -> Result<()> {
    match action {
        EvalAction::Run {
            path,
            task,
            filter,
            mock_config_dir,
            runner,
            runner_arguments,
            out,
            root,
        } => {
            let selected = path
                .or(task)
                .context("a task file or directory is required")?;
            if selected.is_dir() || mock_config_dir.is_some() || filter.is_some() {
                suite::run(
                    selected,
                    runner,
                    runner_arguments,
                    mock_config_dir,
                    filter.as_deref(),
                    out,
                    root,
                )?;
            } else {
                runner::run(runner::Options {
                    task: selected,
                    runner,
                    arguments: runner_arguments,
                    output: out,
                    root,
                })?;
            }
        }
        EvalAction::Check { paths, json, root } => {
            let root = root_of(root, paths.first().map(PathBuf::as_path))?;
            let files = if paths.is_empty() {
                yaml_files(&root.join("evals").join("tasks"), ".yaml")?
            } else {
                paths
            };
            if files.is_empty() {
                bail!("no task files under {}", root.display());
            }
            let scratch = tempfile::tempdir().context("a temporary directory")?;
            let mut packages = BTreeMap::new();
            let mut results = Vec::new();
            let mut problems = 0;
            for file in &files {
                let name = shown(file, &root);
                let (report, references, resolved) =
                    match check_file(file, &root, scratch.path(), &mut packages) {
                        Ok((n, resolved)) => (ValidationReport::default(), n, Some(resolved)),
                        Err(report) => (report, 0, None),
                    };
                problems += report.problems.len();
                if !json {
                    if report.is_ok() {
                        println!("ok {name} ({references} reference(s) resolved)");
                    }
                    for p in &report.problems {
                        println!("{name}:{} {} {}", p.path, p.code, p.message);
                    }
                }
                results.push(json!({
                    "file": name,
                    "problems": report.problems,
                    "resolved": resolved,
                }));
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            }
            if problems > 0 {
                bail!("{problems} problem(s) in {} file(s)", files.len());
            }
        }
        EvalAction::Validate { paths, json, root } => {
            let root = root_of(root, paths.first().map(PathBuf::as_path))?;
            let files = if paths.is_empty() {
                let evals = root.join("evals");
                let mut files = yaml_files(&evals.join("tasks"), ".yaml")?;
                files.extend(yaml_files(&evals.join("fixtures"), ".fixture.yaml")?);
                files
            } else {
                paths
            };
            if files.is_empty() {
                bail!("no task or fixture recipe files under {}", root.display());
            }
            let mut results = Vec::new();
            let mut problems = 0;
            for file in &files {
                let report = validate_file(file, &root);
                let name = shown(file, &root);
                problems += report.problems.len();
                if !json {
                    if report.is_ok() {
                        println!("ok {name}");
                    }
                    for p in &report.problems {
                        println!("{name}:{} {} {}", p.path, p.code, p.message);
                    }
                }
                results.push(json!({"file": name, "problems": report.problems}));
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            }
            if problems > 0 {
                bail!("{problems} problem(s) in {} file(s)", files.len());
            }
        }
        EvalAction::Fixture {
            ids,
            out,
            check,
            root,
        } => {
            let root = root_of(root, None)?;
            let fixtures = root.join("evals").join("fixtures");
            let files = if ids.is_empty() {
                yaml_files(&fixtures, ".fixture.yaml")?
            } else {
                ids.iter()
                    .map(|id| fixtures.join(format!("{id}.fixture.yaml")))
                    .collect()
            };
            if files.is_empty() {
                bail!("no fixture recipes in {}", fixtures.display());
            }
            let scratch = tempfile::tempdir().context("a temporary directory")?;
            let mut differ = 0;
            for file in &files {
                let name = shown(file, &root);
                let doc = read_yaml(file).map_err(|r| report_error(&name, &r))?;
                let recipe = parse_fixture_recipe(&doc).map_err(|r| report_error(&name, &r))?;
                let package = if check {
                    scratch.path().join(format!("{}.bcarto", recipe.id))
                } else if let Some(dir) = &out {
                    std::fs::create_dir_all(dir)
                        .with_context(|| format!("creating {}", dir.display()))?;
                    dir.join(format!("{}.bcarto", recipe.id))
                } else {
                    root.join("evals").join(&recipe.package)
                };
                let receipt = generate_fixture(&recipe, &root, &package)
                    .with_context(|| format!("generating {name}"))?;
                let hash = &receipt.project_sha256;
                if check {
                    if *hash == recipe.project_sha256 {
                        println!("ok {} project_sha256 {hash}", recipe.id);
                    } else {
                        differ += 1;
                        println!(
                            "{name}:/project_sha256 fixture_hash generated {hash}, recorded {}",
                            recipe.project_sha256
                        );
                    }
                } else {
                    println!("wrote {} project_sha256 {hash}", receipt.package);
                    if *hash != recipe.project_sha256 {
                        eprintln!(
                            "note: {name} records project_sha256 {}; record {hash} if the \
                             change is intended",
                            recipe.project_sha256
                        );
                    }
                }
            }
            if differ > 0 {
                bail!(
                    "{differ} fixture(s) differ from their recorded project_sha256: \
                     run `carto eval fixture` and record the printed hash if the change is intended"
                );
            }
        }
    }
    Ok(())
}

fn report_error(name: &str, report: &ValidationReport) -> anyhow::Error {
    let lines: Vec<String> = report
        .problems
        .iter()
        .map(|p| format!("{name}:{} {} {}", p.path, p.code, p.message))
        .collect();
    anyhow::anyhow!("{}", lines.join("\n"))
}

#[cfg(test)]
mod argument_tests {
    use super::*;
    use clap::Parser;
    #[derive(Parser)]
    struct Args {
        #[command(subcommand)]
        action: EvalAction,
    }
    #[test]
    fn explicit_runner_and_exactly_one_selector_are_required() {
        assert!(Args::try_parse_from(["eval", "run", "directory", "--runner", "/bin/cat"]).is_ok());
        assert!(
            Args::try_parse_from(["eval", "run", "--task", "file", "--runner", "/bin/cat"]).is_ok()
        );
        for args in [
            vec![
                "eval",
                "run",
                "directory",
                "--task",
                "file",
                "--runner",
                "/bin/cat",
            ],
            vec!["eval", "run", "directory"],
            vec!["eval", "run", "--runner", "/bin/cat"],
        ] {
            assert!(Args::try_parse_from(args).is_err());
        }
    }
}
