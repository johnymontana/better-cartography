# M3 Agent v1 — execution and evidence

**Skeleton created 2026-10-13 by [#321](https://github.com/johnymontana/better-cartography/issues/321); acceptance open.**
[#50](https://github.com/johnymontana/better-cartography/issues/50) is the M3 execution and
acceptance index: a fully local, complete-capability collaborative agent. This file is the
one place later M3 issues append their evidence: pull requests, exact tested commits, local
CI receipts, model/runtime profiles, the capability matrix, native steps, human signoffs and
limitations. Read [AGENTS.md](../AGENTS.md), [the M1 handoff](m1-status.md),
[the M2 record](m2-status.md) and [the M3 readiness review](m3-readiness-review.md) first.
The architecture decisions are [ADR 0012](adr/0012-capability-registry-and-operation-contract.md)
(capability registry and operation contract) and [ADR 0004](adr/0004-foundation-models-agent-runtime.md)
as amended (local-only runtime).

The record began at main `0fd3c1f016cabf3f63149a8c91f56ae2745a819b` (the M2 Terrain v1
internal Mac preview, #493). Hosted GitHub Actions cannot run (budget exhausted
2026-10-10); merges are gated on `scripts/local-ci.sh <pr>` and its `LOCAL CI PASSED`
receipt, per AGENTS.md.

Work proceeds in the readiness review's §6 lanes, each in its own worktree, merging one
pull request at a time:

| Lane | Sequence |
|---|---|
| Engine | #321 → #496 → #43 (+#497) → #322 → #44 → #326/#505/#506, #327, #328 (parallel) → #501 |
| Swift runtime | #41 → #42/#503 → #502 → #323, #324 → #325 → #329 → #330 → #504 → #45/#507/#508 → #47 |
| Evaluation | #498 → #174 → #46 → #331 → #48/#510 → #511 |
| Human/hardware | #499, #500, #509, #46 review, #47 vision qualification, #511, #50 |

## Implementation order

The explicit **Depends on** section of each issue controls readiness. State is updated by
the PR that changes it.

| Issue | Scope | State |
|---|---|---|
| [#321](https://github.com/johnymontana/better-cartography/issues/321) | Capability inventory, manifest, completeness tests, ADR 0012, this file | PR open |
| [#41](https://github.com/johnymontana/better-cartography/issues/41) | Local-only providers, `CartoAgent` package | open |
| [#42](https://github.com/johnymontana/better-cartography/issues/42) | Local model store, catalog, verified install | open |
| [#43](https://github.com/johnymontana/better-cartography/issues/43) | Typed registry: `invoke`, validation, outcomes, conformance scaffolding | open |
| [#322](https://github.com/johnymontana/better-cartography/issues/322) | Authorization, SQL boundaries, untrusted content | open |
| [#323](https://github.com/johnymontana/better-cartography/issues/323) | Document context, selection grounding, constraints | open |
| [#324](https://github.com/johnymontana/better-cartography/issues/324) | Local conversation storage and provenance | open |
| [#325](https://github.com/johnymontana/better-cartography/issues/325) | Shared resource coordinator | open |
| [#44](https://github.com/johnymontana/better-cartography/issues/44) | Revision-aware commits (engine) | open |
| [#326](https://github.com/johnymontana/better-cartography/issues/326) | Adapters: documents, layer tree, view, native host | open |
| [#327](https://github.com/johnymontana/better-cartography/issues/327) | Adapters: styles and labels | open |
| [#328](https://github.com/johnymontana/better-cartography/issues/328) | Adapters: Terrain v1 | open |
| [#329](https://github.com/johnymontana/better-cartography/issues/329) | Execution state machine | open |
| [#330](https://github.com/johnymontana/better-cartography/issues/330) | Proposals, variants and reverts | open |
| [#331](https://github.com/johnymontana/better-cartography/issues/331) | Headless runner and `carto eval` bridge | open |
| [#46](https://github.com/johnymontana/better-cartography/issues/46) | Versioned cartography skills | open |
| [#174](https://github.com/johnymontana/better-cartography/issues/174) | Agent fixture and reference repair | open |
| [#47](https://github.com/johnymontana/better-cartography/issues/47) | Local visual collaboration | open |
| [#45](https://github.com/johnymontana/better-cartography/issues/45) | Chat panel | open |
| [#48](https://github.com/johnymontana/better-cartography/issues/48) | Qualification corpus (≥100 tasks) | open |
| [#49](https://github.com/johnymontana/better-cartography/issues/49) | App Intents and Shortcuts | open |
| [#496](https://github.com/johnymontana/better-cartography/issues/496) | Document identity, project revision, change events | open |
| [#497](https://github.com/johnymontana/better-cartography/issues/497) | Shared job registry | open |
| [#498](https://github.com/johnymontana/better-cartography/issues/498) | Eval task schema v1 | open |
| [#499](https://github.com/johnymontana/better-cartography/issues/499) | Model shortlist, licences, owner disposition | owner disposition recorded 2026-10-13; table below |
| [#500](https://github.com/johnymontana/better-cartography/issues/500) | Tetons fixture pack | open |
| [#501](https://github.com/johnymontana/better-cartography/issues/501) | Proposal staging (shadow project) | open |
| [#502](https://github.com/johnymontana/better-cartography/issues/502) | Foundation Models tool bridge | open |
| [#503](https://github.com/johnymontana/better-cartography/issues/503) | Model manager UI and offline bundle | open |
| [#504](https://github.com/johnymontana/better-cartography/issues/504) | Agent commits in the app (undo mirroring) | open |
| [#505](https://github.com/johnymontana/better-cartography/issues/505) | Adapters: imports, table, joins, calculator | open |
| [#506](https://github.com/johnymontana/better-cartography/issues/506) | Adapters: export and output | open |
| [#507](https://github.com/johnymontana/better-cartography/issues/507) | Command bar, keyboard, accessibility | open |
| [#508](https://github.com/johnymontana/better-cartography/issues/508) | Constraints editor, proposal/variant UI | open |
| [#509](https://github.com/johnymontana/better-cartography/issues/509) | Resource and latency qualification, 16 GB | open |
| [#510](https://github.com/johnymontana/better-cartography/issues/510) | Critical integrity suites | open |
| [#511](https://github.com/johnymontana/better-cartography/issues/511) | Three real-model runs | open |

## Evidence index

One row per merged PR, appended by the PR that lands it (or by the merge close-out).

| Issue | PR | Merge sha | CI receipt |
|---|---|---|---|

## Capability matrix

The matrix is [`schemas/capabilities.json`](../schemas/capabilities.json), generated from
`engine/crates/carto-session/src/capabilities/` by `make schemas`. Count it with

```sh
jq '[.operations[].availability.state] | group_by(.) | map({state: .[0], n: length})' schemas/capabilities.json
```

At #321 (181 operations): `pending-adapter` 156, `host-only` 18, `unavailable` 7,
`implemented` 0. Pending rows by owner: #326 documents/layer tree/view/projection/host
settings, #505 imports/tiles/table/joins/calculator/assets, #506 render/export, #327
styles/labels, #328 Terrain v1, #41 providers, #42 model profile and weights, #323
selection, #324 history, #43/#496/#497 reserved meta rows.
After #496 (183 operations): `pending-adapter` 158, `host-only` 18, `unavailable` 7,
`implemented` 0; #496's identity, revision, document card and change-event rows are
pending on #43, and Save As cites the identity fork and adoption.
Unavailable: Terrain v2 retouch, source replace/relink/conflict review and offline
preparation (M3.5 #317/#318/#477), catalog search (M4 #51).

#50 needs zero `pending-adapter` rows and no `implemented` row without conformance tests
in its `tests` column (`capabilities::validate` refuses one). Host-only rows need the #326
native-host contract and an honest user-mediated report. Every PR that adds a `Session`
method, FFI export, CLI subcommand, menu action, sheet or inspector adds its row in the
same PR; CI's "Capability manifest complete" step fails otherwise. The completeness tests
are text scanners with fixture tests (ADR 0012): they prove a row exists for each entry
point, not that a row's arguments cover every control of its sheet.

## Model profiles

Owner disposition of [#499](https://github.com/johnymontana/better-cartography/issues/499),
2026-10-13, copied from the issue. Commit hashes were read from the Hugging Face model API
(`https://huggingface.co/api/models/<repo>`, field `sha`) on 2026-10-13; they record what
was published that day. #42 (catalog) and #503 (offline bundle) re-pin and verify per-file
SHA-256 at catalog time; these hashes are not an installation contract.

**Shipped default profile (exactly one in M3; each shipped default costs three recorded #511 runs):**

| Role | Repo | Licence | Weights | Commit (HF, 2026-10-13) | Last modified | Notes |
|---|---|---|---|---|---|---|
| Text/tool default | `mlx-community/Qwen3-4B-Instruct-2507-4bit` | Apache-2.0 | 2.3 GB | `50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b` | 2026-01-02 | Non-thinking variant; avoids the ~7 s pre-tool reasoning measured on `Qwen3-4B-4bit` in the M0 spike |
| Vision default | `mlx-community/Qwen3-VL-4B-Instruct-4bit` | Apache-2.0 | 3.1 GB | `2fd8dacbdb8f1e54b8c005f081ec5bf79c56376b` | 2025-10-16 | Non-thinking; same maintainer as the text model (prefer over the registry's `lmstudio-community` entry) |

Together ≈5.4 GB of weights: on 16 GB machines #325 serializes the two models rather than
keeping both resident. Both are redistributable in the #503 offline bundle with their
LICENSE/NOTICE files; no gating or click-through.

**Measured, not shipped:**

| Repo | Commit (HF, 2026-10-13) | Last modified | Role |
|---|---|---|---|
| `mlx-community/Qwen3-4B-4bit` | `4dcb3d101c2a062e5c1d4bb173588c54ea6c4d25` | 2025-04-28 | spike baseline, thinking |
| `mlx-community/Qwen3-8B-4bit` | `545dc4251c05440727734bcd94334791f6ab0192` | 2025-04-28 | 4.6 GB higher-memory profile, recorded separately in #509 |

`SystemLanguageModel` stays an optional secondary profile: availability-gated (device
eligibility, Apple Intelligence, model ready), small context, image input to be measured in
#41, never the only qualified profile.

**Two experiments in #41 before the default is frozen (decided by #509 measurements, not now):**

1. `Qwen3-VL-4B-Instruct-4bit` alone for both roles. If its function calling passes the #502
   tool tests, one model halves memory, removes switching and halves qualification.
2. `mlx-community/Qwen3.5-2B-4bit` (1.7 GB, Apache-2.0; the adapter already parses Qwen 3.5
   tool calls). Worth one measurement if its small checkpoints are natively multimodal.
   (HF commit on 2026-10-13: `674aaa7240b91e8012fcad5d791b7dfe5ba90207`, last modified 2026-03-02.)

**Excluded from the catalog:**

| Candidate | Licence | Reason |
|---|---|---|
| Gemma 3 / 3n / 4 | Gemma terms | Use-policy pass-through obligations to customers for no capability gain |
| LFM2.5-VL | LFM Open License | Revenue-threshold commercial terms |
| FastVLM | `apple-amlr` | Research licence, not for a commercial product |
| Qwen2.5-VL-3B | no licence field on the MLX repo; upstream Qwen Research License | Not clearly commercial |
| Ministral 3 3B | Apache-2.0 | Text-only, no advantage over Qwen3-4B; fallback name only |
| SmolVLM2 | Apache-2.0 | Too weak for object-grounded label fixes; not worth a qualification run |

No weights are committed or downloaded into evidence by #321.

## Human signoffs

| Gate | Owner | State |
|---|---|---|
| #499 model disposition recorded | owner | recorded 2026-10-13 (issue body); hash table above |
| #325/#509 16 GB Apple Silicon hardware evidence | owner / named hardware | open |
| #46 cartographer review of skills | cartographer | open |
| #47 vision-profile qualification | owner / named hardware | open |
| #511 three recorded real-model runs | owner / named hardware | open |

## Limitations and retained scope

- Terrain v2 operations (retouch, source replacement/relink/conflict review, automated
  offline preparation) are `unavailable` rows owned by #477 until #317/#318 ship; they are
  not M3 qualification scope.
- No cloud inference, remote fallback or `PrivateCloudComputeLanguageModel` in M3 (ADR 0004
  as amended, ADR 0011).
- No row is `implemented` yet: `invoke` (#43) and the domain adapters do not exist. The
  manifest records what exists; it is not evidence of agent coverage.
- The app's "Settings…" menu item has no action. The settings rows that exist are the tile
  cache directory, package location and terrain authoring permission the engine exposes.
  Agent and model settings do not exist yet: `model.provider.list` (#41) and
  `model.profile.get`/`model.profile.set` (#42) are reserved rows with no bindings, and no
  setting turns the agent on or off.
- Selection is app state, not engine state: `host.selection.get` is reserved for #323's
  host context and `host.selection.set` is host-only. The canvas has no feature pick; its
  gestures are `view.extent.set` (pan, pinch, wheel) and, with the Labels tool on,
  `label.override.set` and `host.selection.set`.

## Engineering contracts to preserve

From [ADR 0012](adr/0012-capability-registry-and-operation-contract.md):

- One row per user-visible operation with a stable `domain.object.verb` id; versions bump
  only on incompatible argument/result changes; every numeric argument has a unit.
- The registry and dispatcher are Rust-owned in `carto-session`; Swift derives tools at
  runtime from `schemas/capabilities.json` (#502) and calls the one typed entry
  `Engine.invoke(operation_id, arguments_json, expected_revision)` (#43). A
  schema-validated, policy-checked dispatch by stable id is the intended mechanism, not
  a generic escape hatch.
- Availability is `implemented`, `pending-adapter(owner)`, `host-only` or
  `unavailable(milestone)`; the agent never fabricates an unavailable operation.
- Effect classes are the manifest's `effect` column and #322 enforces them inside
  `invoke`; approvals bind to the SHA-256 of (id, canonical arguments, targets, revision).
- Document UUID, monotonic project revision, per-layer revisions and change events (#496);
  one job registry with immediate cancel acknowledgement and later teardown (#497); host
  context pushed into the session (#323); `CartoAgent` package (#41); proposal staging in
  a shadow project (#501/#330).
- No History transaction spans inference or a user wait; every mutation stays a `Command`.
