//! Static completeness of the manifest (#321): every `Session` method, menu
//! action, sheet, inspector and cited binding is accounted for. `carto-ffi`'s
//! `capability_tests` and `carto-cli`'s `capability_coverage` check the FFI
//! exports and the CLI subcommands the same way.
//!
//! These are text scanners, not compilers: they read column-0 declarations
//! of the Rust sources and brace-nested declarations of the Swift sources.
//! The fixture tests below pin what each one finds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::*;

/// Public `Session` methods and free functions that are engine plumbing
/// rather than a user operation, each with the reason; every other one
/// needs a row.
const EXCLUDED: &[(&str, &str)] = &[
    (
        "Session.install_world_cover_smoke",
        "#1145 Mac smoke host only. Restrict WorldCover replay to one credential-free loopback tile. No production or model entry point.",
    ),
    (
        "Session.install_swiss_smoke",
        "#1165 Mac smoke host only. Constrain Swiss requests to one loopback listener. No production or model entry point.",
    ),
    (
        "Session.inherit_legacy_identity",
        "#521 candidate identity plumbing for a migrated reload of the open package, called by replace_document and the FFI's prepared open; reopening remains document.package.open",
    ),
    (
        "Session.finish_proposal_begin",
        "#501 exact-origin publication of ordinary off-lock staging; no model authority",
    ),
    (
        "Session.finish_proposal_preview_invocation",
        "#501 exact-origin completion of ordinary off-lock proposal preview; no model authority",
    ),
    (
        "evaluate_assertions_with_tools",
        "#666 trusted harness compares authenticated producer evidence; never a model tool or self-qualification grant",
    ),
    (
        "evaluate_assertions",
        "#331 trusted eval harness checks final state/files, never a model tool or self-qualification grant",
    ),
    (
        "evaluate_skill_reads",
        "#510 trusted eval harness checks the runner's skill-read receipts; never a model tool or self-qualification grant",
    ),
    (
        "read_verified_tools",
        "#331 trusted eval evidence reader verifies producer artifacts; never model-authored evidence or authority",
    ),
    (
        "Session.prepare_agent_invocation",
        "#506 controlled preparation of ordinary capabilities; no model authority",
    ),
    (
        "Session.finish_output_preparation",
        "#506 exact-source finish of off-lock ordinary output; no model authority",
    ),
    (
        "Session.finish_extent_invocation",
        "#506 exact-source finish of off-lock extent inspection; no model authority",
    ),
    (
        "Session.finish_database_query",
        "#728 exact-origin finish of off-lock ordinary SQL inspection; no model authority",
    ),
    (
        "Session.hydro_fixture_for_test",
        "#345 test-support-only pinned HydroSHEDS archives on loopback. Unavailable to clients and models in production.",
    ),
    (
        "search_online_smoke",
        "#1147 test-support only. Replay the reviewed directory query against a fixed loopback fixture in the isolated Mac host. No production or model entry point.",
    ),
    (
        "Session.set_database_query_test_configuration",
        "#728 test-support-only per-Session native execution fixture; absent from production and model authority",
    ),
    (
        "Session.validate_local_terrain_input",
        "#611 shared transitive source authorization preflight; source reads belong to their operation rows",
    ),
    (
        "Session.set_native_host_context_for_lifecycle",
        "#504 native UI selection bound to captured lifecycle, no model authority; ADR0013",
    ),
    (
        "Session.undo_native_step",
        "#504 host-only exact native history forwarding; no model authority; ADR0013",
    ),
    (
        "Session.redo_native_step",
        "#504 host-only exact native history forwarding; no model authority; ADR0013",
    ),
    (
        "Session.check_image_link_instance",
        "#913 host-only publication guard for the displayed inventory's exact document instance; it grants no independent read or edit",
    ),
    (
        "Session.with_native_edit",
        "#504 host-only captured native document/Close commit forwarding; no model authority; ADR0013",
    ),
    (
        "Session.begin_agent_run_scoped",
        "#672 host-only immutable client tool/constraint scope; never model JSON authority; ADR0013",
    ),
    (
        "Session.authorize_agent_user_constraint_request",
        "#44/#556 exact fresh host user-event lease, run/Stop bound; never model callable; ADR0013",
    ),
    (
        "Session.authorize_agent_host_context_request",
        "#44/#556 exact host-built context lease, opaque run scope; never model authority; ADR0013",
    ),
    (
        "Session.agent_document_control",
        "#579 opaque captured lifecycle mirror; no model authority or current-window routing; ADR0013",
    ),
    (
        "Session.close_agent_document_resources",
        "#579 background cleanup only for captured epoch/UUID; no model callable authority; ADR0013",
    ),
    (
        "Session.prepare_native_save_effect",
        "#579 off-main exact run-owned native save checkpoint/proof; no model-callable authority; ADR0013",
    ),
    (
        "Session.snapshot_package_write_for_native_effect",
        "#579 actual native writer consumes exact issued epoch proof; no model-selectable authority; ADR0013",
    ),
    (
        "Session.apply_native_document_effect",
        "#579 exact issued native proof forwards existing document handlers; never a model operation; ADR0013",
    ),
    (
        "Session.set_native_host_context_for_effect",
        "#579 exact issued native selection proof; no model-selected authority; ADR0013",
    ),
    (
        "Session.begin_agent_run",
        "#44 host-only opaque run identity/commit revocation; never a model tool; ADR0013",
    ),
    (
        "Session.invoke_agent_controlled",
        "#44 run-bound forwarding of ordinary invoke; no model-selected authority; ADR0013",
    ),
    (
        "Session.grant_agent_approval",
        "#44 actual host approval bound to originating run; model cannot authorize itself; ADR0013",
    ),
    (
        "Session.revoke_agent_approval",
        "#44 exact-owner cleanup, never model callable; ADR0013",
    ),
    (
        "Session.revoke_agent_approvals",
        "#44 stopped-run cleanup isolated from newer identical requests; ADR0013",
    ),
    (
        "Session.prepare_native_host_request_controlled",
        "#44 run-bound schema/policy preparation without native effect; ADR0013",
    ),
    (
        "Session.prepare_native_effect",
        "#44 host-only opaque issuance proof, no model/JSON authority; ADR0013",
    ),
    (
        "Session.validate_native_effect",
        "#44 final actual native mutation guard for issued incarnation/revision; ADR0013",
    ),
    (
        "Session.prepare_invocation_for_document",
        "immutable native target binding for prepared invocation; same operations, no grant",
    ),
    (
        "Session.prepare_invocation",
        "native prepared dispatcher; same policy and operation, immutable work off-lock",
    ),
    (
        "Session.finish_preview_preparation",
        "native exact-source finish of captured inspect work; no new model operation",
    ),
    (
        "Session.finish_preview_invocation",
        "native current-source/cancellation check and result transport; no authority grant",
    ),
    (
        "Session.invoke_transport",
        "host invocation transport retains native output through serialization; same operation and wire",
    ),
    (
        "Session.invoke_transport_for_document",
        "immutable native target binding plus retained output; no new model operation or grant",
    ),
    (
        "install_process_native_resources",
        "#639 host-only process startup installs shared native resource admission before engines or canvases; never model callable",
    ),
    (
        "Session.snapshot_package_write_for_document",
        "native save immutable target binding; same package I/O, not a new model operation",
    ),
    (
        "Session.invoke_for_document",
        "native immutable target binding; not a separate model tool or authority grant",
    ),
    (
        "Session.prepare_native_host_request_for_document",
        "native immutable target binding; not a separate model tool or authority grant",
    ),
    (
        "Session.set_native_host_context",
        "native immutable target binding; not a separate model tool or authority grant",
    ),
    (
        "Session.prepare_native_host_request",
        "native adapter schema/policy preparation only; not an agent tool or host consent grant",
    ),
    (
        "Session.snapshot_vector_import",
        "owned preparation split for the existing import operation; not a separate model action",
    ),
    (
        "Session.commit_vector_import",
        "final publication split for the existing import operation; same policy and undo contract",
    ),
    (
        "default_job_journal_directory",
        "where this Mac keeps job journals; the CLI's default root, the app passes its own",
    ),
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
    (
        "Session.set_change_origin",
        "the caller declares who commits (the agent runtime around its own commits, the CLI \
         always); an agent never sets it, so events cannot be attributed to someone else (#496)",
    ),
    (
        "Session.change_origin",
        "reads the origin set_change_origin declared; events carry it (document.changes.observe)",
    ),
    (
        "Session.take_native_change_events",
        "host-only actual Undo stack publication metadata accompanies unchanged public change events; no model-supplied native step (#504)",
    ),
    (
        "Session.history_is_open",
        "the FFI's debug assertion that no transaction stays open between calls",
    ),
    (
        "Session.continue_revision",
        "replacement plumbing called by load_project_json and the FFI's session replacement; \
         reopening is document.package.open",
    ),
    (
        "initialize_bundled_runtime",
        "app start-up plumbing: points PROJ/GDAL at the bundle's resources before any \
         session exists, once, from main.swift; not a user operation",
    ),
    (
        "Session.set_job_admission",
        "#325's resource coordinator installs its admission hook here; no user or agent \
         operation",
    ),
    (
        "Session.jobs",
        "the registry handle FFI job objects capture to register when they run (#497)",
    ),
    (
        "Session.pending_approvals",
        "authorization is granted by the host from the user's own act; an agent never calls \
         it (#322: the approval sheet lists the staged calls)",
    ),
    (
        "Session.set_layer_assistant_protected",
        "#508: the user's own control over what the assistant may change without asking \
         (app sidebar/inspector, carto layer --protect-from-assistant); deliberately not an \
         agent operation, so the assistant can never lift a protection",
    ),
    (
        "Session.grant_approval",
        "authorization is granted by the host from the user's own act; an agent never calls it",
    ),
    (
        "Session.revoke_approval",
        "authorization is granted by the host from the user's own act; an agent never calls \
         it (the user declining or cancelling a staged call)",
    ),
    (
        "Session.grant_scope",
        "authorization is granted by the host from the user's own act; an agent never calls \
         it (#329/#45 from the user's message, the CLI and #331 from a flag or script step)",
    ),
    (
        "Session.revoke_scopes",
        "authorization is granted by the host from the user's own act; an agent never calls it",
    ),
    (
        "Session.authorize_user_constraint_request",
        "#556 trusted host attests a fresh user event and authorizes only its exact constraint request; never a model-callable operation",
    ),
    (
        "Session.grant_host_context_scope",
        "#556 trusted runner installs its opaque context-sync scope outside model tools and transcripts",
    ),
    (
        "Session.authorize_host_context_request",
        "#556 trusted runner mints an exact context-sync lease; the scope grants no ambient invoke privilege",
    ),
    (
        "Session.revoke_host_context_scope",
        "#556 host detaches its synchronizer and invalidates context-sync leases",
    ),
    (
        "canonical_json",
        "the approval id's canonical form (#322 policy), a helper of approval binding, not \
         a user operation",
    ),
    (
        "rule_for",
        "the policy's classification of a row (#322); capability.policy.check reports it",
    ),
    (
        "targets_of",
        "the targets an approval binds (#322 policy); capability.policy.check reports them",
    ),
    (
        "untrusted",
        "marks tool results, imported data and skill text as data for the model (#322, \
         consumed by #502/#46/#323); not a user operation",
    ),
    (
        "host_context_from_record",
        "the eval runner's conversion of a validated host_context turn (#553, consumed by \
         #331); the operation it feeds is Session.set_host_context",
    ),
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

/// The crate's sources by path relative to `src/` (`lib.rs`,
/// `terrain/catalog.rs`), without tests and this module.
type Sources = BTreeMap<String, String>;

fn crate_sources() -> Sources {
    let src = crate_dir().join("src");
    rust_files(&src)
        .into_iter()
        .map(|path| {
            let relative = path
                .strip_prefix(&src)
                .expect("under src")
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&path).expect("a source file");
            (relative, text)
        })
        .collect()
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

/// The source file of module `name` declared in `file`, if it is one of
/// `sources` (an external crate's module, or this `capabilities` module,
/// is not).
fn module_file(sources: &Sources, file: &str, name: &str) -> Option<String> {
    let dir = if file == "lib.rs" || file.ends_with("/mod.rs") {
        file.rsplit_once('/')
            .map_or(String::new(), |(d, _)| format!("{d}/"))
    } else {
        format!("{}/", file.trim_end_matches(".rs"))
    };
    [format!("{dir}{name}.rs"), format!("{dir}{name}/mod.rs")]
        .into_iter()
        .find(|candidate| sources.contains_key(candidate))
}

/// What a column-0 `pub use module::…;` re-exports.
enum Reexport {
    /// `pub use module::*;`
    Glob,
    /// `pub use module::{a, b as c};`: the exported names.
    Items(Vec<String>),
}

/// The column-0 `pub use` statements of `text`, by first path segment.
fn pub_uses(text: &str) -> Vec<(String, Reexport)> {
    let mut out = Vec::new();
    for (i, _) in text.match_indices("pub use ") {
        if i > 0 && !text[..i].ends_with('\n') {
            continue;
        }
        let statement = text[i + "pub use ".len()..]
            .split(';')
            .next()
            .unwrap_or_default();
        let Some((module, rest)) = statement.split_once("::") else {
            continue;
        };
        let rest = rest.trim();
        let reexport = if rest == "*" {
            Reexport::Glob
        } else {
            let items = rest.trim_start_matches('{').trim_end_matches('}');
            Reexport::Items(
                items
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty() && !item.contains("::"))
                    .map(|item| item.rsplit(" as ").next().unwrap_or(item).to_string())
                    .collect(),
            )
        };
        out.push((module.trim().to_string(), reexport));
    }
    out
}

