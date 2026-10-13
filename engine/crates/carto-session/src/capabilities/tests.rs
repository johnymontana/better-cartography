//! Static completeness of the manifest (#321): every `Session` method, menu
//! action and cited binding is accounted for. `carto-ffi`'s
//! `capability_tests` and `carto-cli`'s `capability_coverage` check the FFI
//! exports and the CLI subcommands the same way.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::*;

/// Public `Session` methods that are engine plumbing rather than a user
/// operation, each with the reason; every other one needs a row.
const EXCLUDED: &[(&str, &str)] = &[
    (
        "Session.database",
        "borrows the DuckDB handle for the CLI and tests",
    ),
    (
        "Session.project",
        "borrows the model; project.json is document.project.get",
    ),
    (
        "Session.package_dir",
        "the package directory the session was opened from, for path resolution",
    ),
    (
        "Session.wait_for_scene",
        "blocks until the render thread is idle; tests, benchmarks, examples",
    ),
    ("Session.scene_builds", "scene build counter for tests"),
    ("Session.layer_builds", "layer build counter for tests"),
];

/// Files whose column-0 `pub fn`s are reachable from outside the crate (the
/// crate root and public modules); private modules count only through
/// `pub use` in lib.rs.
const PUBLIC_FREE_FN_FILES: &[&str] = &[
    "lib.rs",
    "terrain.rs",
    "terrain/catalog.rs",
    "terrain/editor.rs",
    "terrain/presets.rs",
    "terrain_execution.rs",
];

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_dir() -> PathBuf {
    crate_dir().join("../../..")
}

/// Every `.rs` file under `dir`, except test files and this module.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&d)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", d.display()))
            .map(|e| e.expect("a directory entry").path())
            .collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "capabilities" && name != "tests" {
                    stack.push(path);
                }
            } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
                out.push(path);
            }
        }
    }
    out
}

/// The identifier after `pub fn ` or `pub unsafe fn ` at the start of
/// `line` (after `indent`).
fn pub_fn_name<'a>(line: &'a str, indent: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(indent)?;
    let rest = rest
        .strip_prefix("pub fn ")
        .or_else(|| rest.strip_prefix("pub unsafe fn "))?;
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// `Session.<method>` for every `pub fn` of an `impl Session` block, and the
/// public free functions, as the manifest's `bindings.session` names them.
fn session_surface() -> BTreeSet<String> {
    let src = crate_dir().join("src");
    let mut out = BTreeSet::new();
    for path in rust_files(&src) {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let mut inside = false;
        for line in text.lines() {
            if line.starts_with("impl Session {") || line.starts_with("impl crate::Session {") {
                inside = true;
            } else if inside && line.starts_with('}') {
                inside = false;
            } else if inside && let Some(name) = pub_fn_name(line, "    ") {
                out.insert(format!("Session.{name}"));
            }
        }
        let relative = path
            .strip_prefix(&src)
            .expect("under src")
            .to_string_lossy()
            .replace('\\', "/");
        if PUBLIC_FREE_FN_FILES.contains(&relative.as_str()) {
            for line in text.lines() {
                if let Some(name) = pub_fn_name(line, "") {
                    out.insert(name.to_string());
                }
            }
        }
    }
    // `pub use module::{function, …};` in lib.rs re-exports a private
    // module's functions.
    let lib = std::fs::read_to_string(src.join("lib.rs")).expect("lib.rs");
    for statement in lib.split("pub use ").skip(1) {
        let statement = statement.split(';').next().unwrap_or_default();
        let Some((module, items)) = statement.split_once("::") else {
            continue;
        };
        if !src.join(format!("{module}.rs")).exists() {
            continue;
        }
        let items = items.trim().trim_start_matches('{').trim_end_matches('}');
        for item in items.split(',').map(str::trim) {
            if item.starts_with(|c: char| c.is_ascii_lowercase()) && super::is_ident(item) {
                out.insert(item.to_string());
            }
        }
    }
    out
}

fn cited(select: fn(&Bindings) -> &'static [&'static str]) -> BTreeSet<&'static str> {
    manifest()
        .iter()
        .flat_map(|row| select(&row.bindings).iter().copied())
        .collect()
}

#[test]
fn manifest_validates() {
    if let Err(problems) = validate() {
        panic!(
            "the capability manifest is invalid:\n  {}",
            problems.join("\n  ")
        );
    }
}

