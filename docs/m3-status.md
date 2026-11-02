# M3 Agent v1 — execution and evidence

**2026-11-01 checkpoint:** the M3 Interactive Agent Preview milestone is closed, and M3.1's
implementation is complete; only its acceptance epic
[#50](https://github.com/johnymontana/better-cartography/issues/50) (`needs-human`) remains.
See [M3.1 status](m3.1-status.md). This record is historical.

**Current scope, owner-approved 2026-10-14:** [M3 Interactive Agent Preview](https://github.com/johnymontana/better-cartography/milestone/4)
uses acceptance [#670](https://github.com/johnymontana/better-cartography/issues/670).
The original full-agent requirements and #50 now remain in
[M3.1 milestone14](https://github.com/johnymontana/better-cartography/milestone/14).
Read [the exact scope/mapping](m3/671-interactive-preview-scope.md) and
[M3.1 retained requirements](m3.1-status.md). Earlier entries below retain their
original scope and evidence; they do not imply current preview acceptance.


Current preview checkpoint: [interactive-preview closeout](m3/685-preview-closeout.md). Historical rows below retain their original scope/open states; the current preview matrix is in that checkpoint.

**Skeleton created 2026-10-13 by [#321](https://github.com/johnymontana/better-cartography/issues/321); rounds 2–4 recorded 2026-10-14; acceptance open.**
[#50](https://github.com/johnymontana/better-cartography/issues/50) is the M3 execution and
acceptance index: a fully local, complete-capability collaborative agent. This file is the
one place later M3 issues append their evidence: pull requests, exact tested commits, local
CI receipts, model/runtime profiles, the capability matrix, native steps, human signoffs and
limitations. The record is append-only: each issue adds its own dated section, and
corrections are new entries, not edits of old ones. Read [AGENTS.md](../AGENTS.md),
[the M1 handoff](m1-status.md), [the M2 record](m2-status.md) and
[the M3 readiness review](m3-readiness-review.md) first.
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
| [#321](https://github.com/johnymontana/better-cartography/issues/321) | Capability inventory, manifest, completeness tests, ADR 0012, this file | merged `a29bacf` ([#515](https://github.com/johnymontana/better-cartography/pull/515)); follow-up [#519](https://github.com/johnymontana/better-cartography/issues/519) |
| [#41](https://github.com/johnymontana/better-cartography/issues/41) | Local-only providers, `CartoAgent` package | merged `49b78e2` ([#517](https://github.com/johnymontana/better-cartography/pull/517)); follow-ups [#518](https://github.com/johnymontana/better-cartography/issues/518), [#522](https://github.com/johnymontana/better-cartography/issues/522); native provider probe passed 2026-10-14 (comment on [#41](https://github.com/johnymontana/better-cartography/issues/41)) |
| [#42](https://github.com/johnymontana/better-cartography/issues/42) | Local model store, catalog, verified install | merged `5c69da2` ([#539](https://github.com/johnymontana/better-cartography/pull/539)); evidence [`m3/42-model-store.md`](m3/42-model-store.md); follow-ups [#541](https://github.com/johnymontana/better-cartography/issues/541) (resume interrupted downloads), [#559](https://github.com/johnymontana/better-cartography/issues/559) (host-served Model rows); network-denied probes passed 2026-10-14 (comment on [#42](https://github.com/johnymontana/better-cartography/issues/42)) |
| [#43](https://github.com/johnymontana/better-cartography/issues/43) | Typed registry: `invoke`, validation, outcomes, conformance scaffolding | merged `1c928cb` ([#534](https://github.com/johnymontana/better-cartography/pull/534)); evidence [`m3/43-capability-registry-invoke.md`](m3/43-capability-registry-invoke.md); idempotency key threaded by [#535](https://github.com/johnymontana/better-cartography/issues/535) (`ed64190`); `job.registry.*` rows still pending (see [#497](https://github.com/johnymontana/better-cartography/issues/497)) |
| [#322](https://github.com/johnymontana/better-cartography/issues/322) | Authorization, SQL boundaries, untrusted content | merged `68a71d7` ([#550](https://github.com/johnymontana/better-cartography/pull/550)); evidence [`m3/322-policy-approval-sql-bounds.md`](m3/322-policy-approval-sql-bounds.md); follow-up [#555](https://github.com/johnymontana/better-cartography/issues/555); owner decision [#556](https://github.com/johnymontana/better-cartography/issues/556) open |
| [#323](https://github.com/johnymontana/better-cartography/issues/323) | Document context, selection grounding, constraints | **partly delivered**: `5b13356` ([#549](https://github.com/johnymontana/better-cartography/pull/549), part of [#323](https://github.com/johnymontana/better-cartography/issues/323); evidence [`m3/323-host-context-constraints.md`](m3/323-host-context-constraints.md)); [#323](https://github.com/johnymontana/better-cartography/issues/323) stays open pending [#554](https://github.com/johnymontana/better-cartography/issues/554) (constraints across revert, open items); owner decision [#556](https://github.com/johnymontana/better-cartography/issues/556) |
| [#324](https://github.com/johnymontana/better-cartography/issues/324) | Local conversation storage and provenance | merged `a2fd470` ([#536](https://github.com/johnymontana/better-cartography/pull/536)); evidence [`m3/324-conversation-history-store.md`](m3/324-conversation-history-store.md); GUI click-through owed (Human signoffs) |
| [#325](https://github.com/johnymontana/better-cartography/issues/325) | Shared resource coordinator | **partly delivered**: `4a7f6ce` ([#561](https://github.com/johnymontana/better-cartography/pull/561), part of [#325](https://github.com/johnymontana/better-cartography/issues/325); evidence [`m3/325-resource-coordinator.md`](m3/325-resource-coordinator.md)); owner ruling pending (terrain-render hook); follow-ups [#562](https://github.com/johnymontana/better-cartography/issues/562) (thermal), [#565](https://github.com/johnymontana/better-cartography/issues/565) (warning-pressure races); measurements [#509](https://github.com/johnymontana/better-cartography/issues/509) |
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
| [#496](https://github.com/johnymontana/better-cartography/issues/496) | Document identity, project revision, change events | merged `0c56161` ([#514](https://github.com/johnymontana/better-cartography/pull/514)); follow-ups [#520](https://github.com/johnymontana/better-cartography/issues/520) (closed by `48211f0`, [#544](https://github.com/johnymontana/better-cartography/pull/544)), [#521](https://github.com/johnymontana/better-cartography/issues/521); GUI click-through owed (Human signoffs) |
| [#497](https://github.com/johnymontana/better-cartography/issues/497) | Shared job registry | **partly delivered**: `3c89edc` ([#533](https://github.com/johnymontana/better-cartography/pull/533), part of [#497](https://github.com/johnymontana/better-cartography/issues/497); evidence [`m3/497-engine-job-registry.md`](m3/497-engine-job-registry.md)); [#497](https://github.com/johnymontana/better-cartography/issues/497) stays open for cross-process cancel pending [#563](https://github.com/johnymontana/better-cartography/issues/563); cross-process journal `c540a39` ([#558](https://github.com/johnymontana/better-cartography/pull/558), [#538](https://github.com/johnymontana/better-cartography/issues/538)) |
| [#498](https://github.com/johnymontana/better-cartography/issues/498) | Eval task schema v1 | merged `48390aa` ([#548](https://github.com/johnymontana/better-cartography/pull/548)); evidence [`m3/498-eval-task-schema.md`](m3/498-eval-task-schema.md); follow-ups [#545](https://github.com/johnymontana/better-cartography/issues/545), [#546](https://github.com/johnymontana/better-cartography/issues/546), [#553](https://github.com/johnymontana/better-cartography/issues/553) |
| [#499](https://github.com/johnymontana/better-cartography/issues/499) | Model shortlist, licences, owner disposition | closed; owner disposition recorded 2026-10-13; table below |
| [#500](https://github.com/johnymontana/better-cartography/issues/500) | Tetons fixture pack | merged `a59bc23` ([#516](https://github.com/johnymontana/better-cartography/pull/516)); follow-up [#523](https://github.com/johnymontana/better-cartography/issues/523); owner confirmations pending |
| [#501](https://github.com/johnymontana/better-cartography/issues/501) | Proposal staging (shadow project) | open |
| [#502](https://github.com/johnymontana/better-cartography/issues/502) | Foundation Models tool bridge | **reopened, partly delivered**: `28cc463` ([#560](https://github.com/johnymontana/better-cartography/pull/560), evidence [`m3/502-manifest-tool-bridge.md`](m3/502-manifest-tool-bridge.md)); [#502](https://github.com/johnymontana/better-cartography/issues/502) stays open: `DynamicProfile` wiring moves to [#564](https://github.com/johnymontana/better-cartography/issues/564)/[#329](https://github.com/johnymontana/better-cartography/issues/329), model rows to [#559](https://github.com/johnymontana/better-cartography/issues/559) |
| [#503](https://github.com/johnymontana/better-cartography/issues/503) | Model manager UI and offline bundle | open |
| [#504](https://github.com/johnymontana/better-cartography/issues/504) | Agent commits in the app (undo mirroring) | open |
| [#505](https://github.com/johnymontana/better-cartography/issues/505) | Adapters: imports, table, joins, calculator | open |
| [#506](https://github.com/johnymontana/better-cartography/issues/506) | Adapters: export and output | open |
| [#507](https://github.com/johnymontana/better-cartography/issues/507) | Command bar, keyboard, accessibility | open |
| [#508](https://github.com/johnymontana/better-cartography/issues/508) | Constraints editor, proposal/variant UI | open |
| [#509](https://github.com/johnymontana/better-cartography/issues/509) | Resource and latency qualification, 16 GB | open |
| [#510](https://github.com/johnymontana/better-cartography/issues/510) | Critical integrity suites | open |
| [#511](https://github.com/johnymontana/better-cartography/issues/511) | Three real-model runs | open |
| [#520](https://github.com/johnymontana/better-cartography/issues/520) | Per-operation identity saves against autosave overlap (from #496) | merged `48211f0` ([#544](https://github.com/johnymontana/better-cartography/pull/544)); evidence [`m3/520-identity-saves-per-operation.md`](m3/520-identity-saves-per-operation.md); issue closed; follow-up [#551](https://github.com/johnymontana/better-cartography/issues/551) |
| [#529](https://github.com/johnymontana/better-cartography/issues/529) | Vector-mask cancel test re-arm (from #497) | merged `b3e4a50` ([#531](https://github.com/johnymontana/better-cartography/pull/531)); evidence [`m3/529-mask-cancel-rearm.md`](m3/529-mask-cancel-rearm.md) |
| [#532](https://github.com/johnymontana/better-cartography/issues/532) | Export snapshot DuckDB interrupt re-arm | merged `0be7387` ([#557](https://github.com/johnymontana/better-cartography/pull/557)); evidence [`m3/532-export-snapshot-cancel-rearm.md`](m3/532-export-snapshot-cancel-rearm.md); follow-up [#566](https://github.com/johnymontana/better-cartography/issues/566) |
| [#535](https://github.com/johnymontana/better-cartography/issues/535) | Idempotency key through `Engine.invoke` and `carto capability invoke` | merged `ed64190` ([#547](https://github.com/johnymontana/better-cartography/pull/547)); evidence [`m3/535-invoke-idempotency-key.md`](m3/535-invoke-idempotency-key.md); follow-up [#552](https://github.com/johnymontana/better-cartography/issues/552) |
| [#538](https://github.com/johnymontana/better-cartography/issues/538) | Cross-process job journal (part of #497) | merged `c540a39` ([#558](https://github.com/johnymontana/better-cartography/pull/558)); evidence [`m3/538-cross-process-job-journal.md`](m3/538-cross-process-job-journal.md); follow-up [#563](https://github.com/johnymontana/better-cartography/issues/563) |
| [#542](https://github.com/johnymontana/better-cartography/issues/542) | Local CI: quiet-machine wait and one retry of the benchmark budgets (not an M3 checklist item) | merged `a0771af` ([#543](https://github.com/johnymontana/better-cartography/pull/543)); retry of a failed test and flaky-pass listing: `1a1a858` ([#568](https://github.com/johnymontana/better-cartography/pull/568)) |
| [#526](https://github.com/johnymontana/better-cartography/issues/526) | Local CI: concurrent jobs, nextest, app job skipped when unaffected (not an M3 checklist item) | merged `90e89f7` ([#528](https://github.com/johnymontana/better-cartography/pull/528)) |

## Evidence index

One row per merged PR, appended by the PR that lands it (or by the merge close-out).

| Issue | PR | Merge sha | CI receipt |
|---|---|---|---|
| #321 | [#515](https://github.com/johnymontana/better-cartography/pull/515) | `a29bacf` | `LOCAL CI PASSED 0a2435a1adb8811d4758587459a61cd3ede4fdf5` (base `0fd3c1f`, head `a8d1b6b`); all 20 ci.yml steps, 1,366 Rust tests, app build |
| #524 | [#525](https://github.com/johnymontana/better-cartography/pull/525) | `5c95cf5` | `LOCAL CI PASSED 73f46b88f51a2a49664e7b9b465c76e96fdc4894` (base `a29bacf`, head `20d298c`); cache seeding fix, no M3 capability change |
| #500 | [#516](https://github.com/johnymontana/better-cartography/pull/516) | `a59bc23` | `LOCAL CI PASSED 9a2e1086cabdd7c3783932978be8bc242036a709`, tree `be5be32ae37cabee4328cefaf7f7894ccf07a270`; app job skipped (no app-affecting path) |
| #496 | [#514](https://github.com/johnymontana/better-cartography/pull/514) | `0c56161` | `LOCAL CI PASSED 886d293e87b2207d567885bbdf639bc44b1093c8`, tree `2d26e5b78245450e2ac9ef466bdee9553f750179`; engine and app jobs, nextest plus doctests |
| #41 | [#517](https://github.com/johnymontana/better-cartography/pull/517) | `49b78e2` | `LOCAL CI PASSED 47c16f5e9c93f178d78b006641210e76666e9e33`, tree `db470ed13b70183a679a686c187e686b9b1f0110`; engine and app jobs, app tests passed |
| #529 | [#531](https://github.com/johnymontana/better-cartography/pull/531) | `b3e4a50` | `LOCAL CI PASSED 84940477690fbea36135a9bcb1cc5390b1a5d48c`, tree `f85d509214b0c8e31b9749377e47b279b907896e`; train of #531 and #534, base `230feb2` |
| #43 | [#534](https://github.com/johnymontana/better-cartography/pull/534) | `1c928cb` | `LOCAL CI PASSED 84940477690fbea36135a9bcb1cc5390b1a5d48c`, tree `f85d509214b0c8e31b9749377e47b279b907896e`; same train; merged second |
| #42 | [#539](https://github.com/johnymontana/better-cartography/pull/539) | `5c69da2` | `LOCAL CI PASSED 099282f2e2180eb8276548602f1c28161f7f7eef`, tree `6bff83e6b73703474daa6629cd21eadeb270a532`; base `1c928cb`; first run failed the scene budget under load (53.6 ms vs 50 ms), rerun with the quiet-wait runner |
| #497 | [#533](https://github.com/johnymontana/better-cartography/pull/533) | `3c89edc` | `LOCAL CI PASSED 4c5bf8f32b2fb3a105ae22a16288117c25b6d839`, tree `a8a0906b66b01148ffe853dcb540b2cb1a1aa04d`; train of #533 and #543, base `5c69da2`; part of #497 |
| #542 | [#543](https://github.com/johnymontana/better-cartography/pull/543) | `a0771af` | `LOCAL CI PASSED 4c5bf8f32b2fb3a105ae22a16288117c25b6d839`, tree `a8a0906b66b01148ffe853dcb540b2cb1a1aa04d`; same train; runner change |
| #526 | [#528](https://github.com/johnymontana/better-cartography/pull/528) | `90e89f7` | `LOCAL CI PASSED 807b5c3cb476957b630d1b404efbe299605f13b5`, tree `c23d159772fa774e65bd4334d3fc62399339970a`; base `49b78e2`; run with the branch's own runner; runner change |
| #324 | [#536](https://github.com/johnymontana/better-cartography/pull/536) | `a2fd470` | `LOCAL CI PASSED f5eb82c5c665abb305992a8a2498d6fa1f3b80da`, tree `348331d78efa4e279908d47fbdb2f45898d9116f`; base `a0771af`; engine and app jobs, nextest plus doctests |
| #520 | [#544](https://github.com/johnymontana/better-cartography/pull/544) | `48211f0` | `LOCAL CI PASSED e855a50ba5e96d31274146412dfcf1767d0ad3fc`, tree `5e968e3831f55433d7999bf3a28bd62df5ad844b`; train of #544 and #547, base `a2fd470` |
| #535 | [#547](https://github.com/johnymontana/better-cartography/pull/547) | `ed64190` | `LOCAL CI PASSED e855a50ba5e96d31274146412dfcf1767d0ad3fc`, tree `5e968e3831f55433d7999bf3a28bd62df5ad844b`; same train; merged second |
| #498 | [#548](https://github.com/johnymontana/better-cartography/pull/548) | `48390aa` | `LOCAL CI PASSED f414b0c06b873e0197aaafa034035b326d6cc6a1`, tree `607b78c0a2fa3b0d0639120b7669df6fd8de3696`; train of #548, #550 and #549, base `ed64190` |
| #322 | [#550](https://github.com/johnymontana/better-cartography/pull/550) | `68a71d7` | `LOCAL CI PASSED f414b0c06b873e0197aaafa034035b326d6cc6a1`, tree `607b78c0a2fa3b0d0639120b7669df6fd8de3696`; same train |
| #323 | [#549](https://github.com/johnymontana/better-cartography/pull/549) | `5b13356` | `LOCAL CI PASSED f414b0c06b873e0197aaafa034035b326d6cc6a1`, tree `607b78c0a2fa3b0d0639120b7669df6fd8de3696`; same train; part of #323 |
| #532 | [#557](https://github.com/johnymontana/better-cartography/pull/557) | `0be7387` | `LOCAL CI PASSED d397430d35e9c5fe8207b088758845be1867e93c`, tree `0a31b9144ea142524b84f161237373be93e45260`; train of #557, #558 and #560, base `5b13356`; first run failed on the load-flaky render cache test (#567) |
| #538 | [#558](https://github.com/johnymontana/better-cartography/pull/558) | `c540a39` | `LOCAL CI PASSED d397430d35e9c5fe8207b088758845be1867e93c`, tree `0a31b9144ea142524b84f161237373be93e45260`; same train |
| #502 | [#560](https://github.com/johnymontana/better-cartography/pull/560) | `28cc463` | `LOCAL CI PASSED d397430d35e9c5fe8207b088758845be1867e93c`, tree `0a31b9144ea142524b84f161237373be93e45260`; same train; #502 reopened |
| #325 | [#561](https://github.com/johnymontana/better-cartography/pull/561) | `4a7f6ce` | `LOCAL CI PASSED 2bbbf28a58c20ce2baf1745fbfbe0100260e8acd`, tree `4aedf3436d0496ea341832a35a767f74f755a0b6`; train of #561 and #568, base `28cc463`; part of #325 |
| runner | [#568](https://github.com/johnymontana/better-cartography/pull/568) | `1a1a858` | `LOCAL CI PASSED 2bbbf28a58c20ce2baf1745fbfbe0100260e8acd`, tree `4aedf3436d0496ea341832a35a767f74f755a0b6`; same train; runner change (retry once, list flaky passes) |

Evidence other than PRs and receipts:

| Issue | Evidence | Section |
|---|---|---|
| #500 | Tetons fixture recipe and README with the pending owner confirmations | [`qa/tetons-fixture/README.md`](qa/tetons-fixture/README.md) |
| #41 | Provider probe logs in [`qa/agent-providers/`](qa/agent-providers/) | [#41 provider integration evidence](#41-provider-integration-evidence--2026-10-13) |
| #41, #42 | Native checks on main `a2fd470`, 2026-10-14: #41 probe and #42 network-denied probes passed | comments on [#41](https://github.com/johnymontana/better-cartography/issues/41) and [#42](https://github.com/johnymontana/better-cartography/issues/42); [Native checks, round 2–4](#native-checks-rounds-24--2026-10-14) |

Per-issue evidence files written by the implementing pull requests (index in
[`m3/README.md`](m3/README.md)):

| Issue | File | Changelog fragment |
|---|---|---|
| #42 | [`m3/42-model-store.md`](m3/42-model-store.md) | `changelog.d/42-model-store.md` |
| #43 | [`m3/43-capability-registry-invoke.md`](m3/43-capability-registry-invoke.md) | `changelog.d/43-capability-registry-invoke.md` |
| #322 | [`m3/322-policy-approval-sql-bounds.md`](m3/322-policy-approval-sql-bounds.md) | `changelog.d/322-policy-approval-sql-bounds.md` |
| #323 | [`m3/323-host-context-constraints.md`](m3/323-host-context-constraints.md) | `changelog.d/323-host-context-constraints.md` |
| #324 | [`m3/324-conversation-history-store.md`](m3/324-conversation-history-store.md) | `changelog.d/324-conversation-history-store.md` |
| #325 | [`m3/325-resource-coordinator.md`](m3/325-resource-coordinator.md) | `changelog.d/325-resource-coordinator.md` |
| #497 | [`m3/497-engine-job-registry.md`](m3/497-engine-job-registry.md) | `changelog.d/497-engine-job-registry.md` |
| #498 | [`m3/498-eval-task-schema.md`](m3/498-eval-task-schema.md) | `changelog.d/498-eval-task-schema.md` |
| #502 | [`m3/502-manifest-tool-bridge.md`](m3/502-manifest-tool-bridge.md) | `changelog.d/502-manifest-tool-bridge.md` |
| #520 | [`m3/520-identity-saves-per-operation.md`](m3/520-identity-saves-per-operation.md) | `changelog.d/520-identity-saves-per-operation.md` |
| #529 | [`m3/529-mask-cancel-rearm.md`](m3/529-mask-cancel-rearm.md) | `changelog.d/529-mask-cancel-rearm.md` |
| #532 | [`m3/532-export-snapshot-cancel-rearm.md`](m3/532-export-snapshot-cancel-rearm.md) | `changelog.d/532-export-snapshot-cancel-rearm.md` |
| #535 | [`m3/535-invoke-idempotency-key.md`](m3/535-invoke-idempotency-key.md) | `changelog.d/535-invoke-idempotency-key.md` |
| #538 | [`m3/538-cross-process-job-journal.md`](m3/538-cross-process-job-journal.md) | `changelog.d/538-cross-process-job-journal.md` |

Changelog fragments under `changelog.d/` are folded into `CHANGELOG.md` at release time.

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
After round 4 (main `1a1a858`, 201 operations): `implemented` 24, `pending-adapter` 148,
`host-only` 22, `unavailable` 7. Implemented rows: `agent.constraint.*` (add, list,
remove, set), `agent.context.get/list`, `agent.eval_fixture.run`, `agent.eval_task.check`,
`agent.reference.query`, `capability.engine.describe`, `capability.policy.check`,
`capability.registry.describe/list/run`, `document.changes.observe`, `document.identity.get`,
`document.info.describe`, `document.revision.check/get`, `host.context.get/set`,
`host.selection.get`, `layer.lock.set`, `layer.tree.list`. Pending rows by owner: #328 50,
#326 33, #505 23, #327 19, #506 10, #324 5 (history list/export/remove, retention,
diagnostics), #502 5 (the `model.*` rows now also tracked by #559), #43 3
(`job.registry.cancel/list/observe`). The 22 host-only rows are 18 `host.*` and 4
`model.weights.*`; the 7 unavailable rows are unchanged. The count is by state; the
`pending-adapter` owner is the manifest's `availability.owner`.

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

**Second text profile, not the default (owner decision, #731, 2026-10-18):**

| Role | Repo | Licence | Weights | Commit (HF) | Notes |
|---|---|---|---|---|---|
| Text/tool, `qwen3-30b-pair` | `mlx-community/Qwen3-30B-A3B-Instruct-2507-4bit` | Apache-2.0 | 17.2 GB | `e9675aa3ca5f900ccef55267914466d55ab325fa` | Same Instruct-2507 generation, MoE with ~3B active parameters; paired with the vision default; needs the `memory-48gb` resource profile (more than 36 GiB installed); `memory-higher` and `memory-16gb` refuse it with budgetExceeded (#509) |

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

Round 2 (#42, [`m3/42-model-store.md`](m3/42-model-store.md)): the catalog in the app
pins the same two shipped commits as the table above (text `50d4277…`, vision `2fd8dac…`),
with per-file SHA-256 and sizes, and one non-recommended candidate profile `qwen3-4b-pair`.
`Qwen3-4B-4bit` and `Qwen3-8B-4bit` stay out of the catalog until #509 records them. The
profile choice above is unchanged.

### Providers exercised by #41

The #41 probe ran these references; none is qualified by it.

| Role | Reference | Commit (refs/main, 2026-10-13) | Status |
|---|---|---|---|
| Text / tools | `mlx-community/Qwen3-4B-Instruct-2507-4bit` | `50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b` | #499 test subject, not qualified |
| Vision | `mlx-community/Qwen3-VL-4B-Instruct-4bit` | `2fd8dacbdb8f1e54b8c005f081ec5bf79c56376b` | #499 test subject, not qualified |
| OS model | `SystemLanguageModel.default` | OS build 26A434 | #499 test subject, not qualified |
| Experiment 2 | `mlx-community/Qwen3.5-2B-4bit` | `674aaa7240b91e8012fcad5d791b7dfe5ba90207` | #499 experiment only |

#42's catalog pins commits and hashes; these are what `refs/main` resolved to on the day.

### #41 provider integration evidence — 2026-10-13

**Hardware and build.** Apple M3 Max, 64 GB (`hw.memsize` 68719476736), macOS 27.0.1
(26A434), Xcode 27.0 (27A266a), debug build of `com.bettercartography.app` 0.2.0 (2) from
branch `issue-41-agent-local-providers`; runtimes FoundationModels (macOS 27.0 SDK) and
mlx-swift-lm 3.32.3. Apple Intelligence was enabled; the system model reported
`available`. A 16 GB machine was not available, so #509's lower memory tier is unmet, not
measured.

**How it was run.** A package built as CI does (`carto new /tmp/i41-probe.bcarto --crs
EPSG:8857`, `carto add` of the 110m countries, lakes and populated places, lakes hidden),
then `Better Cartography -AgentProbe all -AgentProbeExit YES /tmp/i41-probe.bcarto`. Weights
were fetched once by the explicit `-AgentProbePrepare YES` run; every other run loaded from
the store. The network-denied runs wrap the same command in
`sandbox-exec -p '(version 1)(allow default)(deny network*)'` (the profile of
`scripts/terrain-offline/launch.py`, which was not modified). The probe's loopback
`connect()` to 127.0.0.1:9 returns `ECONNREFUSED` when allowed and `EPERM` when denied,
so each log carries its own denial evidence. Logs are metadata only (event names, tool
names, entry kinds, counts, durations), mode 0600; copies with the home directory written
as `~` are in [`qa/agent-providers/`](qa/agent-providers/).

| Log | Run |
|---|---|
| `00-prepare-all.jsonl` | `-AgentProbePrepare YES`, before two fixes below (stale-index store rule, cancel recovery timing) |
| `01-warm-all.jsonl` | warm, network allowed |
| `02-network-denied-all.jsonl` | warm, network denied |
| `03-network-denied-store-missing.jsonl` | network denied, store directory renamed |
| `04-experiment2-qwen3.5-2b.jsonl` | `-AgentProbe mlx-small -AgentProbePrepare YES` |

**Measured (runs 01 and 02; ms).** Load is `preload()` (MLX) or a prewarmed session
(system); warm-up is a one-token generation (shader JIT). The typed read is one request
with the `listLayers` tool and the layer list as structured output (`@Generable`), checked
against `Engine.listLayers()`.

| | Qwen3-4B-Instruct-2507 | Qwen3-VL-4B-Instruct | System model |
|---|---|---|---|
| Declared | tools, guided, context 262144 | tools, guided, vision, context 262144 | tools, guided, vision, context 8192 |
| Weights | 2 277 297 844 B, 4-bit g64 | 3 108 058 076 B, 4-bit g64 | OS |
| Load | 1204 / 1088 | 1155 / 1075 | 2 / 2 |
| Warm-up | 79 / 70 | 1093 / 96 | 694 / 552 |
| Typed read: tool called, structured output decoded, ids match | yes / yes | yes / yes | yes / yes |
| Typed read: all fields match | yes / no (non-null `parentId` ×3) | yes / yes | no: `""` for null `parentId` ×3, both runs |
| Typed read first visible / total | 5500 / 10857; 4823 / 13646 | 7929 / 19315; 7862 / 15699 | 1410 / 4230; 1261 / 4111 |
| Short text first visible / total | 102 / 216; 104 / 246 | 171 / 562; 160 / 528 | 401 / 486; 399 / 547 |
| Streams visible text | yes (8–10 partial events) | yes (13–14) | yes (9–10) |
| Cancel → generation task ended, median of 5 | 0.03 | 0.03 | 0.02 |
| One-token generation right after cancel | 55–56 | 86–125 | 248–261 |
| Image prompt (`Attachment(imageURL:)`, 512² PNG render) | refused: `capabilityMismatch(vision)` | accepted | accepted |
| Handoff from text, follow-up without a second tool call | — | yes / yes, tokenizer estimate | yes / yes, approximate estimate |
| Handed-off transcript `Codable` round trip equivalent; tool-call entries preserved | — | yes / yes | yes / yes |

Run 03 (store renamed, network denied) logged `assetsMissing` with the expected path and
loaded nothing; no `Models` directory was created, so nothing was fetched.

**Findings.**

- Every installed provider ran the typed read and returned structured output; the text and
  vision MLX models and the system model all called the tool once and reproduced the layer
  ids. Field-exact output is not guaranteed: the system model writes `""` for a null
  `parentId` in both runs, and Qwen3-4B filled all three null `parentId` fields with a
  non-empty value in run 02. #502's schemas and argument validation must not trust
  model-written ids: optional ids need explicit null handling and every id must resolve.
- Network-denied inference works for all three providers with prepared assets (the system
  model too: it runs out of process). Missing assets fail as `assetsMissing` before any
  load, with no request.
- `cancel()` ends the generation task in well under 1 ms for every provider: the response
  stream stops at the next await. The time until the runtime can serve again, measured as
  a one-token generation started immediately after, is 55–125 ms for MLX and about 250 ms
  for the system model. Both are far inside #325's 1 s. Whether the OS model stops
  computing at once is not observable from the app.
- MLX enforces `.vision` itself: the text model refuses an image prompt with
  `unsupportedCapability`, surfaced as `capabilityMismatch(required: "vision")`. The
  system model on 26A434 declares `.vision` and accepted the image.
- Qwen3-4B-Instruct-2507 and Qwen3-VL emit an empty response entry before the tool call
  (`instructions,prompt,response,toolCalls,toolOutput,response`); the system model does not.
  Consumers must not treat an empty response as a final answer.
- `Transcript`'s `Codable` round trip gives generated content (tool-call arguments,
  structured responses) a fresh `GenerationID`, so a reloaded transcript is not `==` to the
  original. `ConversationHandoff.equivalent` compares by `==` or canonical JSON; #324 should
  use it (or the same rule) for stored transcripts.
- `mlx-community/Qwen3-VL-4B-Instruct-4bit` ships a stale `model.safetensors.index.json`
  naming two shards beside one `model.safetensors`. mlx-swift-lm then loads the
  conventional file; `LocalModelStore` follows the same rule (none of the named shards and a
  conventional file present is complete; some named shards present and others absent is a
  partial download). The prepare run in log 00 predates this rule and reported the vision
  snapshot incomplete. #42's verified install should record the actual file list, not the
  index.
- The first MLX run after a download paid 14 s of warm-up (shader JIT) for the text model;
  later processes paid 70–100 ms (Metal's shader cache), the vision model once 1.1 s.

**#499 experiments.**

1. *Qwen3-VL-4B-Instruct alone for both roles.* It passed the probe's tool and
   structured-output turn in both runs (fields exact) and accepted the image prompt. The
   #502 tool suite does not exist yet; this is one tool turn, not the experiment's tool
   tests, which stay pending on #502.
2. *Qwen3.5-2B-4bit* (prepared for this run, 1 749 079 691 B): tool called and structured
   output exact in one run (first visible 6344 ms, total 14149 ms), short text 92 / 254 ms,
   cancel recovery 56 ms, image prompt accepted (305 input tokens against 47 for the
   text-only prompt, so the image was encoded). One run is not a measurement of
   reliability; #48 decides.

**Not done here.** Real-model qualification, repeated runs on an idle machine and named
lower-memory hardware (#509, #325, #48); the #502 tool suite for experiment 1; model
licensing and catalog (#42); conversation storage (#324). The probe's tool
(`LayerListProbeTool`) is evidence scaffolding that #502 replaces.

### #41 review corrections — 2026-10-13

Review of #517 (fix attempt 1). The probe logs above were recorded before these changes;
none of them alters a measured value, and no logged error string carried content (the two
`error` values in the logs are `ProviderError` and `capabilityMismatch(required: "vision")`).

- **Network-denied runs: an explicit exception to the issue's `launch.py` wording.** The
  #41 amendment asks for network-denied runs through `scripts/terrain-offline/launch.py`
  as #476 did. That launcher is specific to the M2 terrain QA build: it refuses any bundle
  whose `CFBundleIdentifier` is not `com.bettercartography.m2-authoring-qa-3`, requires a
  `--binary-sha256` and an `--artifact-receipt` for terrain artefacts, and its denial probe
  is a loopback server/connect pair inside the launcher. It cannot launch the debug app
  (`com.bettercartography.app`) the probe needs without being changed, and #41 does not own
  it. Runs 02 and 03 therefore used `sandbox-exec` with launch.py's exact `PROFILE` string.
  The same-PID denial proof is kept by other means: the probe's own first step is a TCP
  `connect()` to 127.0.0.1:9 from inside the app process, logged as `network.loopback`
  (`EPERM` in logs 02 and 03, `ECONNREFUSED` in log 01). What is lost is launch.py's
  receipt (binary hash, bundle identity, argv); the logs record the app build and OS
  instead. #518 generalises the launcher for agent runs (#331, #50).
- **Pinned revisions.** `MLXModelProvider`'s `weightsLocation` now resolves the
  reference's own snapshot (a pinned commit when #42 sets one), so availability and load
  inspect the same directory; before, availability followed `refs/main`.
- **Interrupted generations.** Sessions run with `.preserveTranscript`; a cancelled or
  failed `GenerationHandle` exposes `partialTranscript` and `committedToolCalls` (call id
  and tool name of every call whose output was recorded) before its terminal event. Tests
  cancel after a committed tool call, hand the transcript to another provider and check
  the call id survives and the tool does not run again; a failing tool surfaces `.failed`
  with no request to a second provider.
- **Error text.** `ProviderError(_:)` names error kinds only (case names, or the type
  plus bridged domain and code), never descriptions or associated values.
- **Load lifecycle.** Concurrent `load()` calls share one load; a failed load ends with
  `.error` then `.availabilityChanged` (the availability after it), never a stale
  `.busy`. `unload()` documents that callers (#325) cancel generations first.
- **Handoff constraints.** `ConversationHandoff.prepare` takes `pinnedEntryIDs`, whose
  turns compaction keeps; recognising a confirmed constraint stays with #324/#44.
- **Release builds.** `ProviderProbe`, `LayerListProbeTool` and `Install/` (`ModelFetch`,
  `HubDownloader`) are `#if DEBUG`; the local tokenizer loader moved to `Providers/`. The
  guard checks it, and its pattern now also covers `HubApi`, `snapshot(from:`,
  `from(pretrained:`, `#hubDownloader`, `URLRequest`, `NWConnection`, every
  Private Cloud Compute spelling and `import Hub|Network|MLXHuggingFace`.
- **`GenerationHandle.ID`** replaces the contract's top-level `GenerationID` (it shadows
  FoundationModels' `GenerationID` and breaks `@Generable`); #329, #325 and #502 are told.

### Native checks, rounds 2–4 — 2026-10-14

Run on main `a2fd470`. The #41 provider probe and the #42 network-denied probes passed;
their results are comments on [#41](https://github.com/johnymontana/better-cartography/issues/41) and [#42](https://github.com/johnymontana/better-cartography/issues/42). The click-through
steps for #496 and #324 could not run because the orchestrating process lacks
Accessibility permission; they stay owed (Human signoffs). Nothing here is a claim that
those two GUI checks passed.

## Human signoffs

| Gate | Owner | State |
|---|---|---|
| #499 model disposition recorded | owner | recorded 2026-10-13 (issue body); hash table above; #499 closed |
| #500 owner confirmations: AOI -111.00/43.45/-110.50/43.95 and CRS EPSG:26912 at 1:100000; USGS GNIS towns and NHD rivers/lakes in place of Natural Earth 10m (no town within 100 km of the range); licence/attribution record; authorising the ~85 MB USGS fetch for local runs | owner | open (reply on #500; recipe is parameterised) |
| #496 native GUI click-through of [#514](https://github.com/johnymontana/better-cartography/pull/514) (click-by-click in the PR body, "Native check") | whoever checks on an idle Mac with Accessibility granted | owed: not run 2026-10-14, the orchestrating process lacks Accessibility permission |
| #41 native check of [#517](https://github.com/johnymontana/better-cartography/pull/517) | automated probe | probe passed 2026-10-14 on main `a2fd470` (comment on #41); GUI steps in the PR body not run |
| #42 network-denied probes of [#539](https://github.com/johnymontana/better-cartography/pull/539) | automated probe | passed 2026-10-14 on main `a2fd470` (comment on #42) |
| #324 GUI click-through of [#536](https://github.com/johnymontana/better-cartography/pull/536) (PR body) | whoever checks on an idle Mac with Accessibility granted | owed: same Accessibility gap |
| [#556](https://github.com/johnymontana/better-cartography/issues/556) whether user-stated constraints and runner host context need approval under the policy gate (blocks #323's remainder with #554) | owner | open |
| #325 ruling on the terrain-render hook (blocks the rest of #325) | owner | open |
| [#509](https://github.com/johnymontana/better-cartography/issues/509) measurements for the coordinator (#325) and thermal input ([#562](https://github.com/johnymontana/better-cartography/issues/562)) | owner / named hardware | open |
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
- 24 of 201 rows are `implemented` (see the capability matrix): the registry, policy,
  context, constraint, identity/revision, eval and lock/layer-tree inspection rows.
  148 are still `pending-adapter`, so the document, data, style, label, Terrain v1, export
  and model adapters are not built. The manifest records what exists; it is not evidence
  of agent coverage.
- The app's "Settings…" menu item has no action. The settings rows that exist are the tile
  cache directory, package location and terrain authoring permission the engine exposes.
  Agent and model settings do not exist yet: `model.provider.list` (#41) and
  `model.profile.get`/`model.profile.set` (#42) are reserved rows with no bindings, and no
  setting turns the agent on or off.
- Selection is app state, not engine state: `host.selection.get` is reserved for #323's
  host context and `host.selection.set` is host-only. The canvas has no feature pick; its
  gestures are `view.extent.set` (pan, pinch, wheel) and, with the Labels tool on,
  `label.override.set` and `host.selection.set`.
- #41 (see its section under Model profiles): real-model qualification, repeated runs on
  an idle machine and named lower-memory hardware stay with #509, #325 and #48; no 16 GB
  machine was available, so #509's lower memory tier is unmet, not measured. The #502 tool
  suite for #499 experiment 1, model licensing and catalog (#42) and conversation storage
  (#324) are not done by #41. `LayerListProbeTool` is evidence scaffolding #502 replaces.
- #41's network-denied runs used `sandbox-exec` with `scripts/terrain-offline/launch.py`'s
  profile, not the launcher itself, which accepts only the M2 terrain QA bundle; launch.py's
  receipt (binary hash, bundle identity, argv) is therefore absent. #518 generalises the
  launcher for agent runs (#331, #50).

- Round 1 (2026-10-13) follow-ups, none blocking acceptance of the merged issues but each
  open: #519 manifest consent/types/reserved rows (from #321); #520 per-operation identity
  saves against autosave overlap and #521 document id and revision kept across revert of a
  pre-v5 package (from #496); #522 provider probe report, store checks and weak CartoAgent
  tests, and #518 network-denied launcher for agent runs (from #41); #523 Tetons fixture
  fetch hardening, tamper test, receipt and golden gating (from #500). #524 (merged,
  #525) fixed cache seeding. #529 (merged in round 2 as #531, `b3e4a50`; this text is from round 1): a race in the `carto-data` vector-mask
  cancel test hung the local CI of #516 for 96 minutes (it passed for #515 and #525). #528 (#526, faster local CI) merged in round 2 as `90e89f7`; it is not an M3 checklist item.
- Round 2–4 partial deliveries (the issues stay open; none is counted toward acceptance):
  - #497: the registry and cross-process journal (#533, #558) are merged; cross-process
    cancel is pending #563, and `job.registry.cancel/list/observe` stay `pending-adapter`.
  - #323: host context, selection grounding and constraints (#549) are merged; constraints
    across revert and the other open items are #554; whether constraints and runner host
    context need approval is the owner decision #556.
  - #502: the runtime tool bridge (#560) is merged; `DynamicProfile` wiring is #564/#329
    and the `model.*` rows are #559. The issue was reopened.
  - #325: the coordinator (#561) is merged; the owner ruling on the terrain-render hook is
    pending, thermal state is #562, warning-pressure races are #565, and 16 GB and
    latency measurements are #509.
- Round 2–4 follow-ups, all open unless noted: #541 resume of interrupted model downloads
  (from #42); #545 eval tasks referencing fixture-imported layers, #546 Natural Earth
  fixture pin and #553 eval fixture overwrite/host_context/approval checks (from #498);
  #551 overlap test naming (from #520, closed by #544) and #552 idempotency key through the
  FFI/CLI request builders (from #535); #555 stale approvals and policy SQL/pending bounds
  (from #322); #559, #564 (from #502); #562, #565 (from #325); #563 (from #497/#538); #566
  export cancel latency bound (from #532); #567 load-flaky render cache test, which failed
  the first run of the #557 train. Reviewer-filed; the attributions follow each issue's
  title.
- #500: the fixture pack is merged but its AOI, CRS, source substitution, licence record
  and fetch authorisation are unconfirmed by the owner (Human signoffs).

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

## Rounds 5–7 and Codex takeover — 2026-10-14 (#620)

This dated entry supersedes earlier rows still marked open or awaiting owner
decisions. It audits main `8cc37c1`; it does not claim new qualification. Exact
heads, merge commits, full receipts and GitHub comment URLs are preserved in
[620-rounds-5-7-receipts.json](m3/620-rounds-5-7-receipts.json).

| PRs in merge order | Scope | Tested merge / base / final tree |
|---|---|---|
| #569, #573 | Rounds 2–4 evidence and local-CI receipt correction | `4d1c65bb` / `1a1a8580` / `8ee7fc20b9bf39cfd5aa5f92e08801080a129303` |
| #570, #571, #572, #574, #580 | Resume implementation #541 (real measurement remains #576); launcher #518; manifest #519; eval #553; raster hang guard | `f477c110` / `a3f0d489` / `7d3c9dfa83fd0db114e01589aa7a876cf8a4209f` |
| #575, #581 | Engine change-sets, part of #44; terrain HTTP hang guard | `47190d70` / `c5c68116` / `7649fdcf182ec64042feb4c9d9b0c29272f11897` |
| #583, #584, #585, #586, #593 | Natural Earth #546; ordering/hang guards #567; pressure races #565; tool bridge #564 | `f77a8cd1` / `83603e52` / `218451b5bbd5f5981d681758d04680470e740ec3` |
| #587 | Journal reader/re-key #563; remote cancel remains refused | `23cec2a7` / `825529f4` / `c6d78100646996b0a30b756f64fdb8ca6ef3e1c2` |

The last main tree of the #580, #581, #593 and #587 trains was independently
checked against its receipt. The #569/#573 receipt is retained as reported by
GitHub; it was already indexed in the previous closeout. Engine change-sets are
on main as `b9815485`, with [evidence](m3/44-agent-changesets.md). #44 stays open
for #504 app undo, #578 revert hardening and #579 external effects. #502 retains
#329 runtime wiring and #559 model rows; #323 retains #554. Partly delivered
`blocked` issues do not make specific missing dependency work irrelevant.

At this checkpoint the manifest has **207 rows: 30 implemented, 148 pending-adapter,
22 host-only, 7 unavailable**. The handover PRs #594/#600/#601/#598/#597 are still
unmerged. #619's missing `recipe` fallback pin reproduces with a fresh engine in
both Swift and Xcode hosts. #601/#598/#597 must retain their unmet parent-issue
items (#610; #602/#603; #605 respectively); no automatic close implies acceptance.

### Owner rulings and unmet gates

The owner approved these in the takeover chat; issue comments record the rulings:

- [#556](https://github.com/johnymontana/better-cartography/issues/556#issuecomment-6171467435): trusted user-stated constraints need no second approval; runner host context uses a trusted session grant. Model-authored provenance is not proof of trust.
- [#325](https://github.com/johnymontana/better-cartography/issues/325#issuecomment-6171467921): terrain and preview work participate in shared scheduling. The provisional observe-only rule is not final M3 scope.
- [#595](https://github.com/johnymontana/better-cartography/issues/595#issuecomment-6171468444): column-set steps get snapshot-based selective revert, including manual-edit, lifetime, eviction and Save As checks.
- [#576](https://github.com/johnymontana/better-cartography/issues/576#issuecomment-6171468964) and [#500](https://github.com/johnymontana/better-cartography/issues/500#issuecomment-6171469508): approximately 4.5 GB Hugging Face and 85 MB USGS qualification downloads are authorized. The proposed Tetons AOI, EPSG:26912, 1:100,000 and GNIS/NHD substitution are approved; final golden cartographic acceptance is still owed.
- [#509](https://github.com/johnymontana/better-cartography/issues/509#issuecomment-6171470120): **actual 16 GB Apple Silicon qualification is UNMET**; no such machine is available. Continue all other work. A 64 GB machine or forced 16 GB scheduling profile cannot satisfy it, and #50 acceptance stays open.

The ≥100-task/three-real-run/≥95%-each gate (#511), critical suites (#510), skills
cartographer review (#46), visual qualification (#47), hardware/resource measures
(#509) and owner acceptance (#50) remain open. No mock, skip or implementation
completion waives those gates.

### Native computer-use checkpoint

Codex can inspect and operate the app; the previous Claude Accessibility limit
is not this session's blocker. Preliminary native evidence used the retained
local-CI Debug app from candidate `170cafb8d5d6ec07dbe81cec8b6744ecba340c92`, the
unmerged #594/#600/#601 integration. Executable SHA-256:
`6d4cdb24d63720f489f17416019d44682f38e4b8354e3973cadcd0f4226e199a`.
This is candidate evidence, not acceptance of an unmerged build.

File › New, Cmd-I import of 110m countries, Cmd-S to a temporary map,
Option-Shift-Cmd-S Save As and Shift-Cmd-S Duplicate were exercised through the
native UI. Window names and durable files agreed: A had its own id/revision 1,
B a new id with A as parent/revision 2, C another id with B as parent/revision 3.
A's identity remained unchanged. The Models window reported local profiles and
missing assets honestly; the known Apple-model selection defect remains #596.
Only copy identity paths are covered here. Full #496/#324 matrices, conversation
privacy controls and accepted-build repetitions remain owed.


## Rounds 8–9 close-out — 2026-10-14 (#630)

This entry supersedes prior rows still showing the handover PRs as unmerged.
Main `0c50f64a8350d018b94da6f08d0e795d74b2b901` is clean and its tree
`35f5cf64c0763728a0b7f2ca664713fc02a51a7f` equals the exact local CI train tree.
[Full heads, bases, ordered merges and receipts](m3/630-rounds-8-9-receipts.json)
record both rounds.

| Round | PRs in merge order | Tested merge / base / final tree |
|---|---|---|
| 8 | #594, #600, #601, #622, #621 | `56b9a1d1` / `8cc37c12` / `46ba925f5d27765d3d0435be83c165144cdf9842` |
| 9 | #598, #597, #624 | `b4d573b4` / `3dfa909e` / `35f5cf64c0763728a0b7f2ca664713fc02a51a7f` |

Round 8 passed 1,621 GPU-required engine tests and 156 app + 290 CartoAgent
checks. #619's missing `recipe` fallback pin was corrected in #622 with fresh
Swift/Xcode reproduction and structural manifest identity coverage. #545 was
closed by hand after #594 merged; #606's retained eval follow-up stays open.
Terrain adapters #601 and metrics #600 landed. #328 stays open for #610.

The round 8 workflow initially skipped the scene comparison because its train's
last parent was documentation-only. Before any merge, a separate exclusive
interleaved A/B check ran against the original main `8cc37c12` on the same tested
head; all four comparisons passed (+0.3%, −0.2%, +1.5%, +0.2%, limit +10%).
#623/#624 then fixed the runner/workflow to use the original main for the full
train. A real two-PR Git regression and negative control cover the previous skip.
No incomplete scene gate was accepted as CI evidence.

Round 9 passed 1,690 GPU-required engine tests, six existing skips plus doctests,
156 app and 290 CartoAgent tests, formatting, strict Clippy, schemas, infrastructure
checks, budgets and CLI renders/exports. Its corrected whole-train scene check
used original main `3dfa909e` and passed all four comparisons (+0.3%, −0.1%,
−1.7%, +0.3%). Both jobs ran and published an immutable snapshot after success.

Style/label adapters #598 now preserve nested validation paths; data adapters
#597 preserve the public `/columns` join target and exact scoped compensation,
including canonical destination columns and stable pinned-name order through
Undo. Mixed terrain/style/label/data regressions preserve the shared preparers
and inverse behavior. #327 stays open for #602/#603/#613/#614; #505 stays open
for #605. #326 implementation is split into #628 shared engine adapters and
#629 trusted native adapters; the parent remains open until both pass.

Current manifest: **211 operations: 126 implemented, 56 pending-adapter,
22 host-only, 7 unavailable**. Counts report dispatch coverage, not native/model
qualification or completion of parent issues.

### Approved work and qualification still in flight

- #556 exact trusted-user/context leases are reviewed in PR #625; production
  host call sites remain #329/#331. Model provenance still does not self-authorize.
- #595 snapshot column-set compensation is reviewed in PR #626, including
  distinct rows, nulls, Unicode, manual edits, eviction, Save As and Undo/Redo.
- #576's real Hugging Face cancellation and new-process SIGKILL resume both
  passed on Apple M3 Max, 64 GiB, macOS 27.0.1. PR #627 preserves byte ranges,
  timings, source/build hashes and catalog SHA-256. Its exact merge gate and
  #42/#541 task close-out still follow. The expected killed runner is not a
  passing test; both completed resume invocations are passing tests.
- Terrain/preview scheduling is approved M3 scope under #325; observe-only
  mirroring is insufficient. Thermal #562 and admission ordering #592 remain
  implementation work. #329 runner integration proceeds in parallel.

**Actual 16 GB Apple Silicon qualification remains UNMET:** the owner has no
such machine and explicitly directed all other work to continue. A forced
16 GB resource profile on this 64 GiB Mac is policy testing, not qualification.
#509 measurements, #511 three real ≥95% corpus runs, #510 critical suites,
#46 cartographer review, #47 visual collaboration, accepted-build native
click-through matrices and owner #50 acceptance remain open.

## Rounds 10–11 close-out — 2026-10-14 (#643)

This entry supersedes the prior in-flight rows for the merged issues. Main
`3485c85e99f126e2657312883f503b86a9429230` is clean; its tree
`f78d0533f1086d2ec3ca53bfa7a5a89bd69f1646` exactly equals the tested round 11
train. [Full heads, bases and ordered merge receipts](m3/643-rounds-10-11-receipts.json)
retain both rounds.

| Round | PRs in merge order | Tested merge / base / final tree | Tests passed |
|---|---|---|---|
| 10 | #625, #626, #627, #631 | `cf0dbb96` / `0c50f64a` / `5861442a7eaf61007cb2c072b7eb36af6bbe7375` |1,705 engine, 156 native, 290 Agent|
| 11 | #632, #634, #635, #638, #640 | `ebd5ecaf` / `d8cd9315` / `f78d0533f1086d2ec3ca53bfa7a5a89bd69f1646` |1,721 engine, 156 native, 312 Agent|

Both trains passed GPU-required engine tests (six retained skips plus doctests),
formatting, strict Clippy, schema/manifest and infrastructure checks, benchmark
budgets, app build/tests and CLI renders/exports. Their exclusive original-main
scene gates passed: round 10 −0.4%, −0.3%, −0.1%, +0.9%; round 11 +0.1%, +0.4%,
+0.4%, −0.4%, each below the +10% limit. Immutable build snapshots were published
only after both jobs passed. Each train merged in the recorded order and its
final main tree was verified against the receipt.

### Accepted changes and retained scope

- #556 exact trusted user/context leases and #595 snapshot-backed column-set
  compensation are merged and closed. Production caller adoption remains with
  #329/#331; model assertions do not authorize a request.
- #576 and #541 are closed after the real cancelled-download and distinct-process
  SIGKILL resume evidence merged. #42's remaining model qualification/UI gates
  stay open. The killed process is recorded as expected failure, not a test pass.
- #588 reference-sibling schema handling, #603 native style round trips and #613
  closed full-style validation are merged and closed. The #603 receipt includes
  actual computer-use inspector mutation, export, Save, Undo and reopen, retaining
  all seven variants, SQL/gradient/outline fields, manual overrides and assets.
  #327 still retains its other style/label follow-ups.
- #628 shared engine adapters are merged and closed. Current manifest has
  **212 operations: 157 implemented, 26 pending-adapter, 22 host-only, 7 unavailable**.
  This is dispatch coverage; native host integration remains #629/#326.
- #562 thermal policy and stale-notification protection are merged and closed.
  #325 stays open for actual production terrain/preview reservations under #639.
  #592 admission ordering and #329 runner/Stop integrity remain implementation
  work; passing policy tests is not physical hardware qualification.

### Owner authorization and unmet gates

The owner approved trusted explicit user constraints without redundant approval,
trusted runner context grants, actual terrain/preview participation in shared
resource scheduling, snapshot selective column-set revert, both qualification
downloads, and the Tetons AOI/CRS/scale baseline with public-domain USGS GNIS/NHD
substitution. Those approvals persist. Natural Earth was not used for Tetons
vectors. Baseline approval does not attest cartographic or real-agent acceptance.

**Actual 16 GB Apple Silicon qualification remains UNMET:** the owner confirmed
no such machine is available and directed all other implementation, testing and
merging to continue. A policy profile on this 64 GiB M3 Max is not a 16 GB measurement.
#509, #511 three real ≥95% corpus runs, #510 integrity suites, #46/#47 human
review and owner #50 acceptance remain open.

The new Tetons hardware reproduction under #523 records actual M3 Max chip and
Metal device, exact accepted binary/tree, all pinned USGS bytes, byte-exact vector
re-derivation and zero RGBA differences from the retained golden. CPU terrain
parity remains #513. A new native click-through is pending because computer-use
launch/routing timed out; the earlier #603 native receipt remains valid.

## Round 12 — exact integration and native resource checks (2026-10-14)

The tested order was #641 → #642 → #646 → #657 → #645 → #647 → #651.
Successful local CI tested `d035b258f6571b54daca828ed33a10fb33f92d86` against base `3485c85e99f126e2657312883f503b86a9429230`.
After ordered GitHub merges, main `27ba40f95ebae7c96a48b34328b3604ad00afb17` was fetched and verified to have
the exact tested tree `5f9444c335d87ae4d9f9d83ea25f8f506888b4ff`; the primary checkout was clean.

| PR | Tested head | GitHub merge |
|---|---|---|
| #641 | `8afdc36487af547c9c74c6a67b194fe3df97dd73` | `066efc824a06bc31f24e213c23aa33d4e5b6fa9e` |
| #642 | `20a0f304d86d5464dad779ede85984829f2f433b` | `8fccde651b31510425b84a051952a0527dae7c67` |
| #646 | `86ef742c39563b767710ca1ba2ad275919e44e9c` | `adb1ea46a4472d98c6e080582eba601c42ee125f` |
| #657 | `d31f9d86da062b6f98433856e92cd34349c3d6c5` | `399ad1ea0decaaffa6e3c6f5c1ee65952fa37f85` |
| #645 | `ae48c729424078b6ad58f6c83e960e92a3e93413` | `e9a0edcee574be25fd1b4c789db43be97926069f` |
| #647 | `1290a24fce67dc7f6fde58a5ce0b11a87b99baed` | `5018a9a5f505518895f17042a8257e5daeb39d23` |
| #651 | `af205353ce85fc0e6d76afcd69d88ae026bab7f7` | `27ba40f95ebae7c96a48b34328b3604ad00afb17` |

All **1,752 engine tests** passed with GPU required, with six retained skips and
two ignored doctests. **163 native +343 CartoAgent tests** passed. Strict format,
workspace Clippy, schema/manifest/deployment/local-only guards, 114 infrastructure
tests, benchmark budgets, CLI smoke renders and export passed. Scene A/B deltas
were **+0.5%, +0.1%, +1.3%, −0.4%**, each below +10%; no flaky retry pass was
reported. The initial run failed because two new replacement regressions used a
registration ticket instead of its handle; those fixtures were corrected and the
whole train rerun before merging.

Integration review preserved checked document replacement, resource lifetime
guards and admission snapshots. A rejected replacement preserves the current
preview refusal; successful replacement invalidates old frame completion at the
common locked engine boundary, including all six invoke routes and same-UUID
package reopen. The corresponding actual regressions passed in this train.

On the actual 64 GiB M3 Max, computer use observed the accepted app's explicit
preview refusal, Retry preserving it, and vector drawing/no refusal banner in a
fresh recovery-fixture process. App name **Better Cartography** and bundle ID
**com.bettercartography.app** are preserved for subsequent checks, as the owner
requested. The DEBUG fixture changes declared resource policy only; production
code is identical to the successful build. This is a functional check, not
same-process or physical-16-GB qualification.

The real Tetons package opened through File > Open. Zoom to Fit drew its vectors,
but Relief remained white and `Rendering final relief` for several minutes.
[#659](https://github.com/johnymontana/better-cartography/issues/659) retains the
failed native gate and process sample. Static diagnosis identifies per-cell
sampling reservation callbacks as a source of amplification; the fix and native
rerun remain pending. Undoing only the test view change cleared its edited title;
closing that clean test document reduced its owned process CPU to 0.3%. Existing
restored documents were left untouched.

#639/#325 native acceptance remains open for #659. #629/#326 remains open for
production #329/#44 integration and remaining running-app checks. #44 revocable
commit/issuance controls, #579 private/external staging, #45 chat and #331 headless
runner work continue. Actual-model corpus/critical suites, recorded model runs
and human review remain required. **Physical 16 GB qualification remains UNMET**;
the owner directed continuing all other work without waiver or extrapolation.

Structured evidence: [`m3/660-round-12-receipts.json`](m3/660-round-12-receipts.json),
[`m3/660-native-resource-observations.json`](m3/660-native-resource-observations.json),
and [`m3/660-round-12-closeout.md`](m3/660-round-12-closeout.md).

## Round 13 — terrain callbacks and exact native evidence (2026-10-14, #667)

The order **#661 → #663 → #665** passed local CI merge
`ec69020deed41e3a07f6ff41cebef5c2bc8ce232` against main
`76b42e9c76f06789adfd9ce86819e7767e6f9bfd`. Ordered GitHub merges produced clean
main `25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a`; remote and local trees both equal
**`1cb28400e239df8e1bd68302a501cd4cc6945554`**, the exact tested tree.

| PR | Pinned tested head | GitHub merge |
|---|---|---|
| #661 | `3b6d7abdf7e185533e1c8ac60e6d3ae2369a02bd` | `fd1e9c426a62eff48e2687491e2603ca393f2f45` |
| #663 | `a80cb2e7c894e575c1aaa45d6a96f497d512a436` | `d669bc1b366103c51170a594bf3a5b0f63f9db2d` |
| #665 | `81a6df052bcee4e62d8c60c50d5d371cc22359dc` | `25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a` |

All **1,756 engine tests**, **164 native +343 Agent tests** and 114 infrastructure
tests passed. Six retained engine skips and two ignored doctests are unchanged.
Strict format/Clippy, deployment, local-only, schema/manifest completeness,
required GPU paths, benchmark budgets, CLI renders and exports passed. Scene
A/B deltas **+0.3%, +0.0%, −0.5%, −0.6%** passed the +10% gate.

The initial train also passed, but main advanced through brand-only #658/#664
before merging. The merge guard refused before any M3 merge. Every step reran
against updated main; both logs/hashes and the ordered merge receipt are retained.
There was no failed-test retry in round 13. Intervening commits changed no runtime,
app identity or CI workflow. #660 round12 close-out, #659 terrain callback repair
and #662 timer-fixture repair are now merged and closed.

#659 reuses physically guarded cubic sampler storage across provider windows and
avoids idle canvas receipt callbacks. An independent analytical-plane regression
uses eight host callbacks for 1,024 samples; the old-source negative control uses
1,031 and fails that regression. Numeric loops/tap limits and terrain quality
remain unchanged. #662 extends only the test observation deadline beyond the
existing production five-second fallback and actor/GCD delivery; production
policy/timing is unchanged.

Actual computer use ran the source-qualified frozen Debug app at
`7aa1aba12a67d6aa75f69ed73d9c11c03105323a`, tree
`f751d5f356d40ce38b5fc8a661518e9016d7cfc8` on the actual 64 GiB M3 Max.
**Better Cartography / `com.bettercartography.app` are preserved.** The exact 30 m
Tetons relief reached visible Final; first observation was 132.076 s after opening,
an upper bound, with exact completion time unmeasured. Pan, Zoom to Fit and window
resize retained prior compatible relief while updating. Undo cleared the owned
fixture's edited state; closing it reduced its process to idle. Restored user
documents remained untouched. The refusal-profile vector check showed an
explicit banner; Retry preserved the same-budget refusal. The same vector package
rendered without a banner in a separate recovered-profile process.

This resolves #659's functional native failure. It does **not** qualify formal
p95/latency, actual model/terrain coexistence, an actual Agent Stop, or in-process
capacity recovery. The sampled screenshot displayed Final while accessibility
text still said Rendering; both observations remain in the receipt without an
inferred cause. #639/#325 and #629/#326 remain open for production runner/control
integration and remaining actual model/native gates. #44/#579/#329/#45/#331/#506
implementation continues. #666 adds actual verified-tool-result assertions before
read-only query corpus qualification; unchanged initial fixture state is not
proof of a performed inspection.

#42 is currently closed on GitHub; that store delivery does not satisfy #509/#511
model qualification. Owner constraints/context/terrain scheduling/selective revert
and download/Tetons approvals persist. **Actual 16 GB qualification remains UNMET**,
with no waiver or extrapolation. #510 integrity, #511 real corpus runs, #46/#47
human checks and #50 owner acceptance remain open.

Structured evidence: [`m3/667-round-13-receipts.json`](m3/667-round-13-receipts.json),
[`m3/659-native-observations.json`](m3/659-native-observations.json),
[`m3/659-native-capacity-recovery.md`](m3/659-native-capacity-recovery.md),
and [`m3/662-admission-test-deadline.md`](m3/662-admission-test-deadline.md).

## Owner-approved M3 preview / M3.1 split (2026-10-14, #671)

The owner approved **M3 Interactive Agent Preview → M3.1 Full Agent → M3.5 Terrain v2
→ M4**, keeping the later roadmap unchanged. M3 acceptance is #670. The original
full-agent #50 and 56 unfinished full-scope issues move to the owner's milestone14;
all original tasks, acceptance and evidence remain open. Eleven existing issues
remain for preview foundations/closeout; #670/#671/#672 track preview acceptance,
reconciliation and the controlled scope guard. Closed foundational issues retain
historical milestone placement. See the [audited mapping](m3/671-milestone-mapping.json).

The minimum app uses one actual selected local model, per-document Chat, bounded
map/layer/style/view inspections and simple reversible edits, truthful activity/results,
clarification/approval when required, immediate Stop, native Undo/Redo/dirty/schema/canvas
updates, normal user Save/reopen and two-document isolation. Prepared work/inference
never spans a live History transaction. Tool filtering also has authoritative engine
scope checks (#672); incomplete nested/native/file/data/terrain/render automation stays
unavailable. Existing active constraints with unfinished enforcement refuse preview
mutations rather than being ignored; inspection remains available.

Current integration is unfinished: #669's corrected run-control foundation awaits exact
CI, #579 supplies lifecycle/physical job ownership, #637 requires actual controlled
binding integration, #504 supplies native history/state, and #45 is a preserved Chat
branch. Existing foundation tests and provider spikes do not establish a working final
Chat build. Preview acceptance requires exact current-main local CI, meaningful integrity
regressions, actual local-model app execution, a ten-turn session and computer-use receipts
on the delivered app. App name **Better Cartography** and bundle **com.bettercartography.app**
remain unchanged. #596 makes a system-local profile selectable; verified explicitly selected
MLX profiles are also valid. #633 protects finite shared view extents.

M3.1 retains complete capabilities/native automation, proposals/variants/constraints editor,
visual collaboration, skills, command bar/expanded accessibility, Shortcuts, headless/corpus,
critical integrity qualification, three real-model runs, performance/profile comparisons
and human full-agent acceptance. **Actual 16 GB qualification remains UNMET** under #509,
with no waiver or extrapolation; no such machine is available. Prior policy/context/resource/
selective-revert approvals, qualification downloads and Tetons baseline remain valid.
This scope receipt is not an implementation or acceptance pass.


## Round 14 — interactive preview foundations (2026-10-14, #678)

The full exact-current-main train #669 → #676 → #675 → #677 → #637 → #668 → #674
passed on `975fa0e455d0c78cf2320d44ac36543e6b5a7e6b`, base
`25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a`. Ordered GitHub merges reached main
`eed961083f95144b16607f38c59731b09abed8d1`, whose tree
`349b7b978980ccf896f6526b0150aa2a411eb3a5` equals the tested integration.
The primary checkout was clean and fast-forwarded to that commit.

All gates passed: 114 infrastructure tests, 1,869 GPU-required nextest engine tests
(six skipped), doc tests, strict Clippy/format/schema/manifest/deployment/local-only
checks, label/scene budgets, CLI smoke renders/export, bindings and app build,
165 native plus 415 CartoAgent Swift tests under xcodebuild. Both jobs ran; no retry
was needed. The opt-in live Hub interrupted-download qualification was explicitly
skipped in CartoAgent; this run adds no network qualification. The quiet-load wait
completed before benchmark measurement. Scene
comparisons +0.6%/−0.6%/+1.7%/+0.2% passed the +10% budget. Full pinned heads,
ordered merge SHAs, absolute budgets and source qualifications are in
[`m3/678-round-14-closeout.md`](m3/678-round-14-closeout.md) and
[`m3/678-round-14-receipts.json`](m3/678-round-14-receipts.json).

This corrects the preceding draft checkpoint: the controlled engine/Runner foundations
and scope split are now merged and CI qualified. Native Chat remains unfinished.
#44/#329/#579/#633 consuming native gates stay open. #672 was reopened after automatic
closure to preserve actual Chat scope acceptance. #504 owns native chronological
Undo/Redo/dirty/Save, #45 Chat and #596 model selection; #325/#639 actual model/resource
coexistence and #670 actual local-model ten-turn GUI checks remain pending. Existing
SDK-fake integrity regressions are engineering evidence, not real-model inference.

M3 is the Interactive Agent Preview under #670; all 56 deferred requirements remain
open in M3.1 milestone14 under #50. Actual 16 GB qualification is **UNMET**. App name
Better Cartography and bundle com.bettercartography.app stay unchanged. The active goal
continues through native implementation, exact integration CI and actual running-app
local-model tests to a built app the owner can test.

## Round 15 — Interactive Agent Preview (2026-10-14, #685)

The owner-approved narrowed preview is implemented and its built app is prepared for
hands-on testing. [Closeout/evidence matrix](m3/685-preview-closeout.md),
[exact train/merge/binary receipt](m3/685-preview-closeout.json) and
[user steps](releases/m3-preview.md) identify the current result. The full-agent
contract remains M3.1 #50; this does not grant full-agent or hardware qualification.

Train #679 → #680 → #681 → #684 passed exact-main CI on `da61db887d53be84e51389f96359b18af9b4c47f`,
base `eed961083f95144b16607f38c59731b09abed8d1`. Ordered merges ended at
`f9e4343a76f93fe97890242bc4e4b33e246e69d5`; GitHub and local main trees equal the
receipt `464000a41d70c6669caf98e5740a245899c718ac`. All 1,886 engine nextest tests,
219 native tests and 425 CartoAgent tests passed, plus the complete CI guards,
budgets, scene A/B and CLI smoke. Six ignored engine tests and the opt-in live-Hub
case remain explicitly skipped. There was no retry; benchmarks waited 60 s for quiet.

Actual running-app evidence indexes 18 FoundationModels-started runs plus a separate
pre-inference Stop, exact app/model/OS/hardware IDs, real failures/cancellation,
native history/Save/reopen/Save As, independent documents and terrain/canvas
coexistence. Earlier partial/failing native attempts remain identified in #596's
narrative. Stale CUA accessibility text was checked against rendered screenshots
and stored/package data rather than treated as a confirmed defect.

The app name/bundle remain Better Cartography / com.bettercartography.app.
M3.1 #682 retains observed model-quality limitations and #683 explicitly preserves
#497's original cross-process cancellation acceptance. Actual 16 GiB qualification
is **UNMET**; the 64GiB Mac supplies no substitute. #670 closes only after this
closeout's exact CI/merge and verified app handoff; historical full-agent acceptance
checkboxes are not checked by this preview.