/// `Session.<method>` for every `pub fn` of an `impl Session` block in any
/// file, and the free functions reachable from outside the crate: column-0
/// `pub fn`s of the crate root and of every module public through `pub mod`
/// or a glob `pub use`, plus functions a `pub use module::{…}` re-exports
/// from a private module. As the manifest's `bindings.session` names them.
fn session_surface_of(sources: &Sources) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for text in sources.values() {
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
    }
    let mut public = vec!["lib.rs".to_string()];
    let mut seen: BTreeSet<String> = public.iter().cloned().collect();
    while let Some(file) = public.pop() {
        let Some(text) = sources.get(&file) else {
            continue;
        };
        let mut reach = |module: &str, public: &mut Vec<String>| {
            if let Some(path) = module_file(sources, &file, module)
                && seen.insert(path.clone())
            {
                public.push(path);
            }
        };
        for line in text.lines() {
            if let Some(name) = pub_fn_name(line, "") {
                out.insert(name.to_string());
            }
            if let Some(module) = line
                .strip_prefix("pub mod ")
                .and_then(|rest| rest.strip_suffix(';'))
            {
                reach(module.trim(), &mut public);
            }
        }
        for (module, reexport) in pub_uses(text) {
            match reexport {
                Reexport::Glob => reach(&module, &mut public),
                Reexport::Items(items) => {
                    if module_file(sources, &file, &module).is_some() {
                        out.extend(items.into_iter().filter(|item| {
                            item.starts_with(|c: char| c.is_ascii_lowercase())
                                && super::is_ident(item)
                        }));
                    }
                }
            }
        }
    }
    out
}