#[test]
fn ids_are_unique_and_match_the_pattern() {
    let rows = manifest();
    assert!(rows.len() > 100, "only {} rows", rows.len());
    for pair in rows.windows(2) {
        assert!(
            pair[0].id < pair[1].id,
            "{} is not unique or sorted",
            pair[1].id
        );
    }
    for row in rows {
        assert!(
            is_valid_id(row.id),
            "{} does not match {ID_PATTERN}",
            row.id
        );
        assert_eq!(find(row.id).map(|r| r.id), Some(row.id));
    }
    for bad in [
        "layer.opacity",
        "Layer.opacity.set",
        "layer.opacity.set.now",
        "layer..set",
        "layer.opacity-x.set",
        "_layer.opacity.set",
        "layer_x.opacity.set",
    ] {
        assert!(!is_valid_id(bad), "{bad} was accepted");
    }
    assert!(is_valid_id("terrain.node.set_parameter"));
    assert!(find("no.such.row").is_none());
}

#[test]
fn vocabularies_serialize_snake_case() {
    let names = |v: serde_json::Value| -> Vec<String> {
        v.as_array()
            .expect("an array")
            .iter()
            .map(|s| s.as_str().expect("a string").to_string())
            .collect()
    };
    let units = names(serde_json::to_value(Unit::ALL).unwrap());
    assert_eq!(units.len(), 15);
    assert!(units.contains(&"scale_denominator".to_string()));
    assert!(units.contains(&"international_feet".to_string()));
    let effects = names(serde_json::to_value(Effect::ALL).unwrap());
    assert_eq!(effects.len(), 7);
    assert!(effects.contains(&"staged_destructive_edit".to_string()));
    for name in units.iter().chain(&effects) {
        assert!(
            name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
            "{name} is not snake_case"
        );
    }
    for domain in [Domain::Document, Domain::Capability, Domain::Terrain] {
        assert_eq!(serde_json::to_value(domain).unwrap(), domain.name());
    }
    let states: Vec<serde_json::Value> = [
        Availability::Implemented,
        Availability::PendingAdapter { owner: "#1" },
        Availability::HostOnly,
        Availability::Unavailable { milestone: "M4" },
    ]
    .iter()
    .map(|a| serde_json::to_value(a).unwrap()["state"].clone())
    .collect();
    assert_eq!(states, Availability::STATES);
}

