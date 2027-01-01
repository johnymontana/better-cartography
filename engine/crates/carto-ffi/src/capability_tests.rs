//! Every UniFFI export has a row in the capability manifest (#321, ADR
//! 0012), and every FFI binding a row cites is an export. The exports are
//! read from this crate's source, so a new `#[uniffi::export]` function fails
//! here until a row in `carto-session/src/capabilities/` cites it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use carto_session::capabilities;

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.expect("a directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs")
            // This file's parser test holds sample exports in a string.
            && !path.ends_with("capability_tests.rs")
        {
            out.push(path);
        }
    }
}

fn identifier(s: &str) -> &str {
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(s.len());
    &s[..end]
}

/// `pub fn NAME` (or `pub unsafe fn NAME`) at the start of `line`.
fn pub_fn(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let rest = rest
        .strip_prefix("pub fn ")
        .or_else(|| rest.strip_prefix("pub unsafe fn "))?;
    Some(identifier(rest))
}

/// The exported functions of one file: after each `#[uniffi::export…]`
/// line, the next item that is not an attribute or comment is a free
/// `pub fn NAME` (exported as `NAME`), an `impl TYPE {` block (each `pub fn`
/// inside it, except `#[uniffi::constructor]`s, exported as `TYPE.NAME`) or
/// a `pub trait` (a foreign callback interface, which Swift implements and
/// the engine calls, so it is no operation).
fn exports_of(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].trim_start().starts_with("#[uniffi::export") {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < lines.len() {
            let t = lines[j].trim_start();
            if t.is_empty() || t.starts_with("#[") || t.starts_with("//") {
                j += 1;
            } else {
                break;
            }
        }
        let Some(item) = lines.get(j) else { break };
        if let Some(name) = pub_fn(item) {
            out.push(name.to_string());
            i = j + 1;
        } else if let Some(rest) = item.strip_prefix("impl ") {
            let ty = identifier(rest);
            let mut constructor = false;
            let mut k = j + 1;
            while k < lines.len() && !lines[k].starts_with('}') {
                let t = lines[k].trim_start();
                if t.starts_with("#[uniffi::constructor") {
                    constructor = true;
                } else if lines[k].starts_with("    pub ")
                    && let Some(name) = pub_fn(lines[k])
                {
                    if !constructor {
                        out.push(format!("{ty}.{name}"));
                    }
                    constructor = false;
                }
                k += 1;
            }
            i = k;
        } else {
            // `pub trait …`: a callback interface.
            i = j + 1;
        }
    }
    out
}