fn session_surface() -> BTreeSet<String> {
    session_surface_of(&crate_sources())
}

#[test]
fn session_surface_follows_visibility() {
    let sources: Sources = [
        (
            "lib.rs",
            "pub mod public;\nmod private;\nmod hidden;\npub use private::{exported, Type, renamed as alias};\n\
             pub use carto_core::style;\n\npub fn root() {}\npub(crate) fn crate_only() {}\n\
             impl Session {\n    pub fn method(&self) {}\n    pub(crate) fn internal(&self) {}\n    \
             fn private(&self) {}\n}\nimpl Other {\n    pub fn other(&self) {}\n}\n",
        ),
        (
            "public.rs",
            "mod nested;\npub use nested::*;\npub fn in_public() {}\n    pub fn indented() {}\n",
        ),
        ("public/nested.rs", "pub fn globbed() {}\n"),
        (
            "private.rs",
            "pub fn exported() {}\npub fn renamed() {}\npub fn not_exported() {}\n",
        ),
        (
            "hidden.rs",
            "impl crate::Session {\n    pub fn elsewhere(&self) {}\n}\npub fn invisible() {}\n",
        ),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_string(), text.to_string()))
    .collect();
    let surface: Vec<String> = session_surface_of(&sources).into_iter().collect();
    assert_eq!(
        surface,
        [
            "Session.elsewhere",
            "Session.method",
            "alias",
            "exported",
            "globbed",
            "in_public",
            "root",
        ]
    );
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

