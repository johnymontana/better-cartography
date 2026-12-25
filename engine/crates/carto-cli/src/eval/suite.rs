//! Deterministic selection and reporting over the existing single-case runner.
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::runner;

struct Case {
    path: PathBuf,
    id: String,
    arguments: Vec<OsString>,
}

pub(super) fn run(
    selected: PathBuf,
    executable: PathBuf,
    arguments: Vec<OsString>,
    mock_configs: Option<PathBuf>,
    filter: Option<&str>,
    output: Option<PathBuf>,
    root: Option<PathBuf>,
) -> Result<()> {
    let root = super::root_of(root, Some(&selected))?.canonicalize()?;
    let cases = select(
        &selected,
        &root,
        &arguments,
        mock_configs.as_deref(),
        filter,
    )?;
    let executable = executable
        .canonicalize()
        .context("the explicit runner executable")?;
    if !executable.is_file() {
        bail!("the runner must be an executable file");
    }
    let output = output.unwrap_or_else(|| {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        root.join(".claude/evals").join(format!("suite-{stamp}"))
    });
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::create_dir(&output).context("a fresh suite output directory is required")?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o700))?;
    let output = output.canonicalize()?;
    let _signals = runner::SignalGuard::install()?;
    let mut rows = Vec::new();
    for case in &cases {
        let child = output.join(&case.id);
        if runner::interrupted() {
            std::fs::create_dir(&child)?;
            std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700))?;
            runner::private_json(
                &child.join("result.json"),
                &json!({
                    "schema_version":1,"task_id":case.id,"passed":false,
                    "qualification":"unqualified","code":"not_run_after_interrupt"
                }),
            )?;
        } else {
            // One real subprocess and independent fixture per task. An ordinary
            // scoring/startup failure cannot prevent later cases from reporting.
            if let Err(error) = runner::run_case(runner::Options {
                task: case.path.clone(),
                runner: executable.clone(),
                arguments: case.arguments.clone(),
                output: Some(child.clone()),
                root: Some(root.clone()),
            }) && !child.join("result.json").exists()
            {
                // A pre-inference race (e.g. removed input) remains a failed
                // row, with private diagnostics rather than missing evidence.
                if !child.exists() {
                    std::fs::create_dir(&child)?;
                    std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700))?;
                }
                runner::private_json(
                    &child.join("result.json"),
                    &json!({
                        "schema_version":1,"task_id":case.id,"passed":false,
                        "qualification":"unqualified","code":"case_failure","message":error.to_string()
                    }),
                )?;
            }
        }
        rows.push(row(&case.id, &child)?);
    }
    let passed = rows.iter().filter(|row| row["passed"] == true).count();
    runner::private_json(
        &output.join("suite-result.json"),
        &json!({
            "schema_version":1,"task_count":rows.len(),"passed":passed,
            "failed":rows.len()-passed,"results":rows
        }),
    )?;
    println!(
        "suite {passed}/{} passed; artifacts {}",
        cases.len(),
        output.display()
    );
    if passed != cases.len() {
        bail!("{} selected eval case(s) failed", cases.len() - passed);
    }
    Ok(())
}

fn row(id: &str, directory: &Path) -> Result<Value> {
    let result: Value = serde_json::from_slice(&std::fs::read(directory.join("result.json"))?)?;
    let done_path = directory.join("runner-done.json");
    let done: Value = if done_path.is_file() {
        serde_json::from_slice(&std::fs::read(done_path)?)?
    } else {
        Value::Null
    };
    let mut row = json!({"task_id":id,"artifacts":id,"passed":result["passed"]==true,
        "qualification":result["qualification"].as_str().unwrap_or("unqualified")});
    for field in [
        "provider_kind",
        "generation_started",
        "outcome",
        "completion",
        "completion_turn_index",
    ] {
        row[field] = done[field].clone();
    }
    Ok(row)
}

