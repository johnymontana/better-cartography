# #331 production headless runner and CLI bridge

The standalone `CartoAgentRunner` Xcode tool adapts the production Swift
`AgentRunner`; there is no second inference loop. This work ports the unique
headless drafts onto accepted main `5169e978`. The original source remains at
`backup/331-headless-draft-20261015-72b3e1be`. Accepted Runner, Host,
EngineJobBridge, scope, native history and engine commit-control implementations
are retained.

## Runtime and authority

`make agent-runner` builds `app/build/Build/Products/Debug/carto-agent-runner`.
Its only arguments are `--configuration /absolute/config.json`. Trusted bootstrap
configuration selects an explicit mock script or a shipped local profile with
verified installed snapshots; inference never downloads or changes the app's
selected model. The process installs its resource coordinator before creating
any engine, then passes that coordinator to the windowless adapter.

Scope defaults to `interactive-preview`; trusted configuration must explicitly
select `full`. This choice does not promote or qualify native Chat. The actual
production runner retains its immutable scope and may select an inspection-only
scope for retained constraints. Metadata records each effective selection.

Implemented document/data/style/terrain/output operations use normal controlled
engine dispatch. The headless document host uses the same opaque run bindings,
approvals, policy, revision/incarnation checks and Stop control as native Chat.
Actual host-only operations use shared native preparation and return
`needs_user_interaction` when OS interaction is required; neither a mock script,
model output nor an approval answer creates native consent/effect proofs.
Scripted manual/context turns are trusted user inputs. Context conversion uses
the shared Rust eval schema and fills identity/revision under the engine lock.

Rust `carto eval run` owns task/fixture validation, reference resolution,
preconditions and final saved-state/file/image assertions. It starts only the
explicit executable with separately supplied arguments, never a shell. The
version 1 JSONL protocol has strict message fields, bounded input/output, ordered
acknowledgments and one final receipt. Each explicit user prompt uses the same
SDK/provider, tool routing, conversation store and coordination as the app.

Stop is decoded on a dedicated stdin thread before actor/engine waits. The
thread uses bounded POSIX reads so a short start request is delivered while its
peer keeps stdin open. The initial executable smoke reproduced a deadlock in
the draft's `FileHandle.read(upToCount:)` pipe reader; the corrected open-pipe
regression prevents that failure. Timeout, crash, malformed/truncated IPC,
queue saturation or lost terminal events stay unqualified. CLI SIGINT/SIGTERM
send Stop and preserve available partial evidence before killing/reaping only
the owned process group.

Qualification refuses unresolved/unknown effects. Final capture waits for the
exact job bridge's physical settlement. The resolved user script/assertions are preserved privately even when source
YAML changes after the run. A new host-only FFI helper captures the shared
immutable package snapshot and publishes `final.bcarto` exclusively, preserving
a race-created existing target. The receipt names the identity/revision actually
written. Metadata and tool artifacts also use exclusive creation.

## Private verified-tool contract for #666

The mode 0700 run directory holds mode 0600 logs/results/metadata and
`verified-tools.jsonl`. Public diagnostics and IPC events omit prompts, generated
prose, arguments and table/results bodies. The private archive contains only
actual `AgentToolCompletion` records from terminal shared-runner summaries:

```json
{"schema_version":1,"operation_key":"op:<run-uuid>:<1-based-index>","operation_id":"layer.tree.list","arguments":{},"expected_revision":0,"outcome":{"outcome":"success","revision":0,"result":[],"summary":"Observed layers"}}
```

Repeated operation keys preserve approval/native/job resolutions; they are not
separate SDK call attempts. An actual malformed call may retain non-object
argument evidence. The final receipt fixes the filename and reports SHA-256 and
record count. The shared Rust `read_verified_tools` reader checks the exact
filename, no-follow regular-file type, version/schema/provenance, bounded newline
framing, total 32 MiB, line 16 MiB, at most 20,000 records, hash and count. Records are
data and never execute code or grant authority.

#666 owns assertion schema/matching and truthful read-only scoring against
these observations. State-only success cannot prove a query ran; this PR does
not complete #666 or create a qualification corpus. The committed smoke lives
under `evals/smoke`, separate from #48's corpus.

## Reproducibility and checks