/// The row rules reject what ADR 0012 forbids: a verb outside the contract
/// vocabulary, an action that claims to only read, and an undo step outside
/// the history classes.
#[test]
fn row_rules_reject_contract_violations() {
    let good = *find("layer.opacity.set").expect("layer.opacity.set");
    let problems_of = |row: Capability| {
        let mut problems = Vec::new();
        row_problems(&row, &mut problems);
        problems
    };
    assert!(problems_of(good).is_empty(), "{:?}", problems_of(good));
    let delete = Capability {
        id: "layer.opacity.delete",
        ..good
    };
    assert!(problems_of(delete)[0].contains("does not start with a verb"));
    let trailing = Capability {
        id: "layer.opacity.opacity_set",
        ..good
    };
    assert!(problems_of(trailing)[0].contains("does not start with a verb"));
    let reads = Capability {
        effect: Effect::Inspect,
        undoable: false,
        ..good
    };
    assert!(problems_of(reads)[0].contains("action row with effect Inspect"));
    let undo_setting = Capability {
        effect: Effect::SettingsChange,
        ..good
    };
    assert!(problems_of(undo_setting)[0].contains("undoable with effect"));
    let replace_session = Capability {
        effect: Effect::StagedDestructiveEdit,
        undoable: false,
        ..good
    };
    assert!(problems_of(replace_session).is_empty());
    let invoke = *find("capability.registry.run").expect("capability.registry.run");
    assert_eq!(invoke.effect, Effect::Inspect);
    assert!(problems_of(invoke).is_empty());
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
    assert_eq!(units.len(), 16);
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
        serde_json::json!({"state": "implemented"})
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
        serde_json::json!({"state": "unavailable", "milestone": "M3.5 #317/#477"})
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

/// Host SDK tool names come from the actual Swift declarations, not stale-name
/// exemptions. read_skill is implemented locally and is not a registry action.
fn sdk_host_tool_names() -> BTreeSet<String> {
    let sources = [
        "app/Packages/CartoAgent/Sources/CartoAgent/Tools/ControlTools.swift",
        "app/Packages/CartoAgent/Sources/CartoAgent/Skills/ReadSkillTool.swift",
    ];
    let mut names = BTreeSet::new();
    for path in sources {
        let text = std::fs::read_to_string(repo_dir().join(path)).expect("actual SDK source");
        if path.ends_with("ReadSkillTool.swift") {
            assert!(text.contains("public struct ReadSkillTool: Tool"));
            assert!(text.contains("public let name = SkillToolName.read"));
        }
        for line in text
            .lines()
            .filter(|line| line.trim_start().starts_with("public static let "))
        {
            if let Some((_, value)) = line.split_once(" = ")
                && let Some(value) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'))
            {
                names.insert(value.to_owned());
            }
        }
    }
    assert!(
        names.contains("read_skill"),
        "the actual runtime declaration must exist"
    );
    names
}

fn declared_skill_ids(text: &str) -> Result<Vec<String>, serde_json::Error> {
    let mut ids = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("tools:"))
    {
        ids.extend(serde_json::from_str::<Vec<String>>(line.trim())?);
    }
    Ok(ids)
}