fn select(
    selected: &Path,
    root: &Path,
    arguments: &[OsString],
    mock_configs: Option<&Path>,
    filter: Option<&str>,
) -> Result<Vec<Case>> {
    let selected = selected
        .canonicalize()
        .context("the selected task file or directory")?;
    let directory = selected.is_dir();
    let mut files = if directory {
        super::yaml_files(&selected, ".yaml")?
    } else {
        vec![selected.clone()]
    };
    if let Some(prefix) = filter {
        if !directory || prefix.is_empty() {
            bail!("--filter requires a directory and a nonempty task ID prefix");
        }
        // Validate selected IDs against the filename below. A malformed
        // unrelated draft should not prevent a focused run.
        files.retain(|path| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|id| id.starts_with(prefix))
        });
    }
    if files.is_empty() {
        bail!("the selected suite contains no task YAML files");
    }
    if mock_configs.is_some()
        && arguments.iter().any(|arg| {
            arg.to_str()
                .is_some_and(|arg| arg == "--configuration" || arg.starts_with("--configuration="))
        })
    {
        bail!("--mock-config-dir conflicts with runner --configuration arguments");
    }
    let configs = mock_configs
        .map(Path::canonicalize)
        .transpose()
        .context("the explicit mock configuration directory")?;
    if configs.as_ref().is_some_and(|path| !path.is_dir()) {
        bail!("--mock-config-dir must be a directory");
    }
    let mut ids = BTreeSet::new();
    let mut cases = Vec::new();
    for path in files {
        let canonical = path.canonicalize()?;
        if directory && !canonical.starts_with(&selected) {
            bail!("a task symlink escapes the selected directory");
        }
        if !canonical.is_file() {
            bail!("selected task is not a regular file");
        }
        let document = super::read_yaml(&path).map_err(|r| super::report_error("task", &r))?;
        let task = carto_session::eval::parse_task(&document)
            .map_err(|r| super::report_error("task", &r))?;
        // Existing validation checks safe slug IDs, filename equality, inputs,
        // fixture references and all frozen oracles before any process starts.
        let report = super::validate_parsed_task(&path, &task, root);
        if !report.is_ok() {
            return Err(super::report_error("task", &report));
        }
        if !ids.insert(task.id.clone()) {
            bail!("duplicate task ID in selected suite");
        }
        let mut args = arguments.to_vec();
        if let Some(configs) = &configs {
            let config = configs
                .join(format!("{}.mock.json", task.id))
                .canonicalize()
                .context("a mock configuration is required for every selected task ID")?;
            if !config.starts_with(configs) {
                bail!("a mock configuration symlink escapes its directory");
            }
            validate_mock(&config)?;
            args.push("--configuration".into());
            args.push(config.into_os_string());
        }
        cases.push(Case {
            path,
            id: task.id,
            arguments: args,
        });
    }
    Ok(cases)
}

