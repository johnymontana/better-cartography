# M3 Interactive Agent Preview — implementation and app handoff

The owner-approved preview is implemented under #670. Full Agent acceptance remains
M3.1 #50. This closeout records engineering and actual local-model smoke evidence;
the owner can now test the app. It does not claim full-agent semantic quality,
formal model/corpus qualification or unavailable hardware acceptance.

## Exact CI and merges

Full local CI passed `da61db887d53be84e51389f96359b18af9b4c47f`, base
`eed961083f95144b16607f38c59731b09abed8d1`, train #679 → #680 → #681 → #684.
GitHub merge order and every pinned head are in [the structured receipt](685-preview-closeout.json).
Final implementation main `f9e4343a76f93fe97890242bc4e4b33e246e69d5` has tree
`464000a41d70c6669caf98e5740a245899c718ac`, equal to the CI receipt and local checkout.
The documentation-only closeout's own exact CI/merge receipt is tracked on
[#685](https://github.com/johnymontana/better-cartography/issues/685).

All 1,886 engine nextest tests passed (six skipped), including the independent native
history/publication/ordering checks; doc tests (two ignored testkit examples), strict all-target Clippy, formatting,
schema/deployment/local-only/manifest/fixtures guards, label/scene budgets, interleaved
scene comparison and CLI render/export smoke passed. All 219 native app tests and 425
CartoAgent tests passed on that exact integration. The live-Hub interruption case
remains opt-in/skipped. No test or timing retry was needed. Timing waited 60 s for load
23.70; scene comparisons against base were −0.4%, +0.3%, −0.7%, −0.3%, within +10%.

## Current preview matrix

| Preview requirement | Evidence and retained limits |
|---|---|
| Core bound controls / Runner (#44/#329/#579) | CI14 corrected controls/staging/Runner and CI15 actual native integration. Native host guards and late outcomes remain Core-owned; Full Agent wrappers/automation are retained in M3.1. |
| Scoped tools (#672) | [Exact immutable scope](45-interactive-scope.md), shared Core guards and nested escape tests; actual terrain unavailable response with no revision change.36 inspect +9 bounded edits. Active/retained unqualified constraints make edits unavailable while inspection stays available. |
| Chat (#45) | [Native Chat evidence](45-native-chat.md),219 native tests, [18 actual model runs](596-preview-real-model-session.json) and [narrative](596-system-local-profile.md). No automatic model fallback or reopening mutations. |
| Native history (#504) | Actual engine receipts, AppKit chronology/groups/queued Undo, Save As/replacement/dirty tests plus actual manual→Agent Undo/Redo, Save/reopen and separate documents. |
| Selectable local model (#596) | Explicit profile persistence, real missing-profile refusal, actual System inference and native profile success/failure Stop tests. No qualified-default/MLX/corpus claim. |
| View bounds (#633) | Shared finite extent guards and native invalid-extent regressions; actual fit/pan/scroll. |
| Job foundation (#497) | Registry/status and cross-process journal foundation. Original foreign-process CLI cancellation is explicitly retained, unchanged, in M3.1 #683. |
| Scheduling (#325/#639) | Shared production Core/coordinator hooks, existing #659 Final/refusal/recovery evidence and real Metal tests; current actual model inspection with terrain/canvas pan/scroll/fit and Close while another map remains responsive. No new Final/latency/stress qualification. |
| Status closeout (#678/#685) | CI14 receipt/documentation in #679; this checkpoint preserves earlier rows and adds the current preview result. |

## Actual local-model session and binaries

[The indexed session](596-preview-real-model-session.json) matches four owned raw
SQLite backups, 195 events and 122 payloads: 120 nontruncated hashes verified and
two truncated registry payloads retained. There are 19 unique
stored runs: 18 actual FoundationModels-started runs and one separate pre-inference
Stop. A has 11 actual turns across reopen/build transition. Four actual runs used
source `7878cc8d`; 14 used final source `ebf15c1d`. The final app source tree
`f6a3bb03505e324bf490759f86d1d4839cbfe6f2` and engine tree
`095d46a323c52f1c9dfb1c4dc8d53b9e565732ec` exactly match the CI integration.
The actual model assets, OS 27.0.1/build 26A434 and M3 Max 64 GiB hardware are recorded.

The session demonstrates normal inspection/simple edits, selection, manual editing
while preparing, actual provider Stop and fresh continuation, invalid-opacity
schema failure/no mutation/recovery, unavailable terrain, canvas/inspectors,
chronological manual/Agent Undo/Redo, normal Save/reopen, Save As and two-document
isolation. Screenshots and actual package/store data were checked where CUA's
accessibility text was stale/truncated; no unconfirmed header patch was added.

The session now records SHA-256 for both launcher and actual Swift debug dylib.
The delivered CI-built app's launcher/dylib/Info and generated engine package hashes
are in [the closeout receipt](685-preview-closeout.json). CI products were copied
only after both jobs completed. The local handoff app was ad-hoc re-signed and passed
`codesign --verify --deep --strict`; the initial copied CI-product signature failed
before this signing step. No source/Info/name/bundle changes were made for delivery.

## App and follow-up

The built app and public Tetons sample are under the main checkout's ignored
`app/build/M3-Interactive-Preview-464000a4/`. The app uses normal production model/
conversation locations; DEBUG temporary QA overrides used for qualification are
absent. Name **Better Cartography**, bundle **com.bettercartography.app**.
[User steps](../releases/m3-preview.md) describe explicit model choice and test prompts.

M3.1 #682 retains observed long-form/compound-goal quality issues; #683 retains
foreign-process cancellation. Full capabilities, proposals/variants, visual/skills,
headless/corpus, Shortcuts, formal model/performance/privacy/human gates remain in
[the retained full-agent record](../m3.1-status.md). Actual 16 GiB qualification is
**UNMET**. The 64 GiB smoke evidence supplies no waiver or extrapolation.

The normal-store handoff copy is signature-verified. Its separate launch check was
left to the owner while the Mac was actively in use; computer-use inference evidence
above comes from the isolated-store app with exactly the same app/engine source.
No normal-store inference or extra performance result is inferred from signing.