/// Backticked snake_case words with at least one underscore in `text`:
/// what a skill writes when it names a tool (`set_projection`).
fn cited_tool_names(text: &str) -> BTreeSet<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter(|w| {
            w.contains('_')
                && w.starts_with(|c: char| c.is_ascii_lowercase())
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn skill_metadata_parser_retains_unknown_ids_for_validation() {
    assert_eq!(
        declared_skill_ids("tools: [\"not.a.real.operation\"]").unwrap(),
        ["not.a.real.operation"]
    );
    assert!(declared_skill_ids("tools: [not-json]").is_err());
}

#[test]
fn cited_tool_names_finds_backticked_snake_case_only() {
    let found =
        cited_tool_names("Call `set_projection`, then `EPSG:8857` or `x` or `layer_tree_list`.");
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        ["layer_tree_list", "set_projection"]
    );
}

/// Every tool a skill or eval task names is a manifest row's tool name (its
/// id with `.` → `_`, as #502 builds tools) or a genuine implemented host SDK tool.
#[test]
fn skill_and_eval_tool_references_resolve() {
    let tools: BTreeSet<String> = manifest().iter().map(|r| r.id.replace('.', "_")).collect();
    let host_tools = sdk_host_tool_names();
    let mut files = Vec::new();
    for dir in ["skills", "evals", "evals/tasks"] {
        let Ok(entries) = std::fs::read_dir(repo_dir().join(dir)) else {
            continue;
        };
        for e in entries {
            let path = e.expect("a directory entry").path();
            if matches!(
                path.extension().and_then(|x| x.to_str()),
                Some("md" | "yaml" | "yml")
            ) {
                files.push(path);
            }
        }
    }
    files.sort();
    assert!(!files.is_empty(), "no skills or eval tasks found");
    let mut session = crate::Session::new("Skill tool availability");
    let control = session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap();
    session.active_agent_control = Some(control);
    let mut unresolved = Vec::new();
    for path in &files {
        let text = std::fs::read_to_string(path).unwrap();
        for id in declared_skill_ids(&text).expect("JSON tools front matter") {
            let row = find(&id).unwrap_or_else(|| {
                panic!("{} declares unknown skill operation {id}", path.display())
            });
            assert!(
                row.availability == Availability::Implemented
                    && session.guard_agent_dispatch(row).is_ok(),
                "{} declares an operation unavailable to the agent: {id}",
                path.display()
            );
        }
        for name in cited_tool_names(&text) {
            if tools.contains(&name) {
                continue;
            }
            if !host_tools.contains(&name) {
                unresolved.push(format!("{}: `{name}`", path.display()));
            }
        }
    }
    assert!(
        unresolved.is_empty(),
        "tool names that are no manifest row: {unresolved:?}"
    );
}

/// Pending rows are reported apart from host-only and unavailable ones, by
/// the issue that owes the adapter, and only open adapter-owning issues owe
/// them (closed #324 handed the history rows to #404).
#[test]
fn pending_rows_are_reported_by_owner() {
    const ADAPTER_OWNERS: &[&str] = &[
        "#41", "#42", "#43", "#323", "#326", "#327", "#328", "#404", "#496", "#497", "#502",
        "#505", "#506", "#629", "#1552",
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
                "{}: pending on {owner}, not an adapter-owning issue",
                row.id
            );
        }
    }
}

/// Edit rows whose state an inspect row of another object reports, as
/// (edit, inspection). Every other available edit needs an inspect row of
/// its own `domain.object`.
const INSPECTED_BY: &[(&str, &str)] = &[
    ("art.align.apply", "art.tree.list"),
    // A boolean's or compound's result is a path (#873).
    ("art.boolean.apply", "art.path.get"),
    // A group's clip is its record's `node.kind.clip` (#879).
    ("art.clip.add", "art.node.get"),
    ("art.clip.remove", "art.node.get"),
    // A group's mask is its record's `node.kind.mask` (#882).
    ("art.mask.add", "art.node.get"),
    ("art.mask.remove", "art.node.get"),
    ("art.mask.set", "art.node.get"),
    ("art.compound.group", "art.path.get"),
    ("art.compound.ungroup", "art.tree.list"),
    ("art.frame_locator.add", "art.tree.list"),
    ("art.lock.set", "art.node.get"),
    ("art.order.set", "art.tree.list"),
    // A node edit's result is the path's nodes (#861).
    ("art.path_node.add", "art.path.get"),
    ("art.path_node.move", "art.path.get"),
    ("art.path_node.remove", "art.path.get"),
    ("art.path_node.set_mode", "art.path.get"),
    ("art.fire_finder.add", "art.tree.list"),
    ("art.rect.add", "art.tree.list"),
    // A shape stores parameters until expansion replaces them with path nodes.
    ("art.shape.add", "art.node.get"),
    ("art.shape.expand", "art.path.get"),
    ("art.subpath.apply", "art.path.get"),
    ("art.subpath.close", "art.path.get"),
    ("art.subpath.open", "art.path.get"),
    ("art.text_outline.add", "art.tree.list"),
    ("art.transform.apply", "art.node.get"),
    ("catalog.refresh.apply", "catalog.source.describe"),
    ("data.join.apply", "data.layer.describe"),
    ("data.raster.import", "layer.tree.list"),
    ("data.raster_url.import", "layer.tree.list"),
    ("data.vector.import", "layer.tree.list"),
    ("label.layer_overrides.remove", "label.override.list"),
    ("layer.lock.set", "layer.tree.list"),
    ("layer.name.set", "layer.tree.list"),
    ("layer.opacity.set", "layer.tree.list"),
    ("layer.scale_range.set", "layer.tree.list"),
    ("layer.visibility.set", "layer.tree.list"),
    ("page.guide.set", "page.tree.list"),
    ("page.setup.set", "page.tree.list"),
    ("terrain.baseline.revert", "terrain.pipeline.get"),
    ("terrain.classes.run", "layer.tree.list"),
    ("terrain.contours.run", "layer.tree.list"),
    ("terrain.editor.preview", "terrain.pipeline.get"),
    ("terrain.lake_flattening.add", "terrain.node.list"),
    ("terrain.layer_url.import", "layer.tree.list"),
    ("terrain.offline.run", "catalog.offline.describe"),
    ("terrain.output.set", "terrain.pipeline.get"),
    ("terrain.scale.set", "terrain.layer.get"),
    ("terrain.surface.run", "terrain.surface_recipe.get"),
    ("terrain.source_link.set", "terrain.layer.get"),
    ("terrain.tint.add", "terrain.node.list"),
    ("terrain.tone.add", "terrain.node.list"),
    ("tile.mvt.add", "layer.tree.list"),
    ("tile.xyz.add", "layer.tree.list"),
];