fn ffi_exports() -> BTreeSet<String> {
    let mut files = Vec::new();
    rust_files(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut out = BTreeSet::new();
    for path in files {
        let text = std::fs::read_to_string(&path).expect("a source file");
        out.extend(exports_of(&text));
    }
    out
}

/// Exports that are app plumbing rather than a user operation, with the
/// reason; every other export needs a row.
const EXCLUDED: &[(&str, &str)] = &[
    (
        "Engine.install_world_cover_smoke",
        "#1145 Mac smoke host only. Pin the WorldCover loopback port without starting Add or exposing a model operation.",
    ),
    (
        "Engine.install_swiss_smoke",
        "#1165 Mac smoke host only. Pin the loopback port for synthetic Swiss terrain without starting discovery or Add.",
    ),
    (
        "Engine.install_refresh_smoke_places",
        "#1153 Mac smoke host only. Install a pinned loopback Places revision for refresh without starting a job or exposing a model operation.",
    ),
    (
        "Engine.install_boundary_smoke",
        "#343 Mac smoke host only. Install a pinned loopback boundary fixture without starting a job or granting the model access.",
    ),
    (
        "Engine.install_firms_smoke",
        "#1164 Mac smoke host only. Install an isolated profile for the offline FIRMS recording. No model operation or live transport.",
    ),
    (
        "Engine.install_hydro_smoke_river",
        "#345 Mac smoke host only. Install a single pinned loopback river fixture without starting a job or exposing a model operation.",
    ),
    (
        "Engine.set_catalog_overture_fixture_port",
        "#1149 Mac smoke setup only. Point the QA engine at a loopback fixture without running Add or granting the model any endpoint selection.",
    ),
    (
        "Engine.save_new_package_snapshot",
        "#331 host-only exclusive final eval artifact through the shared immutable package writer; no model tool or policy grant",
    ),
    (
        "Engine.set_eval_host_context_record",
        "#331 host-only scripted user turn through the shared eval schema; no model tool or authority grant",
    ),
    (
        "Engine.set_native_host_context_for_lifecycle",
        "#504 native UI selection bound to captured lifecycle, no model authority; ADR0013",
    ),
    (
        "DocumentLifecycleControl.acknowledge_history_receipts",
        "#504 native inbox acknowledgement, no model authority; ADR0013",
    ),
    (
        "Engine.undo_native_step",
        "#504 host-only exact native history forwarding; no model authority; ADR0013",
    ),
    (
        "Engine.redo_native_step",
        "#504 host-only exact native history forwarding; no model authority; ADR0013",
    ),
    (
        "DocumentLifecycleControl.shares_history_with",
        "#504 host-only exact native history forwarding; no model authority; ADR0013",
    ),
    (
        "Engine.set_native_history_observer",
        "#504 native publication signal independent of model events; no model authority; ADR0013",
    ),
    (
        "DocumentLifecycleControl.take_history_receipts",
        "#504 actual native stack receipts, never serialized authority; ADR0013",
    ),
    (
        "DocumentLifecycleControl.begin_native_edit",
        "#504 native edit ordering plus epoch-bound Close admission, no model authority; ADR0013",
    ),
    (
        "NativeEditAdmission.take_prior_receipts",
        "#504 native ordering barrier, no model authority; ADR0013",
    ),
    (
        "NativeEditAdmission.finish",
        "#504 exact owned native scope cleanup, no model authority; ADR0013",
    ),
    (
        "Engine.import_prepared_raster_native",
        "#504 captured native epoch/Close forwards shared raster commit; no new model capability; ADR0013",
    ),
    (
        "Engine.add_prepared_pmtiles_native",
        "#504 captured native epoch/Close forwards shared PMTiles commit; no new model capability; ADR0013",
    ),
    (
        "Engine.attach_job_registration",
        "#579 native atomic callback attachment with captured private ownership; ADR0013",
    ),
    (
        "JobRegistrationControl.retire",
        "#579 lock-only captured registration seal; no model authority; ADR0013",
    ),
    (
        "JobRegistrationControl.clear_hooks",
        "#579 exact-owner background callback cleanup after physical quiescence; ADR0013",
    ),
    (
        "JobRegistrationControl.job_admission_snapshot",
        "#579 captured registry-only admission evidence; no model authority; ADR0013",
    ),
    (
        "JobRegistrationControl.job_retirement_snapshots",
        "#579 physical runner and provisional registration ownership; ADR0013",
    ),
    (
        "JobRegistrationControl.release_job",
        "#579 native captured-registry held job release; ADR0013",
    ),
    (
        "JobRegistrationControl.cancel_job",
        "#579 native captured-registry cancel without retargeting; ADR0013",
    ),
    (
        "DocumentLifecycleControl.document_id",
        "#504/#579 immutable captured document identity; no model authority; ADR0013",
    ),
    (
        "DocumentLifecycleControl.incarnation_id",
        "#504/#579 captured epoch identity shared with event publication; ADR0013",
    ),
    (
        "DocumentLifecycleControl.is_closed",
        "#504/#579 captured epoch close evidence; no model authority; ADR0013",
    ),
    (
        "NativeEffectProof.close_document",
        "#579 exact issued native Close token/revision gate without Engine.session; model cannot choose authority; ADR0013",
    ),
    (
        "Engine.document_lifecycle_control",
        "#579 cached native close token without engine lock; no model selectable scope; ADR0013",
    ),
    (
        "Engine.close_agent_document_resources",
        "#579 exact captured epoch cleanup off MainActor; old close cannot retarget; ADR0013",
    ),
    (
        "DocumentLifecycleControl.invalidate",
        "#579 actual captured native document-close epoch gate without Engine.session; never a model tool; ADR0013",
    ),
    (
        "NativeEffectProof.finish_native_save",
        "#579 actual NSDocument checkpoint callback reconciliation off-main, no model callable authority; ADR0013",
    ),
    (
        "AgentRunControl.cancel_job",
        "#44 host cleanup selects only this run's captured registry/job identity; no model-selected owner; ADR0013",
    ),
    (
        "Engine.authorize_agent_user_constraint_request",
        "#44/#556 exact fresh host user-event lease, run/Stop bound; never model callable; ADR0013",
    ),
    (
        "Engine.authorize_agent_host_context_request",
        "#44/#556 exact host-built context lease, opaque run scope; never model authority; ADR0013",
    ),
    (
        "AgentRunControl.document_id",
        "#44 opaque host runtime identity, never a model argument; ADR0013",
    ),
    (
        "AgentRunControl.is_stopped",
        "#44 private runtime revocation status, never a model tool; ADR0013",
    ),
    (
        "AgentRunControl.stop",
        "#44 host-only commit revocation independent of Engine.session; ADR0013",
    ),
    (
        "Engine.begin_agent_run",
        "#44 host creates a run bound to exact document incarnation; no model authority; ADR0013",
    ),
    (
        "Engine.begin_agent_run_scoped",
        "#672 host-only immutable client tool/constraint scope; never a model argument; ADR0013",
    ),
    (
        "Engine.grant_agent_approval",
        "#44 actual host decision bound to the originating run; model cannot grant approvals; ADR0013",
    ),
    (
        "Engine.invoke_agent_controlled",
        "#44 private run-bound forwarding of ordinary invoke, no new tool; ADR0013",
    ),
    (
        "Engine.invoke_agent_request_controlled",
        "#44 exact authorized replay through the same run, no new tool; ADR0013",
    ),
    (
        "Engine.prepare_package_write_for_native_effect",
        "#579 actual native writer epoch proof forwarding; no model authority; ADR0013",
    ),
    (
        "AgentRunControl.invalidate_document",
        "#579 actual native close epoch forwarding; never a model capability; ADR0013",
    ),
    (
        "Engine.prepare_native_save_effect",
        "#579 host-only exact native callback checkpoint/proof; no model authority; ADR0013",
    ),
    (
        "Engine.apply_native_document_effect",
        "#579 host-only actual issued document proof forwarding; no model-callable authority; ADR0013",
    ),
    (
        "Engine.set_native_host_context_for_effect",
        "#579 exact issued native selection proof forwarding; no model-callable authority; ADR0013",
    ),
    (
        "Engine.prepare_native_effect",
        "#44 opaque native issuance proof after actual host decision, never model callable; ADR0013",
    ),
    (
        "Engine.prepare_native_host_request_controlled",
        "#44 run-bound schema/policy preparation, no model consent or effect; ADR0013",
    ),
    (
        "Engine.revoke_agent_approval",
        "#44 exact-owner unused approval cleanup, never model callable; ADR0013",
    ),
    (
        "Engine.revoke_agent_approvals",
        "#44 stopped-run cleanup cannot revoke another run or incarnation; ADR0013",
    ),
    (
        "NativeEffectProof.claim",
        "#44 one-use native issuance point, no AppKit/I/O/model operation; ADR0013",
    ),
    (
        "Engine.last_native_resource_refusal",
        "#639 host-only canvas recovery receipt, revalidated for the newest frame; no model authority",
    ),
    (
        "default_process_resources",
        "#1540 host-only startup reads the default native cache and storage settings",
    ),
    (
        "configure_process_resources",
        "#1540 only the host may set process limits and private roots before engine startup",
    ),
    (
        "install_process_native_resources",
        "#639 host-only startup installs the shared resource coordinator before engines or canvases; not a model operation",
    ),
    (
        "Engine.job_admission_snapshot",
        "#592 host-only own-registry admission reconciliation, off the engine lock; never a model tool",
    ),
    (
        "Engine.prepare_package_write_for_document",
        "native save immutable target binding; same package I/O, not a new model operation",
    ),
    (
        "Engine.invoke_agent_for_document",
        "native immutable target binding; not a separate model tool or authority grant",
    ),
    (
        "Engine.invoke_agent_request_for_document",
        "native immutable target binding; not a separate model tool or authority grant",
    ),
    (
        "Engine.prepare_native_host_request_for_document",
        "native immutable target binding; not a separate model tool or authority grant",
    ),
    (
        "Engine.set_native_host_context",
        "native immutable target binding; not a separate model tool or authority grant",
    ),
    (
        "Engine.prepare_native_host_request",
        "native host schema/policy preparation; model dispatch still reports host-only unavailable",
    ),
    (
        "Engine.invoke_agent",
        "native runtime attribution wrapper over invoke; model arguments cannot select an origin",
    ),
    (
        "Engine.invoke_agent_request",
        "native authorized replay attribution wrapper; no new tool or authorization grant",
    ),
    (
        "initialize_bundled_runtime",
        "app start-up plumbing: points PROJ/GDAL at the bundle's resources once, from main.swift",
    ),
    (
        "Engine.set_change_origin",
        "the caller declares who commits (the agent runtime around its own commits); an agent \
         never sets it, so events cannot be attributed to someone else (#496)",
    ),
    (
        "Engine.change_origin",
        "reads the origin set_change_origin declared; events carry it (document.changes.observe)",
    ),
    (
        "Engine.pending_approvals_json",
        "authorization is granted by the host from the user's own act; an agent never calls \
         it (#322: the approval sheet lists the staged calls)",
    ),
    (
        "Engine.grant_approval",
        "authorization is granted by the host from the user's own act; an agent never calls it",
    ),
    (
        "Engine.revoke_approval",
        "authorization is granted by the host from the user's own act; an agent never calls it",
    ),
    (
        "Engine.grant_scope_json",
        "authorization is granted by the host from the user's own act; an agent never calls it",
    ),
    (
        "Engine.authorize_user_constraint_request",
        "#556 host-only authorization of a fresh durable user event's exact constraint request; never a model tool",
    ),
    (
        "Engine.grant_host_context_scope",
        "#556 trusted runner installs an opaque context-sync scope kept outside model tools and transcripts",
    ),
    (
        "Engine.authorize_host_context_request",
        "#556 host-only exact request lease for trusted context synchronization; no ambient invoke privilege",
    ),
    (
        "Engine.revoke_host_context_scope",
        "#556 host detaches its context synchronizer and invalidates its leases",
    ),
    (
        "Engine.set_job_admission",
        "app plumbing: installs the resource coordinator's admission hook (#325); policy, not a \
         user operation, like the excluded Session.set_job_admission",
    ),
    (
        "Engine.set_layer_assistant_protected",
        "#508: the user's own control over what the assistant may change without asking; \
         deliberately not an agent operation, so the assistant can never lift a protection",
    ),
    (
        "Engine.release_job",
        "app plumbing: the resource coordinator lets a job it held start (#325) when the running \
         work ends or pressure eases; an agent never releases a hold",
    ),
];

#[test]
fn ffi_exports_have_capability_rows() {
    let exports = ffi_exports();
    assert!(exports.len() > 150, "found only {} exports", exports.len());
    let cited: BTreeSet<&str> = capabilities::manifest()
        .iter()
        .flat_map(|row| row.bindings.ffi.iter().copied())
        .collect();
    for (name, reason) in EXCLUDED {
        assert!(
            exports.contains(*name),
            "excluded {name} ({reason}) is not exported"
        );
        assert!(!cited.contains(name), "{name} is both excluded and cited");
    }
    let missing: Vec<&String> = exports
        .iter()
        .filter(|e| !cited.contains(e.as_str()) && !EXCLUDED.iter().any(|(x, _)| x == e))
        .collect();
    assert!(
        missing.is_empty(),
        "FFI exports without a capability row (cite them in a row's bindings.ffi in \
         carto-session/src/capabilities/): {missing:?}"
    );
    let unknown: Vec<&&str> = cited.iter().filter(|c| !exports.contains(**c)).collect();
    assert!(
        unknown.is_empty(),
        "capability rows cite FFI exports that do not exist: {unknown:?}"
    );
}

#[test]
fn capability_export_parsing_follows_uniffi_blocks() {
    let text = "\
#[uniffi::export]
/// Doc.
pub fn free_one() {}

#[uniffi::export]
impl Thing {
    #[uniffi::constructor]
    pub fn new() -> Self {}

    /// Doc.
    pub fn method(&self) {}
    fn private(&self) {}
}

#[uniffi::export(with_foreign)]
pub trait Callback: Send + Sync {
    fn call(&self);
}
";
    assert_eq!(exports_of(text), ["free_one", "Thing.method"]);
}