#[test]
fn rows_serialize_as_adr_0012_shows() {
    let json = to_json();
    assert_eq!(json["schema_version"], MANIFEST_SCHEMA_VERSION);
    assert_eq!(json["generated_by"], GENERATED_BY);
    let row = json["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "layer.opacity.set")
        .expect("layer.opacity.set");
    assert_eq!(row["domain"], "layer");
    assert_eq!(row["kind"], "action");
    assert_eq!(
        row["availability"],
        serde_json::json!({"state": "pending-adapter", "owner": "#326"})
    );
    assert_eq!(row["effect"], "reversible_edit");
    assert_eq!(row["undoable"], true);
    assert_eq!(
        row["arguments"][1],
        serde_json::json!({
            "name": "opacity", "type": "number", "unit": "fraction",
            "required": true, "doc": "0 transparent to 1 opaque."
        })
    );
    assert_eq!(
        row["bindings"]["ffi"],
        serde_json::json!(["Engine.set_layer_opacity"])
    );
    let unavailable = find("terrain.retouch.apply").unwrap();
    assert_eq!(
        serde_json::to_value(unavailable.availability).unwrap(),
        serde_json::json!({"state": "unavailable", "milestone": "M3.5 #317/#318/#477"})
    );
    let object = serde_json::to_value(ValueType::Object { doc: "x" }).unwrap();
    assert_eq!(object, serde_json::json!({"type": "object", "shape": "x"}));
}

/// #502 names each Foundation Models tool after its row, dots replaced by
/// underscores (`layer_opacity_set`); two ids must never map to one name.
#[test]
fn tool_names_are_unique() {
    let mut names = BTreeSet::new();
    for row in manifest() {
        let name = row.id.replace('.', "_");
        assert!(
            names.insert(name.clone()),
            "{} collides as tool {name}",
            row.id
        );
    }
}

/// Pending rows are reported apart from host-only and unavailable ones, by
/// the issue that owes the adapter, and only M3 issues owe adapters.
#[test]
fn pending_rows_are_reported_by_owner() {
    const ADAPTER_OWNERS: &[&str] = &[
        "#42", "#43", "#324", "#326", "#327", "#328", "#496", "#497", "#505", "#506",
    ];
    let counts = counts_by_state();
    assert_eq!(
        counts.iter().map(|(_, n)| n).sum::<usize>(),
        manifest().len()
    );
    let pending = counts
        .iter()
        .find(|(state, _)| *state == "pending-adapter")
        .map_or(0, |(_, n)| *n);
    assert!(pending > 0);
    for row in manifest() {
        if let Availability::PendingAdapter { owner } = row.availability {
            assert!(
                ADAPTER_OWNERS.contains(&owner),
                "{}: pending on {owner}, not an M3 adapter issue",
                row.id
            );
        }
    }
}

/// Every domain the user can edit can also be inspected: an edit row
/// without any inspect row in its domain would leave the agent blind to the
/// state it changes.
#[test]
fn edited_domains_have_inspection_rows() {
    let mut blind = Vec::new();
    for row in manifest() {
        let available = !matches!(row.availability, Availability::Unavailable { .. });
        if available && row.undoable {
            let inspected = manifest().iter().any(|other| {
                other.domain == row.domain
                    && other.kind == Kind::Inspect
                    && !matches!(other.availability, Availability::Unavailable { .. })
            });
            if !inspected {
                blind.push(row.id);
            }
        }
    }
    assert!(
        blind.is_empty(),
        "edits without inspection in their domain: {blind:?}"
    );
}

/// No row is `Implemented` before #43's `invoke` and the domain adapters
/// exist; this test is deleted, not edited, when the first adapter lands.
#[test]
fn no_row_claims_an_agent_path_before_invoke_exists() {
    let implemented: Vec<&str> = manifest()
        .iter()
        .filter(|r| r.availability == Availability::Implemented)
        .map(|r| r.id)
        .collect();
    assert!(
        implemented.is_empty(),
        "implemented before #43: {implemented:?}"
    );
}

#[test]
fn committed_capabilities_json_is_up_to_date() {
    for (file, contents) in files() {
        let path = repo_dir().join("schemas").join(file);
        let committed = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        assert!(
            committed == contents,
            "schemas/{file} is stale: run `cargo run -p carto-session --example capabilities` \
             from engine/ and commit the result"
        );
    }
}

#[test]
fn session_methods_have_rows() {
    let surface = session_surface();
    for (name, reason) in EXCLUDED {
        assert!(
            surface.contains(*name),
            "excluded {name} ({reason}) does not exist"
        );
    }
    let cited = cited(|b| b.session);
    let missing: Vec<&String> = surface
        .iter()
        .filter(|name| !cited.contains(name.as_str()) && !EXCLUDED.iter().any(|(e, _)| e == name))
        .collect();
    assert!(
        missing.is_empty(),
        "carto-session functions without a capability row (add one in \
         src/capabilities/, or to EXCLUDED with a reason): {missing:?}"
    );
    let unknown: Vec<&&str> = cited.iter().filter(|s| !surface.contains(**s)).collect();
    assert!(
        unknown.is_empty(),
        "capability rows cite carto-session functions that do not exist: {unknown:?}"
    );
    for (name, _) in EXCLUDED {
        assert!(!cited.contains(name), "{name} is both excluded and cited");
    }
}

/// What app/Sources declares: type names, function names and the menu's
/// `#selector(Type.member` targets.
struct AppSurface {
    types: BTreeSet<String>,
    functions: BTreeSet<String>,
    selectors: BTreeSet<String>,
    files: BTreeSet<String>,
}

fn words_after<'a>(text: &'a str, keyword: &str) -> impl Iterator<Item = &'a str> {
    text.match_indices(keyword).filter_map(move |(i, _)| {
        let before = text[..i].chars().next_back();
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let rest = &text[i + keyword.len()..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        (end > 0).then(|| &rest[..end])
    })
}

fn menu_selectors(menu: &str) -> BTreeSet<String> {
    menu.split("#selector(")
        .skip(1)
        .filter_map(|s| {
            let end = s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))?;
            Some(s[..end].to_string())
        })
        .collect()
}