/// Mirrors the explicit mock bootstrap's bounded data shape, not its behavior.
/// Actual configuration decoding/SDK execution remains in the Swift runner.
fn validate_mock(path: &Path) -> Result<()> {
    let file = std::fs::File::open(path)?;
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take((1 << 20) + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 1 << 20 {
        bail!("mock configuration exceeds the bootstrap limit");
    }
    let value: Value = serde_json::from_slice(&bytes).context("invalid mock configuration JSON")?;
    let fields = value
        .as_object()
        .context("mock configuration must be an object")?;
    if value["schema_version"] != 1
        || value["provider"] != "mock"
        || value["capability_scope"] != "full"
        || fields.keys().any(|key| {
            ![
                "schema_version",
                "provider",
                "capability_scope",
                "resource_profile",
                "script",
                "mock_skill_library_directory",
            ]
            .contains(&key.as_str())
        })
        || fields
            .get("resource_profile")
            .is_some_and(|v| !matches!(v.as_str(), Some("memory-16gb" | "memory-higher")))
    {
        bail!(
            "suite mock configuration must explicitly select schema 1, provider mock and full scope"
        );
    }
    if let Some(raw) = fields.get("mock_skill_library_directory")
        && !raw.is_null()
    {
        let relative = raw
            .as_str()
            .context("mock skill library must be a relative directory or null")?;
        if relative.is_empty()
            || relative.len() > 4096
            || relative.starts_with('/')
            || relative.contains('\\')
            || relative.contains('\0')
            || relative
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            bail!("mock skill library requires safe relative path components");
        }
        let parent = path
            .parent()
            .context("the explicit configuration parent")?
            .canonicalize()?;
        let directory = parent
            .join(relative)
            .canonicalize()
            .context("the mock skill fixture directory")?;
        if directory == parent || !directory.starts_with(&parent) || !directory.is_dir() {
            bail!(
                "mock skill fixture directory must stay strictly beneath the configuration parent"
            );
        }
    }
    let turns = value["script"]
        .as_array()
        .context("mock script must be an array")?;
    if turns.len() > 128 {
        bail!("mock script exceeds 128 streams");
    }
    let mut count = 0;
    for turn in turns {
        for step in turn.as_array().context("mock stream must be an array")? {
            count += 1;
            let object = step.as_object().context("mock step must be an object")?;
            let valid = (object.len() == 1 && step["text"].is_string())
                || (object.len() == 1 && step["delay_ms"].as_u64().is_some_and(|ms| ms <= 120_000))
                || ((object.len() == 2 || (object.len() == 3 && object.contains_key("call_id")))
                    && object
                        .keys()
                        .all(|key| ["tool", "arguments", "call_id"].contains(&key.as_str()))
                    && object.get("call_id").is_none_or(|id| {
                        id.as_str().is_some_and(|id| {
                            !id.is_empty() && id.len() <= 128 && !id.contains('\0')
                        })
                    })
                    && step["tool"]
                        .as_str()
                        .is_some_and(|name| !name.is_empty() && name.len() <= 128)
                    && step["arguments"].is_object());
            if !valid || count > 1024 {
                bail!("invalid or oversized mock script step");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("evals/fixtures")).unwrap();
        std::fs::write(dir.path().join("evals/fixtures/empty.fixture.yaml"), "{}").unwrap();
        dir
    }
    fn task(root: &Path, id: &str) -> PathBuf {
        let path = root.join(format!("{id}.yaml"));
        std::fs::write(&path, serde_json::to_vec(&json!({"schema_version":1,"id":id,"title":"test","domain":"layer","fixture":"empty",
            "turns":[{"turn":"prompt","text":"Read layers."}],"expected":{"outcome":"completed","assertions":[]},
            "budgets":{"wall_seconds":10,"tool_calls":10},"provenance":{"established_by":"conformance","reference":"layer_tree_list_matches_session"}})).unwrap()).unwrap();
        path
    }
    #[test]
    fn selection_is_sorted_and_empty_or_escaping_ids_fail() {
        let root = root();
        assert!(select(root.path(), root.path(), &[], None, None).is_err());
        task(root.path(), "z-case");
        task(root.path(), "a-case");
        let cases = select(root.path(), root.path(), &[], None, None).unwrap();
        assert_eq!(
            cases.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["a-case", "z-case"]
        );
        let path = task(root.path(), "bad");
        let mut doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        doc["id"] = json!("../escape");
        std::fs::write(&path, doc.to_string()).unwrap();
        assert!(select(root.path(), root.path(), &[], None, None).is_err());
    }
    #[test]
    fn prefix_filters_before_configuration_selection_and_cannot_pass_empty() {
        let root = root();
        let path = task(root.path(), "m5-page");
        task(root.path(), "other-m5-task");
        let configs = root.path().join("mocks");
        std::fs::create_dir(&configs).unwrap();
        std::fs::write(
            configs.join("m5-page.mock.json"),
            json!({"schema_version":1,"provider":"mock","capability_scope":"full","script":[]})
                .to_string(),
        )
        .unwrap();
        let choose =
            |dir: &Path, prefix: &str| select(dir, root.path(), &[], Some(&configs), Some(prefix));
        let cases = choose(root.path(), "m5-").unwrap();
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0].id, "m5-page");
        assert!(choose(&path, "m5-").is_err());
        assert!(choose(root.path(), "").is_err());
        assert!(choose(root.path(), "absent").is_err());
    }
    #[test]
    fn duplicate_body_ids_and_task_symlink_escapes_are_rejected() {
        let root = root();
        let first = task(root.path(), "a-case");
        std::fs::copy(&first, root.path().join("b-case.yaml")).unwrap();
        assert!(select(root.path(), root.path(), &[], None, None).is_err());
        std::fs::remove_file(root.path().join("b-case.yaml")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let file = task(outside.path(), "escape");
        std::os::unix::fs::symlink(file, root.path().join("escape.yaml")).unwrap();
        assert!(select(root.path(), root.path(), &[], None, None).is_err());
    }
    #[test]
    fn all_mock_configs_are_preflighted_and_cannot_select_actual_models() {
        let root = root();
        let path = task(root.path(), "a-case");
        let configs = root.path().join("mocks");
        std::fs::create_dir(&configs).unwrap();
        assert!(select(&path, root.path(), &[], Some(&configs), None).is_err());
        let config = configs.join("a-case.mock.json");
        for provider in ["local", "mock"] {
            std::fs::write(&config, json!({"schema_version":1,"provider":provider,"capability_scope":"full","script":[]}).to_string()).unwrap();
            assert_eq!(
                select(&path, root.path(), &[], Some(&configs), None).is_ok(),
                provider == "mock"
            );
        }
        assert!(
            select(
                &path,
                root.path(),
                &["--configuration=other.json".into()],
                Some(&configs),
                None
            )
            .is_err()
        );
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::remove_file(&config).unwrap();
        std::os::unix::fs::symlink(outside.path(), &config).unwrap();
        assert!(select(&path, root.path(), &[], Some(&configs), None).is_err());
    }
    #[test]
    fn failed_rows_preserve_actual_attempt_identity_without_promoting_qualification() {
        let root = tempfile::tempdir().unwrap();
        runner::private_json(
            &root.path().join("result.json"),
            &json!({"passed":false,"qualification":"unqualified"}),
        )
        .unwrap();
        runner::private_json(&root.path().join("runner-done.json"), &json!({"provider_kind":"local","generation_started":true,"outcome":"completed","completion":null,"completion_turn_index":0})).unwrap();
        let row = row("case", root.path()).unwrap();
        assert_eq!(row["passed"], false);
        assert_eq!(row["qualification"], "unqualified");
        assert_eq!(row["provider_kind"], "local");
        assert_eq!(row["generation_started"], true);
        assert!(row["completion"].is_null());
    }
    #[test]
    fn mock_skill_paths_and_literal_ids_preflight_before_any_child() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let config = root.path().join("case.mock.json");
        std::fs::create_dir(root.path().join("skills")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
        for (path, allowed) in [
            (json!("skills"), true),
            (json!(null), true),
            (json!("../outside"), false),
            (json!("escape"), false),
            (json!("/tmp"), false),
            (json!("skills//x"), false),
        ] {
            std::fs::write(&config,json!({"schema_version":1,"provider":"mock","capability_scope":"full","mock_skill_library_directory":path,"script":[]}).to_string()).unwrap();
            assert_eq!(validate_mock(&config).is_ok(), allowed);
        }
        for (id, allowed) in [
            (json!("same-sdk-id"), true),
            (json!(null), false),
            (json!(""), false),
            (json!("x".repeat(129)), false),
        ] {
            std::fs::write(&config,json!({"schema_version":1,"provider":"mock","capability_scope":"full","script":[[{"tool":"layer_tree_list","arguments":{},"call_id":id}]]}).to_string()).unwrap();
            assert_eq!(validate_mock(&config).is_ok(), allowed);
        }
        for provider in ["local", "unknown"] {
            std::fs::write(&config,json!({"schema_version":1,"provider":provider,"capability_scope":"full","mock_skill_library_directory":null,"script":[]}).to_string()).unwrap();
            assert!(validate_mock(&config).is_err());
        }
    }
}
