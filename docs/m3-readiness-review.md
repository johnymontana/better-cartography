# M3 Agent v1 — issue readiness review before implementation

Date: 2026-10-13. Scope: the 22 open issues in GitHub milestone 4
([M3 Agent v1](https://github.com/johnymontana/better-cartography/milestone/4)), read
against `PLAN.md` §3.7/§4.9, ADR 0004 (amended 2026-10-12), `docs/m2-status.md`'s M3
mapping, the current engine/app source on `main` (`0fd3c1f`), the macOS 27.0 SDK's
FoundationModels interface and the pinned `mlx-swift-lm` 3.32.3 checkout. No issue has
been edited; every change below is a proposal.

> **Applied 2026-10-13.** The proposals below were applied to GitHub the same day: new
> issues #496 (M3-A), #497 (M3-B), #498 (M3-E), #499 (M3-F), #500 (M3-G), #501 (M3-H);
> split-off issues #502 (#43 Swift bridge), #503 (#42 UI/offline bundle), #504 (#44 app
> undo), #505/#506 (#326 data/output), #507/#508 (#45 command bar, constraints UI),
> #509 (#325 qualification), #510/#511 (#48 critical suites, real-model runs). M3-C, M3-D,
> M3-I and M3-J were folded into #323, #41, #321 and #327. Every existing issue carries a
> dated "Amendments" section; #328 and #50 received the `docs/m2-status.md` scope text; the
> milestone description was replaced. The review text itself is unchanged below.

## 1. Verdict

The milestone is well specified at the *contract* level: each issue has Context, Depends
on, Tasks, Acceptance and Pointers, the local-only/complete-coverage/short-commit rules are
consistent across all 22 bodies, and the dependency graph is acyclic (topological order and
critical path in §6). The specifications are not yet ready for an autonomous coding agent
to pick up in sequence, for five reasons:

1. **Six architectural decisions are left to the implementer** and would be invented
   differently by each agent: where the capability registry lives and how Swift tools are
   derived from it; a document revision/change-event model (the engine has none); a shared
   job model; where selection/host context lives; the Swift module boundary for the agent
   runtime; and how proposals are staged without mutating the live project. §3 resolves each
   with a recommendation.
2. **Four engine prerequisites have no owning issue**: project revision and change events,
   a job registry, proposal staging (shadow project), and feature hit-testing. §5 proposes
   them.
3. **Stale pre-split wording.** #328, #50 and #321 still describe retouch/refresh/offline
   preparation as M3 scope; `docs/m2-status.md` already holds the owner-approved replacement
   text, but it was never applied. The milestone description still states the superseded
   "30 tasks / 80 % / 8B-class" exit.
4. **Issue size.** #326, #43, #44, #42, #45 and #48 are each several PRs of work under the
   one-issue-one-PR rule. §4 proposes splits with explicit boundaries.
5. **Human and hardware gates are mixed into agent-implementable issues** (16 GB Mac
   evidence in #325, cartographer review in #46/#47/#48, model licensing dispositions in
   #42). They should be labelled `needs-human` or split so the autonomous loop does not stall
   on them.

Nothing found contradicts the plan's architecture. The ADR 0004 direction is confirmed
feasible on the pinned toolchain (§2.2).

## 2. What the codebase gives M3 today

### 2.1 Engine and app surface the inventory (#321) must cover

| Surface | Size on `main` | Notes |
|---|---|---|
| `carto-session` `Session` public methods (`lib.rs`) | 111 | documents, layers, import, view, undo, render/export, style, table/joins/calculator, labels, presets |
| `carto-session` terrain modules | ≈83 public fns | `terrain.rs` 31, editor 15, masks 9, derived 12, assets 13, render controller 3 |
| `carto-ffi` exported functions | 210 (`#[uniffi::export]` blocks: 42) | the authoritative "what Swift can call" list |
| `carto-cli` subcommands | ≈25 top-level/nested (`new, add, tiles, describe, table, render, import, sql, style, label, asset, join, column, export, terrain …`) | the authoritative headless enumeration |
| App native-only operations | sheets and panels under `app/Sources/{Document,Inspectors,Table,Terrain,Export,Projection}` | file pickers, projection picker, label editor, attribute table, export sheet, terrain sheets; these need the "native-host adapter" rows |

Facts that shape the design:

- **No project revision exists.** `carto-core::project` has layer UUIDs but no document
  id and no revision counter; `Session` tracks only `data_revision` (database version).
  Every revision-aware issue (#43, #44, #323, #330, #47, #49) assumes one.
- **History is transaction-grouped and still documents "an agent turn is one
  transaction"** (`carto-core/src/command.rs` header, `History::transaction` joins an open
  transaction). #44 replaces this rule; the code comment and the join semantics must change
  with it.
- **Undo mirroring is per engine step**: `MapDocument.registerEngineUndo` registers one
  `NSUndoManager` entry per engine history step, with a document-model transition snapshot.
  Agent commits and compensating reverts (#44/#330) must go through the same path.
- **Locks exist** (`check_unlocked`, `check_unlocked_within`, `SessionError::Locked`) and
  cover layers and groups; there is no per-feature or per-label lock, only manual label
  overrides.
- **Selection lives only in Swift** (`DocumentState.selectedLayerIDs`, canvas label
  editor). The engine has no notion of selection, so CLI/headless runs cannot script it.
- **Jobs are ad hoc.** Exports use `prepare_* → Job::run(path, progress: FnMut → bool)`
  (synchronous, cancel by returning `false`); terrain rendering has its own controller
  (`cancel_terrain_render`, `retry_terrain_render`, `terrain_render_status`). There is no
  job id, registry or shared progress event type.
- **SQL guards already exist** in `carto-data/src/db.rs`: single-statement `SELECT`-only
  validation via `json_serialize_sql`, bound-parameter rendering, scoped write transactions,
  and `enable_external_access(false)`. #322 should reuse these by name rather than add a
  parallel validator.
- **Label diagnostics exist** (`placed_labels`, `label_anchor_from_canvas`,
  `last_render_warnings`); **feature hit-testing does not** (only `features_extent`).
- **Agent code is the M0 spike only**: `AgentSpike.swift` (DEBUG, logs to `/tmp`),
  `ListLayersTool.swift` (drops the ids and parent ids that `LayerSummary` already
  carries), `HuggingFaceBridge.swift`. There is no agent target, no eval runner (`carto eval`
  appears only in a doc comment), one eval task whose fixture and golden are missing, and
  one skill that names tools that do not exist (`set_projection`, `render_preview`,
  `suggest_crs`, `get_warnings`).
- **Offline/network-denial tooling exists** from #476 (`scripts/terrain-offline/launch.py`);
  #41/#42/#47 acceptance should reuse it rather than describe denial abstractly.

### 2.2 Toolchain verification of ADR 0004's assumptions

Checked in `MacOSX27.0.sdk` FoundationModels `arm64e-apple-macos.swiftinterface` and the
DerivedData checkout of `mlx-swift-lm` 3.32.3:

| Claim | Status |
|---|---|
| Public `LanguageModel` protocol, `LanguageModelExecutor` | present |
| `DynamicProfile`, `ToolCallingMode` | present |
| `Tool` requires `parameters: GenerationSchema`; `GenerationSchema(root: DynamicGenerationSchema, dependencies:)` | present → tools can be built **at runtime** from a data-driven manifest, no per-tool `@Generable` struct needed |
| `Transcript` is public and `Equatable`; `ImageAttachment` segments | present → canonical transcript preservation across model switches (#41) and image prompts (#47) are supported |
| Capabilities: `.vision`, `.toolCalling`, `.guidedGeneration`, `.reasoning` | present; `MLXFoundationModels` enforces `.vision` for attachments itself |
| `SystemLanguageModel` availability reasons | `deviceNotEligible`, `appleIntelligenceNotEnabled`, `modelNotReady` → the "no download" path has a user precondition (#42 first run must handle it) |
| `PrivateCloudComputeLanguageModel` | present in the SDK → #41 should add a build-time guard that it is never linked/used |
| Local vision candidates in `MLXVLM` | `qwen3VL4BInstruct4Bit/8Bit`, `qwen2_5VL3BInstruct4Bit`, `gemma3_4B_qat_4bit`, `fastvlm`, `smolvlm`, `lfm2_vl` … |
| Local text candidates in `MLXLLM` | `qwen3_4b_4bit`, `qwen3_8b_4bit`, `qwen3_5_2b_4bit`, `gemma3n`, `phi4bit` … |

Conclusion: a fully local text/tool profile plus a local multimodal profile is feasible on
the pinned packages. Model **licensing** differs (Qwen: Apache-2.0; Gemma: Gemma terms)
and needs an owner disposition before #42 ships a catalog (§5, M3-F).

## 3. Architecture decisions to make before #321/#43 start

Each is currently implicit. Recommendation first, then where to record it.

### 3.1 The registry is Rust-owned; Swift tools are derived at runtime

**Decision.** The capability manifest and dispatcher live in `carto-session`
(`capabilities` module): operation id, schema (JSON Schema generated from Rust types as
`make schemas` already does for styles), effect class, availability, preconditions, and a
single typed FFI entry `invoke(operation_id, arguments_json, expected_revision) →
Outcome`. The CLI gains `carto capability list|describe|invoke`. Swift builds each
`Tool` from the manifest with `DynamicGenerationSchema` and forwards to `invoke`.

**Why.** PLAN §4.9 and #43 require native/CLI/agent/conformance to share one registry; a
Swift-only registry cannot be exercised by `cargo test`, the CLI or #331 without the app.
Per-operation hand-written `@Generable` structs (the spike's pattern) would mean hundreds
of Swift types that drift from the Rust schemas.

**Wording hazard.** #43 and #326 forbid an "unvalidated generic command/JSON escape
hatch". A schema-validated, policy-checked dispatch by stable operation id is the intended
mechanism, not an escape hatch. Say so explicitly in #43, otherwise an agent will avoid
the only tractable design.

Record in: #321's ADR (proposed ADR 0012 "Capability registry and operation contract").

### 3.2 Project revision and change events are an engine prerequisite

**Decision.** Add to `carto-core`/`carto-session`: a stable document UUID in
`project.json`; a monotonic `project_revision` bumped on every committed transaction, undo
and redo; cheap per-layer revisions; and a change-event stream (which layers/style/labels/
terrain/data/view changed, with the new revision) delivered through an FFI callback and
readable by the CLI. Retire the "agent turn is one transaction" rule in `command.rs`.

**Why.** #43 preconditions, #44 stale-revision conflicts, #323 invalidation, #330
proposal binding, #47 stale previews and #49 background documents all consume it, and
nothing exists. This is a small, self-contained engine issue and belongs **before #43**
(new issue M3-A in §5).

### 3.3 One job model

**Decision.** A session-level job registry: job id, kind, progress events, cancel,
result/partial/unknown outcome, staged output paths; wrap the existing export jobs and
the terrain render controller behind it; imports join it. Exposed through FFI callbacks
and `carto job list|cancel`.

**Why.** #326 ("reuse background jobs, cancel and staged-file writes"), #329
("job-progress" state), #331, #49 and #330 all assume it. Nobody owns it. Either fold it
into #43a (§4) with explicit tasks, or make it issue M3-B.

### 3.4 Host context is pushed into the session

**Decision.** The app pushes a typed host context (active document id, selected layer ids,
selected feature/label ids with their revision, view extent/scale/CRS, canvas size) into
the session (`set_host_context`), and the session's context snapshot (#323) is built from
engine state plus that record. The CLI and the #331 runner set it with a flag/script step.

**Why.** #323's "the model must identify the same objects the user is looking at" and
#331's "deterministic selection/context" are impossible while selection is Swift-only.
Record in #323 Tasks.

### 3.5 Agent runtime is its own Swift target from the first provider PR

**Decision.** Create `app/Packages/CartoAgent` (SwiftPM, depends on `CartoEngine`,
`mlx-swift-lm`, `swift-transformers`) in #41. The app target and the #331 headless
executable both depend on it; `AgentSpike` moves there or is deleted.

**Why.** #331 says "factor the production Swift runtime … into a target usable without
launching a document window" at depth 6 of the graph, after chat UI and all adapters have
been written against the app target. Doing it late is a large refactor; doing it in #41 is
free.

### 3.6 Proposals need a shadow project

**Decision.** `Session` gains `fork_for_proposal(revision) → ProposalSession` that clones
the in-memory `Project`, shares the database read-only, applies prepared commands, renders
previews, and is discarded or replayed through #44's commit. Bound to three live variants.

**Why.** #330 requires "stage a proposal against a document revision without mutating the
live project" and "reuse rendering snapshots", and #47/#45 need preview images of proposed
state. Nothing in the session can render an unapplied change today. Add as explicit engine
tasks in #330 or as issue M3-H.

### 3.7 Smaller decisions to pin in the issue text

- **Policy service lives in Rust** (`carto-session::policy`): effect classes are manifest
  columns (#321), enforcement is at `invoke` (#322), the approval UI and OS consent are
  Swift. Headless (#331) and CLI then share policy without a second implementation.
- **Eval harness split**: `carto eval` (Rust) owns the task schema, fixture preparation,
  assertion evaluation against engine state/output files, and spawning the Swift headless
  runner over versioned JSONL; the runner owns inference and orchestration only. This
  keeps "no second agent implementation" true and keeps assertions in the language that
  owns the engine.
- **Token budgets** (#323 "1500-token project card", #46 "tokenize against the selected
  model budget") need a tokenizer: `swift-transformers` provides Qwen's; the system model's
  is not public. Specify "measured with the active MLX profile's tokenizer; approximated for
  the system model with a recorded ratio".
- **Model switching mid-session** (#41) relies on `Transcript` round-tripping between
  providers; the `MLXFoundationModels` `TranscriptConverter` exists. Verify tool-call
  entries survive conversion as part of #41 acceptance.
- **Cancellation latency** (#325 "scheduling responds within 1 s") depends on
  `MLXLanguageModel` honouring Swift task cancellation between tokens. Add a measured
  cancel-mid-generation check to #41, not only #325.

## 4. Per-issue review

Readiness key: **Ready** (can be handed to an agent as written once dependencies land),
**Revise** (text changes needed), **Split** (too large for one PR), **Decide** (blocked on
a §3 decision or owner input).

### #321 Foundation: capability inventory and parity contract — Revise, agent-ready

- Stale wording: "mark unmerged M2 operations planned" predates Terrain v1 acceptance.
  Replace with the `docs/m2-status.md` text: all shipped v1 operations are *implemented*;
  #317/#318 operations are *unavailable until implemented*, owned by #477.
- Make the inventory sources explicit and mechanical: the 210 FFI exports, the CLI
  subcommand tree and the app's sheets/menus (`MainMenu.swift`, `app/Sources/Document/*Sheet.swift`,
  inspectors) are the three enumerations to reconcile; the acceptance should require a
  script that fails CI when an FFI export or CLI subcommand has no manifest row.
- Fix the manifest format: Rust source of truth, generated `schemas/capabilities.json`
  via `make schemas`; stable id scheme (`domain.object.verb`, e.g. `layer.style.set`,
  `terrain.node.set_parameter`); a unit vocabulary; and a row-state enum
  {`implemented`, `pending-adapter(owner)`, `host-only`, `unavailable(milestone)`}.
  #50's "no pending supported rows" then has a precise meaning.
- Name the ADR (0012) and list its sections (§3.1, §3.2, outcome enum from #43, effect
  classes from #322, revision contract). Remove "conformance helpers" from this issue
  except the static completeness check; runtime conformance scaffolding is #43.
- Add §3.2's revision model as a dependency: either state that M3-A precedes #43, or
  include the revision contract design here and the implementation in M3-A.
- Handoff boilerplate (all 22 issues) lists only `docs/m1-status.md`; add
  `docs/m2-status.md` as `AGENTS.md` requires.

### #41 Local-only providers — Revise, agent-ready

- Add §3.5 (create the `CartoAgent` package here).
- Scope the ADR task: #41 amends ADR 0004 for provider scope only; the short-commit
  architecture text belongs to #44/ADR 0012. Today both #41 and #321 are told to write
  agent ADR text.
- Name the test subjects (not qualified defaults): `qwen3_4b_4bit` for text/tool,
  `qwen3VL4BInstruct4Bit` for vision, `SystemLanguageModel.default` for the OS path.
  Record `appleIntelligenceNotEnabled` as a user-visible precondition.
- Define the minimal `ModelStore` path contract (where verified weights live, the
  `weightsLocation` closure) that #42 later fills; otherwise #41 cannot "load already-
  verified assets without initiating downloads".
- Add a CI grep guard that `PrivateCloudComputeLanguageModel`, Anthropic packages and
  `HubClient` downloads are absent from the agent target's inference path.
- Acceptance "network-denied inference": point at `scripts/terrain-offline/launch.py`.
- Add: measured cancel-mid-generation latency and transcript round-trip with tool calls.

### #43 Typed capability registry — Split + Decide

- Depends on §3.1, §3.2, §3.3. Split into **#43a (Rust)**: registry, outcome enum,
  `invoke`, schema validation, job registry (or M3-B), fake primitives, conformance
  scaffolding, CLI commands; depends on #321 and M3-A only. **#43b (Swift)**: runtime
  `Tool` construction via `DynamicGenerationSchema`, `DynamicProfile` phase routing,
  always-present control tools; depends on #43a and #41.
- Specify the phases and the control tools that are never routed away:
  `discover_capabilities`, `inspect`, `switch_phase`, `ask_user`, `finish`.
- Reword the "escape hatch" sentence as in §3.1.
- Pointer `app/Sources/Agent/ListLayersTool.swift` is the anti-pattern (hand-written
  per-tool struct that drops ids); say so.

### #42 Local model manager — Revise + Split + needs owner input

- "Signed/versioned catalog": decide what signing means. Recommendation: the catalog is a
  resource inside the signed app bundle with pinned Hugging Face repo + commit hash +
  per-file SHA-256; no separate signing key in M3 (update-channel signing is M6 #401).
- Source policy: downloads come from Hugging Face at a pinned revision through the
  existing `swift-huggingface` client; offline bundles cover no-network installs. State it.
- Needs the candidate shortlist with licences (M3-F) before the catalog can be written.
- Split: **#42a** store/catalog/download/verify/atomic install/delete + manifest rows;
  **#42b** first-run and management UI + offline bundle recipe (extend the existing preview packaging in
  `scripts/build-preview.sh` / `scripts/package-preview.py` rather than adding a second packager).

### #322 Tool authorization and SQL boundaries — Revise

- State that the policy service is Rust (§3.7) and that effect classes are #321 manifest
  columns; #322 implements enforcement, approval binding and untrusted-content marking.
- Reference the existing guards by name (`db.rs`: single-statement `SELECT` check,
  `enable_external_access(false)`, scoped write transactions) so they are reused.
- Specify approval binding: hash of (operation id, canonical arguments, target ids,
  expected revision); any change invalidates.

### #323 Shared document context — Decide

- Add §3.4 (host context pushed into the session) as a task; today the issue reads as if
  the engine already knew the selection.
- Note that `LayerSummary` already carries `id`/`parentId`; the fix is in the tool layer.
- Change-event consumption depends on M3-A; add it to Depends on.
- Tokenizer wording per §3.7.

### #324 Local conversation storage — Revise

- Needs a stable document identity (M3-A adds the UUID); add the dependency.
- Choose the store: recommendation is one SQLite file per document in Application Support
  keyed by document UUID (not inside the `.bcarto`), with the existing OS file protection;
  state it so the agent does not invent a format.
- Labelled `area:agent` only; it has a small engine part (document id).

### #325 Resource coordination and hardware qualification — Split + needs-human

- Split: **#325a** coordinator interface and implementation (memory-pressure source,
  reservations, eviction, priorities; hooks into the terrain render controller and MLX
  load/unload) and **#325b** measured qualification on named hardware (16 GB machine, ten
  warm runs, benchmark report). #329 should depend on #325a only; #48/#50 on #325b.
- A 16 GB Apple Silicon Mac must exist for #325b. If none is available, the issue must say
  the gate is **unmet**, not blocked; label `needs-human`.
- Overlap with M6 #70 is intentional (#70 extends); say which contracts #70 will consume.

### #44 Revision-aware commits — Split + Decide

- Depends on M3-A. Split: **#44a (engine)** prepared change-sets with preconditions,
  commit-time validation under the session lock, compensating commands, operation ids and
  idempotency, retiring the transaction-join rule in `History`; **#44b (app)** mirroring
  agent commits and selective reverts into `NSUndoManager` through `registerEngineUndo`,
  with the blue→red→green test driven natively.
- Define "coherent bounded group": one transaction per committed change-set, labelled
  with the operation id.

### #326 Documents, data, layer tree, view and output adapters — Split

- Three PRs: **#326a** document lifecycle (host adapter for new/open/save/save-as/close),
  layer tree, view/projection; **#326b** imports (file/raster/XYZ/MVT/PMTiles), table
  inspection, joins, field calculator, derived SQL layers; **#326c** export/output over the
  job registry. Each lists its manifest rows up front.
- "Application preferences/host controls assigned by the manifest": the app has almost
  none today; list them or drop the sentence.

### #327 Style editing and label control — Ready (optionally split labels)

- Already grounded: `style_json/set_style_json`, `describe_layer`, `check_style_sql`,
  label overrides, `placed_labels`, presets/ramps/swatches exist. Add these names to
  Pointers so the agent does not rebuild them.
- State that the JSON Patch convenience surface validates against
  `schemas/style.schema.json` and goes through the same `invoke`.
- Feature hit-testing (needed by #47) is absent; either add it here or to M3-J.

### #328 Terrain adapters — Revise (apply the approved amendment)

- Apply the exact title and scope text in `docs/m2-status.md` ("complete Terrain v1
  operations and local-input workflows"); delete the retouch and refresh/relink/offline-
  preparation tasks (they are #477's) and the "neural" bullet; keep local-source
  verification (`verify_terrain_sources`) and the v1 export settings.
- #40 is closed; the dependency is satisfied.
- Optionally split pipeline/editor/presets from masks/ramps/contours/classes/export.

### #329 Execution state machine — Revise

- Depend on #325a (interface) rather than all of #325.
- Add the §3.5 target as the home of the runner, and state that chat, command bar and
  #331 consume the same event stream type.
- Budgets (20 calls, 2 repairs, 3 critiques, 120 s) are good defaults; say they are stored
  per profile so #325b can tune them without code changes.

### #330 Proposals and reverts — Decide

- Add §3.6 engine tasks (shadow project, preview render of proposed state, replay via
  #44) or depend on M3-H.
- "Up to three sequential preview variants" needs a resource bound (one rendered preview
  per variant, bounded size) tied to the #325a coordinator.

### #331 Headless runner and eval bridge — Revise

- Move "factor the runtime into a target" to #41 (§3.5); keep the executable here.
- Pin the eval split from §3.7 and the JSONL protocol version.
- Depends on the task schema (M3-E) more than on all three adapter issues; the runner can
  be built and tested with #43a's fake primitives. Loosen Depends on to #329 + M3-E, and
  make full adapter coverage an acceptance item of #48 instead.

### #46 Skills — Ready after #43; needs-human for review

- The existing `projection-selection.md` must be rewritten against real ids once #321
  lands; note the four nonexistent tool names.
- Cartographer review is a human gate: split the acceptance line or label `needs-human`.

### #174 Fixture and reference repair — Revise

- Overlaps #46 (validator) and #48 (task schema). Make #174 own the validator and the
  fixture/golden generation (`carto new` for `empty.bcarto`, a documented render recipe for
  `golden/001.png` with its perceptual metric defined), #46 the skill content, #48 the corpus.
- The golden depends on fonts and the renderer; reuse `carto-render` golden conventions.

### #47 Local visual collaboration — Decide + needs-human

- `render_png` with an extent exists; "stable scene/label/feature references" need
  `placed_labels` (exists) and feature hit-test (does not; M3-J).
- Qualifying a vision model is hardware/human work; keep it, but the deterministic parts
  (preview service, diagnostics, stale-image rejection) can ship first. Say which
  acceptance lines are deterministic.
- Should not block #45: #45's dependency on #47 can become "optional integration".

### #45 Chat and command bar — Split

- At least: **#45a** chat panel + progress/outcome rendering over #329 events;
  **#45b** command bar + keyboard/accessibility + final bindings table; **#45c** constraints
  UI and proposal/variant comparison over #330. Each with its own native handoff script.
- Drop the hard dependency on #47.

### #49 App Intents — Ready, last in sequence

- Correctly scoped; fan-in of seven dependencies means it is naturally last. Note that
  M3 exit (#50) could proceed with #49 explicitly pending if the owner prefers; today #50's
  checklist makes it mandatory.

### #48 Qualification — Split + needs-human

- Split: **M3-E** task schema + runner contract (early, needed by #174/#331);
  **#48a** corpus authoring (≥100 tasks with per-domain minimums, frozen before model
  selection; an agent can draft, a human validates the expected outcomes);
  **#48b** critical suites (deterministic, CI);
  **#48c** the three recorded real-model runs on named hardware (`needs-human`).
- Say who authors the 100 tasks and how expected outcomes are validated without
  circularity (the deterministic conformance tests, not the model, define correctness).

### #50 Handoff epic — Revise

- Apply the dated amendment from `docs/m2-status.md`.
- The Tetons demonstration needs a fixture pack (M3-G) that does not exist; add it to the
  checklist.
- Name the evidence document (`docs/m3-status.md`) and seed it early (M3-I).
- "Terrain adapter waits for required M2 #40": done; delete.

## 5. Missing issues (proposed)

| Id | Title | Why | Where in the graph |
|---|---|---|---|
| M3-A | Engine: document UUID, project revision, per-layer revisions and change events | §3.2; consumed by #43, #44, #323, #324, #330, #47, #49 | after #321, before #43a |
| M3-B | Engine: shared job registry over exports, terrain rendering and imports | §3.3; consumed by #326c, #329, #331, #49, #330 | with #43a (or folded into it) |
| M3-C | Host context contract (selection/view/active document into the session) | §3.4; can be folded into #323 if its tasks say so | with #323 |
| M3-D | `CartoAgent` Swift package and headless executable skeleton | §3.5; fold into #41 | with #41 |
| M3-E | Eval task schema v1 and fixture generation | needed by #174 and #331 before #48 | after #43a |
| M3-F | Local model candidate shortlist with licences and owner disposition | #42 cannot ship a catalog without it; Gemma terms vs Apache-2.0 Qwen | before #42a; `needs-human` |
| M3-G | Tetons end-to-end fixture pack: pinned public-domain DEM (USGS 3DEP or SRTM) + Natural Earth 10m towns/rivers subsets, AOI/CRS, licence record | #50's exit demo; "blank project" has no catalog in M3 | before #48a |
| M3-H | Engine: proposal staging (shadow project, preview of unapplied changes) | §3.6; fold into #330 if preferred | before #330 |
| M3-I | `docs/m3-status.md` skeleton and evidence conventions | #50 requires it; mirrors `docs/m2-status.md` | with #321 |
| M3-J | Feature hit-test/object lookup in the session | #47 "hit-test/object lookup"; fold into #327 if preferred | before #47 |

Each should carry the standard Context/Tasks/Acceptance/Pointers sections and the M3
handoff boilerplate; M3-F/M3-G need `needs-human` for the licence/AOI decisions.

## 6. Sequencing

Dependency graph as written in the issue bodies (acyclic). Topological order:
#41, #321, #42, #43, #322, #44, #323, #324, #325, #329, #330, #327, #47, #45, #46, #326,
#328, #331, #174, #48, #49, #50. Longest chain is seven issues deep:
#321 → #43 → #322 → #44 → #329 → #330 → #45 (and → #48).

Fan-in/fan-out: #43 is depended on by 10 issues and #321 by 9, so the §3 decisions must be
settled in those two before anything else starts. #322 and #44 each gate six.

Recommended lanes after the splits (issues that can run in parallel worktrees):

| Lane | Sequence |
|---|---|
| Engine | #321 → M3-A → #43a (+M3-B) → #322 → #44a → #326a/#326b/#326c, #327, #328 (parallel) → M3-H |
| Swift runtime | #41 (+M3-D) → #42a → #43b → #323 (+M3-C), #324 → #325a → #329 → #330 → #44b → #45a/b/c → #47 |
| Evaluation | M3-E → #174 → #46 → #331 → #48a/#48b → #48c |
| Human/hardware | M3-F, M3-G, #325b, #46 review, #47 vision qualification, #48c, #50 |

Mark `agent-ready` only as each lane's predecessor merges; today only #321 and #41 carry
the label, which is correct.

## 7. Housekeeping on GitHub

- Milestone 4 description still reads "Weeks 14–26. Exit: ≥ 80 % pass on the 30-task eval
  set with the bundled 8B-class model"; replace with #50's contract. Due date 2027-04-08
  predates the October plan revision; confirm or clear it.
- Labels: #44, #322, #323, #326, #327, #328 are engine-heavy but carry only `area:agent`;
  add `area:engine`. Add `needs-human` to the split human parts (#325b, #46 review, #47
  vision qualification, #48c, M3-F, M3-G).
- All 22 handoff blocks cite `docs/m1-status.md` only; add `docs/m2-status.md`.
- Dependencies exist only as body text; GitHub sub-issues or task-list links would let the
  roadmap loop detect readiness mechanically.
- `evals/README.md` promises `carto eval --provider <name>`; keep the promise but mark it
  "M3 #331" until it exists.

## 8. Risks worth stating in the issues

- **Latency target vs. small models.** The M0 spike measured 7 s for one tool call on
  Qwen3-4B with reasoning on a 64 GB M3 Max. A warm "simple edit" is plan + inspect + commit,
  so the p95 ≤ 15 s target is plausible only with reasoning off or a 4B class on fast
  hardware; the 16 GB machine will be slower. #325b must record this honestly and #50
  already allows an owner disposition.
- **Model licence.** Gemma-family weights carry use restrictions; Qwen is Apache-2.0. The
  catalog's default must be chosen with the licence in hand (M3-F).
- **System model as a tool-calling profile.** Its tool/guided-generation support is
  present, but its context is small and availability depends on Apple Intelligence being
  enabled. Treat it as an optional profile, never the only one qualified.
- **Review load.** Even after the splits this is roughly 35 PRs touching the engine's
  transaction model. The one-PR-at-a-time, exact-base CI rule means engine-lane PRs will
  serialize; keeping the Swift and evaluation lanes independent is what makes the
  milestone parallelizable.