fn app_surface() -> AppSurface {
    let sources = repo_dir().join("app/Sources");
    let mut surface = AppSurface {
        types: BTreeSet::new(),
        functions: BTreeSet::new(),
        selectors: BTreeSet::new(),
        files: BTreeSet::new(),
    };
    let mut stack = vec![sources.clone()];
    while let Some(d) = stack.pop() {
        for entry in
            std::fs::read_dir(&d).unwrap_or_else(|e| panic!("cannot read {}: {e}", d.display()))
        {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".swift") {
                continue;
            }
            surface.files.insert(name.to_string());
            let text = std::fs::read_to_string(&path).expect("a Swift file");
            for keyword in ["class ", "struct ", "enum ", "protocol ", "extension "] {
                surface
                    .types
                    .extend(words_after(&text, keyword).map(str::to_string));
            }
            surface
                .functions
                .extend(words_after(&text, "func ").map(str::to_string));
            surface.selectors.extend(menu_selectors(&text));
        }
    }
    surface
}

#[test]
fn menu_actions_have_rows() {
    let path = repo_dir().join("app/Sources/App/MainMenu.swift");
    let menu = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let cited = cited(|b| b.native);
    let missing: Vec<String> = menu_selectors(&menu)
        .into_iter()
        .filter(|s| {
            !["NSApplication.", "NSWindow.", "NSText."]
                .iter()
                .any(|p| s.starts_with(p))
        })
        .filter(|s| !cited.contains(s.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "menu actions without a capability row (cite them in a row's bindings.native): {missing:?}"
    );
}

#[test]
fn native_bindings_resolve() {
    let app = app_surface();
    let unknown: Vec<&str> = cited(|b| b.native)
        .into_iter()
        .filter(|s| {
            if s.ends_with(".swift") {
                return !app.files.contains(*s);
            }
            match s.split_once('.') {
                Some((ty, member)) => {
                    !app.selectors.contains(*s)
                        && !(app.types.contains(ty) && app.functions.contains(member))
                }
                None => !app.types.contains(*s),
            }
        })
        .collect();
    assert!(
        unknown.is_empty(),
        "capability rows cite app types or selectors that do not exist: {unknown:?}"
    );
}

/// `fn NAME(` after a `#[test]` attribute in the engine crates.
fn rust_test_names() -> BTreeSet<String> {
    let crates = crate_dir().join("..");
    let mut names = BTreeSet::new();
    let mut stack = vec![crates];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).expect("a directory") {
            let path = entry.expect("an entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "target" {
                    stack.push(path);
                }
                continue;
            }
            if !name.ends_with(".rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source file");
            for chunk in text.split("#[test]").skip(1) {
                if let Some(name) = words_after(chunk, "fn ").next() {
                    names.insert(name.to_string());
                }
            }
        }
    }
    names
}

#[test]
fn cited_tests_and_schemas_exist() {
    let tests = rust_test_names();
    let mut unknown = Vec::new();
    for row in manifest() {
        for test in row.tests {
            if !tests.contains(*test) {
                unknown.push(format!("{}: test {test}", row.id));
            }
        }
        let mut values: Vec<&ValueType> = row.arguments.iter().map(|p| &p.value).collect();
        values.push(&row.result);
        while let Some(value) = values.pop() {
            match value {
                ValueType::Array { of } => values.push(of),
                ValueType::Json { schema } => {
                    let (file, fragment) = schema.split_once('#').unwrap_or((schema, ""));
                    let path = repo_dir().join("schemas").join(file);
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        unknown.push(format!("{}: schema file {file}", row.id));
                        continue;
                    };
                    if let Some(def) = fragment.strip_prefix("/$defs/") {
                        let doc: serde_json::Value = serde_json::from_str(&text).expect("JSON");
                        if doc["$defs"].get(def).is_none() {
                            unknown.push(format!("{}: {schema}", row.id));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    assert!(
        unknown.is_empty(),
        "rows cite what does not exist: {unknown:?}"
    );
}

#[test]
fn json_schema_describes_the_document() {
    let schema: serde_json::Value = serde_json::from_str(&schema_file_contents()).unwrap();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    for def in [
        "Capability",
        "Parameter",
        "ValueType",
        "Availability",
        "Bindings",
    ] {
        assert!(schema["$defs"].get(def).is_some(), "no $defs/{def}");
    }
    let validator = jsonschema::validator_for(&schema).expect("the schema compiles");
    let errors: Vec<String> = validator
        .iter_errors(&to_json())
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(
        errors.is_empty(),
        "capabilities.json does not validate: {errors:?}"
    );
}