/// Every state the user can edit can also be inspected: each available
/// undoable row needs an available inspect row of its own `domain.object`,
/// or one named in [`INSPECTED_BY`]. Without it the agent would be blind to
/// the state it changes. (A heuristic: it checks that an inspection exists,
/// not that its result carries every edited field.)
#[test]
fn edited_state_has_inspection_rows() {
    let available =
        |row: &Capability| !matches!(row.availability, Availability::Unavailable { .. });
    let object = |id: &'static str| id.rsplit_once('.').map_or(id, |(object, _)| object);
    let inspected: BTreeSet<&str> = manifest()
        .iter()
        .filter(|row| row.kind == Kind::Inspect && available(row))
        .map(|row| object(row.id))
        .collect();
    let mut blind = Vec::new();
    for row in manifest() {
        if !(available(row) && row.undoable) {
            continue;
        }
        let by = INSPECTED_BY.iter().find(|(edit, _)| *edit == row.id);
        let ok = match by {
            Some((_, inspection)) => find(inspection)
                .is_some_and(|other| other.kind == Kind::Inspect && available(other)),
            None => inspected.contains(object(row.id)),
        };
        if !ok {
            blind.push(row.id);
        }
    }
    assert!(
        blind.is_empty(),
        "edits without an inspection of their state (add an inspect row of the same \
         domain.object, or an INSPECTED_BY entry): {blind:?}"
    );
    for (edit, _) in INSPECTED_BY {
        assert!(
            find(edit).is_some(),
            "INSPECTED_BY names a missing row {edit}"
        );
    }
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

/// What app/Sources and the CartoAgent package's sources declare: type names, `Type.function` members (a
/// function belongs to the innermost type or extension it is nested in),
/// the `#selector(Type.member` targets, the file names and, per file, the
/// file's top-level types.
struct AppSurface {
    types: BTreeSet<String>,
    members: BTreeSet<String>,
    selectors: BTreeSet<String>,
    files: BTreeSet<String>,
    top_types: BTreeMap<String, Vec<String>>,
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

/// The declarations of one Swift file.
#[derive(Debug, Default, PartialEq)]
struct SwiftDeclarations {
    /// Every type a `class`, `struct`, `enum`, `protocol` or `extension`
    /// names.
    types: Vec<String>,
    /// `Type.function` for each `func` nested in a type or extension.
    members: Vec<String>,
    /// Types (not extensions) declared outside any braces.
    top_types: Vec<String>,
}

/// Scans `text` line by line, tracking braces outside string literals and
/// `//` comments, so that each `func` is attributed to the innermost type
/// or extension around it.
fn swift_declarations(text: &str) -> SwiftDeclarations {
    const TYPE_KEYWORDS: &[&str] = &[
        "class ",
        "struct ",
        "enum ",
        "protocol ",
        "extension ",
        "actor ",
    ];
    let mut out = SwiftDeclarations::default();
    // (type name, brace depth inside its body)
    let mut stack: Vec<(String, usize)> = Vec::new();
    let mut depth = 0usize;
    let mut pending: Option<String> = None;
    let mut in_string = false;
    for line in text.lines() {
        // The code part of the line, outside strings and comments.
        let mut code = String::new();
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if in_string {
                if c == '\\' {
                    chars.next();
                } else if c == '"' {
                    in_string = false;
                }
                code.push(' ');
                continue;
            }
            if c == '/' && chars.peek() == Some(&'/') {
                break;
            }
            if c == '"' {
                in_string = true;
            }
            code.push(c);
        }
        for keyword in TYPE_KEYWORDS {
            for name in words_after(&code, keyword) {
                if ["func", "var", "let", "func_"].contains(&name) {
                    continue;
                }
                out.types.push(name.to_string());
                if depth == 0 && *keyword != "extension " {
                    out.top_types.push(name.to_string());
                }
                pending = Some(name.to_string());
            }
        }
        for name in words_after(&code, "func ") {
            if let Some((owner, _)) = stack.last() {
                out.members.push(format!("{owner}.{name}"));
            }
        }
        for c in code.chars() {
            match c {
                '{' => {
                    depth += 1;
                    if let Some(name) = pending.take() {
                        stack.push((name, depth));
                    }
                }
                '}' => {
                    if stack.last().is_some_and(|(_, d)| *d == depth) {
                        stack.pop();
                    }
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
        }
    }
    out
}

#[test]
fn swift_functions_belong_to_their_innermost_type() {
    let text = r#"
// class Commented { func ghost() {} }
final class Outer: NSObject {
    let s = "{ not a brace"
    @IBAction func first(_ sender: Any?) { if true { } }
    struct Inner {
        func nested() {}
    }
    class func second() {}
}
private extension Outer {
    func third() {}
}
enum Loose { case a }
@MainActor public actor Act {
    func run() {}
}
func topLevel() {}
"#;
    let d = swift_declarations(text);
    assert_eq!(d.types, ["Outer", "Inner", "Outer", "Loose", "Act"]);
    assert_eq!(d.top_types, ["Outer", "Loose", "Act"]);
    assert_eq!(
        d.members,
        [
            "Outer.first",
            "Inner.nested",
            "Outer.second",
            "Outer.third",
            "Act.run"
        ]
    );
}

fn app_surface() -> AppSurface {
    let mut surface = AppSurface {
        types: BTreeSet::new(),
        members: BTreeSet::new(),
        selectors: BTreeSet::new(),
        files: BTreeSet::new(),
        top_types: BTreeMap::new(),
    };
    // The package's types (CartoAgent.ModelManagement) are keyed "CartoAgent/...".
    for (root, prefix) in [
        ("app/Sources", ""),
        ("app/Packages/CartoAgent/Sources", "CartoAgent/"),
    ] {
        surface_of(&repo_dir().join(root), prefix, &mut surface);
    }
    surface
}

fn surface_of(sources: &Path, prefix: &str, surface: &mut AppSurface) {
    let mut stack = vec![sources.to_path_buf()];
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
            let declarations = swift_declarations(&text);
            surface.types.extend(declarations.types);
            surface.members.extend(declarations.members);
            let relative = path
                .strip_prefix(sources)
                .expect("under the sources root")
                .to_string_lossy()
                .replace('\\', "/");
            surface
                .top_types
                .insert(format!("{prefix}{relative}"), declarations.top_types);
            surface.selectors.extend(menu_selectors(&text));
        }
    }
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
        // Scope selection belongs to the human host (#691), deliberately
        // outside the model's manifest: a model must never widen its own tools
        // by opening Settings or restoring a saved preference.
        .filter(|s| s != "AppDelegate.showSettings")
        .filter(|s| !cited.contains(s.as_str()))
        // Welcome chooses a new human-owned document; it is not a model action.
        .filter(|s| s != "AppDelegate.showWelcome")
        // #1224: local informational windows have no document operation.
        .filter(|s| {
            !matches!(
                s.as_str(),
                "AppDelegate.showStudioAbout" | "AppDelegate.showStudioHelp"
            )
        })
        // #1226: picking the human pointer tool neither changes geometry
        // nor invokes an agent action. Edits keep their own capability rows.
        .filter(|s| s != "MapWindowController.choosePan")
        .filter(|s| s != "MapWindowController.chooseAnchors")
        // #726: these exact human-owned shell actions only select or hide a
        // retained inspector under its pending-draft guards. Presentation does
        // not grant model authority or invoke an engine capability.
        .filter(|s| {
            ![
                // #1227: present job state only. Stop keeps its own routing.
                "MapWindowController.showActivity",
                "MapWindowController.showAssistant",
                "MapWindowController.showData",
                "MapWindowController.showHistory",
                "MapWindowController.showStyle",
                "MapWindowController.toggleInspector",
            ]
            .contains(&s.as_str())
        })
        // #507: human-only focus, comparison, Apply and Stop shortcuts. None
        // grants a model operation or relaxes policy. Apply only forwards to
        // AgentProposalModel.apply, which the HostOnly proposal row already
        // cites as its native binding.
        .filter(|s| {
            ![
                "MapWindowController.askAssistant",
                "MapWindowController.applyAssistantProposal",
                "MapWindowController.toggleAssistantComparison",
                "MapWindowController.stopAssistant",
            ]
            .contains(&s.as_str())
        })
        // #52: switching to the Catalog workspace is a human-owned
        // presentation switch; it invokes no engine capability (the catalog
        // rows cite their own native views).
        .filter(|s| s != "MapWindowController.toggleCatalog")
        // #760 changes workspace without computing or publishing a recipe.
        .filter(|s| s != "MapWindowController.toggleProcessing")
        // #841: likewise the Layout workspace switch; its page edits are the
        // page.* rows, which cite the Layout views.
        .filter(|s| s != "MapWindowController.toggleLayout")
        .collect();
    assert!(
        missing.is_empty(),
        "menu actions without a capability row (cite them in a row's bindings.native): {missing:?}"
    );
}

/// Sheet and inspector files whose types no row cites, with the reason.
const UNCITED_VIEWS: &[(&str, &str)] = &[
    (
        "Inspectors/LabelOptions.swift",
        "Foundation-only helpers of LabelLayerEditor (font weights, placement lengths); \
         its operations are LabelLayerEditor's rows",
    ),
    (
        "Inspectors/RasterOptions.swift",
        "Foundation-only arithmetic of RasterInspectorView (gamma scale, levels, bands); \
         its operations are RasterInspectorView's rows",
    ),
];

/// Every sheet (`Document/*Sheet.swift`) and inspector (`Inspectors/`) is
/// reached by a row: one of the file's top-level types is cited as a native
/// binding (`ExportSheet`, `StyleEditor.apply`), or the file is in
/// [`UNCITED_VIEWS`] with a reason. A new sheet or inspector control fails
/// here until its operations have rows.
#[test]
fn sheets_and_inspectors_have_rows() {
    let app = app_surface();
    let cited_types: BTreeSet<&str> = cited(|b| b.native)
        .into_iter()
        .map(|s| s.split_once('.').map_or(s, |(ty, _)| ty))
        .collect();
    let mut missing = Vec::new();
    for (file, types) in &app.top_types {
        let is_view = (file.starts_with("Document/") && file.ends_with("Sheet.swift"))
            || file.starts_with("Inspectors/");
        if !is_view || UNCITED_VIEWS.iter().any(|(f, _)| f == file) {
            continue;
        }
        if !types.iter().any(|ty| cited_types.contains(ty.as_str())) {
            missing.push(format!("{file} ({})", types.join(", ")));
        }
    }
    assert!(
        missing.is_empty(),
        "sheets and inspectors no row cites (cite a type in a row's bindings.native, \
         or add the file to UNCITED_VIEWS with a reason): {missing:?}"
    );
    for (file, _) in UNCITED_VIEWS {
        assert!(
            app.top_types.contains_key(*file),
            "UNCITED_VIEWS names a missing {file}"
        );
    }
}

/// Each cited `Type.member` is a menu selector or a function declared in
/// that type (or an extension of it); each cited `Type` is declared; each
/// cited file exists.
#[test]
fn native_bindings_resolve() {
    let app = app_surface();
    let unknown: Vec<&str> = cited(|b| b.native)
        .into_iter()
        .filter(|s| {
            if s.ends_with(".swift") {
                return !app.files.contains(*s);
            }
            if s.contains('.') {
                !app.selectors.contains(*s) && !app.members.contains(*s)
            } else {
                !app.types.contains(*s)
            }
        })
        .collect();
    assert!(
        unknown.is_empty(),
        "capability rows cite app types or members that do not exist: {unknown:?}"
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

/// Problems `row_problems` reports for one row.
fn problems_of(row: &Capability) -> Vec<String> {
    let mut problems = Vec::new();
    row_problems(row, &mut problems);
    problems
}

#[test]
fn protection_rows_carry_user_consent() {
    for id in crate::policy::PROTECTION_ROWS {
        let row = find(id).unwrap_or_else(|| panic!("{id} is not a row"));
        assert!(
            row.prerequisites.contains(&Prerequisite::UserConsent),
            "{id} lacks user_consent: {:?}",
            row.prerequisites
        );
        assert!(problems_of(row).is_empty(), "{:?}", problems_of(row));
    }
    let without = Capability {
        prerequisites: &[Prerequisite::OpenDocument],
        ..*find("layer.lock.set").unwrap()
    };
    let problems = problems_of(&without);
    assert!(
        problems.iter().any(|p| p.contains("user_consent")),
        "{problems:?}"
    );
}

#[test]
fn reserved_rows_are_the_only_binding_less_pending_rows() {
    let lost = Capability {
        bindings: Bindings::NONE,
        availability: Availability::PendingAdapter { owner: "#326" },
        owner: "#326",
        ..*find("layer.opacity.set").unwrap()
    };
    let problems = problems_of(&lost);
    assert!(
        problems.iter().any(|p| p.contains("RESERVED")),
        "{problems:?}"
    );
    for row in manifest() {
        if matches!(row.availability, Availability::PendingAdapter { .. })
            && row.bindings == Bindings::NONE
        {
            assert!(RESERVED.contains(&row.id), "{} is not reserved", row.id);
        }
    }
    for id in RESERVED {
        let row = find(id).unwrap_or_else(|| panic!("reserved {id} is not a row"));
        assert!(
            matches!(row.availability, Availability::PendingAdapter { .. }),
            "{id} is reserved but not pending"
        );
        assert_eq!(row.bindings, Bindings::NONE, "{id} is reserved but bound");
    }
}

#[test]
fn raster_export_bits_is_an_integer() {
    let row = find("export.raster.run").unwrap();
    let with = |bits: serde_json::Value| serde_json::json!({"path": "/tmp/x.tif", "format": "tiff", "bits": bits});
    assert!(registry::validate_arguments(row, &with(serde_json::json!(16))).is_ok());
    let mut args = registry::validate_arguments(row, &with(serde_json::json!(16.0)))
        .expect("an integral float is an integer");
    assert_eq!(args.opt::<u8>("bits").unwrap(), Some(16));
    let problems = registry::validate_arguments(row, &with(serde_json::json!("16")))
        .expect_err("a string is not an integer");
    assert!(
        problems
            .iter()
            .any(|p| p.path == "/bits" && p.code == "type"),
        "{problems:?}"
    );
}

// #636: immutable compiled metadata is shared; document/test-owned JSON is not.
#[test]
fn manifest_metadata_cache_preserves_exact_json_and_owned_value_isolation() {
    let expected = serde_json::to_value(document()).unwrap();
    assert_eq!(to_json(), expected);
    assert_eq!(to_json_text(), expected.to_string());
    let mut owned = to_json();
    owned["operations"][0]["summary"] = serde_json::json!("changed by one reader");
    owned["units"] = serde_json::Value::Null;
    assert_eq!(to_json(), expected);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(to_json_text()).unwrap(),
        expected
    );
}

#[test]
fn manifest_metadata_cache_initializes_once_for_concurrent_cold_and_warm_readers() {
    use std::sync::{Arc, Barrier};
    let cache = Arc::new(ManifestCache::new());
    assert!(cache.value.get().is_none() && cache.text.get().is_none());
    let barrier = Arc::new(Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let cache = cache.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                (
                    cache.text().as_ptr() as usize,
                    cache.value() as *const serde_json::Value as usize,
                )
            })
        })
        .collect();
    let identities: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert!(identities.iter().all(|identity| *identity == identities[0]));
    assert!(cache.value.get().is_some() && cache.text.get().is_some());
    let started = std::time::Instant::now();
    for _ in 0..10_000 {
        assert_eq!(cache.text().as_ptr() as usize, identities[0].0);
        assert_eq!(
            cache.value() as *const serde_json::Value as usize,
            identities[0].1
        );
    }
    eprintln!(
        "manifest metadata: 10,000 warm reads reuse one JSON/text allocation in {:?}",
        started.elapsed()
    );
    assert_eq!(cache.value(), &serde_json::to_value(document()).unwrap());
}

/// A CLI binding is lower-case words, a word may start with a digit (#354).
#[test]
fn cli_path_words() {
    assert!(is_cli_path("catalog 3dep query"));
    assert!(!is_cli_path("catalog 3Dep"));
    assert!(!is_cli_path("catalog -x"));
    assert!(!is_cli_path(""));
}