Metadata records the exact executable/debug-library hashes, configuration hash,
profile/catalog pins, actual model/runtime identities, tool-manifest hash,
resource policy, effective scopes, engine version and actual hardware facts.
There are currently no loaded skill identities in this adapter; the empty list
is explicit rather than a claim that #46's integration shipped. A forced 16 GB
policy still reports actual physical memory and never qualifies 16 GB hardware.

Validation is recorded on this branch and its PR. Focused receipts are under
`/private/tmp/carto-331-*.log`:

- Production FFI/Swift bindings and `CartoAgentRunner` tool build pass.
- 26 focused Headless Swift tests in eight suites pass. The runtime test runs
  the actual production SDK loop, changes the CRS and saves/reopens its package;
  the same script through `NativeHostRouter`/`AgentRunner` produces identical
  project bytes and actual operation outcomes. Its provider is explicitly fake.
- 23 shared Rust eval tests, six CLI transport tests and two new FFI regressions
  pass. The latter prove typed context rejection/stale handling and exclusive
  package publication with the written identity/revision.
- Six actual executable/CLI tests pass: Stop before a delayed mutation,
  malformed input, EOF without finish, two independent child processes and
  missing-model truthfulness, and CLI SIGTERM cleanup with a private unqualified
  partial receipt. The final CLI-to-executable smoke passes.
- All 22 local-only guard regressions, the local-only scan and the five matching
  deployment targets pass.
- Formatting and strict workspace Clippy pass; the required-GPU workspace run
  passes 1,899 tests, with eight existing intentional ignores. No benchmark or
  exact-merge local-CI run is claimed here.

`evals/README.md` documents configuration, invocation, messages and artifact
semantics. CI now builds the explicit tool, runs `carto eval run` with a known
mock mutation task and executes the actual-process IPC regressions. Existing
app identity/bundle naming and native Chat configuration are unchanged.

## Installed-model diagnostic (not qualification)

One actual `carto eval run` inspection passed with the already installed pinned
Qwen3-4B-Instruct-2507 text model under an OS sandbox denying all network access.
Run `08bce9ed-d767-487d-b687-4836e6fbaba4` recorded actual SDK generation and one
verified `layer.tree.list` success, then saved/reopened the unchanged empty
package. Effective scope was Interactive Agent Preview; no pending/unknown
external effect remained. The resolved user script is retained privately.

The actual host was Apple M3 Max/Mac15,8, 64 GiB, macOS 27.0.1 build 26A434. The
model resolved to `50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b`, 4-bit/group 64,
through `mlx-swift-lm 3.32.3`. Private evidence is at
`/private/tmp/carto-331-local-0vo6vz1k/run`. SHA-256 identities:

- runner: `f5eca8726aa3c8b9d3b14a2821128585f4d96b631d7159707d693796b905ce22`
- CLI: `4d4d99aa62a68694d74084e4b5a477e8a3ea3ff6be1f81a5acd5fb0032da7549`
- tool manifest: `105aedcb0a59d4bf0090d70a3740be64d477b477a349f84086ec000bb0a05bb6`

This checks the new verified-store bootstrap, installed-provider loading,
production tool execution, offline transport and evidence archive. It is one
functional diagnostic, with no latency/memory target, corpus pass rate, vision,
16 GB, native-full-agent or model-quality qualification claim.

## Acceptance limits and hands-on steps

Exact-current-main local CI, native full-agent integration and real-model
qualification remain separate gates. A mock run is `mock-only`. An actual local
run records generation versus prerequisite-only work; `actual-model-run` means
execution evidence, not #511 qualification. No >=100-task corpus/pass rate,
vision/skills/cartographer acceptance, performance target or actual 16 GB
qualification is inferred. #509's physical 16 GB gate remains UNMET.

For a built-app handoff, run the README's deterministic CLI smoke; inspect
`result.json`, the actual final package and verified-tool archive. Run
`scripts/test-headless-runner.py` with explicit built `--carto`, `--runner` and
`--root` paths. In native Chat, compare the supported same-scope script using
existing pinned data, verify the actual CRS/layer outcome and Undo/Redo, then
save/reopen. A native-only picker must require real user interaction headlessly.
No GUI launch or app replacement is part of these hostless checks; #629/#691
retain the combined native acceptance.
