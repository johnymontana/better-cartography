# Integrated document journey — review v0.1

Date: 2026-10-15 · Tracker: #698 · Status: **Draft interaction review; executable fixture, not production implementation.**

The founder accepted the cross-workflow review and requested this integrated review. This package connects the five existing drafts through one document model, rather than copying their independent state/history stores. It addresses XW-01 and demonstrates portions of XW-02–XW-06 and XW-11 from the [consistency review](698-cross-workflow-review.md). It does not close those findings' native/engine acceptance.

## Open the review

[Download the interactive HTML](../../../design/integrated-v0.1/prototype.html) and open it locally. [Scenario board](../../../design/integrated-v0.1/scenarios.png) summarizes the handoffs. [Instructions](../../../design/integrated-v0.1/README.md) describe controls and test reproduction.

All sources, map geometry, operation outcomes and model responses are fictional. The SVG map is illustrative; no geographic calculation, real provider or inference runs. The scenario models the future combined experience across M4/M5/M5.5. It neither changes milestone order nor enables unavailable tools in the M3 preview.

Reviewed main remains `309747ffff55a3fb44821b1ade03ee5d45ea2989`; prior package versions are pinned in [the registry](../package-registry.json). Production ownership remains with the existing issues named below. No domain implementation is added to the app.

## The integrated contract

| Object | Fixture identity / behavior | Handoff preserved |
|---|---|---|
| Document | Alpine or Coastal, each with an incarnation and revision | Jobs never move when the user switches documents |
| Source snapshot | trails-v1, boundary-v1, facilities-v1; later v2 snapshots | New source versions do not delete archived source metadata |
| Derived result | Unique result ID, parent snapshot IDs, source version and recipe | Analysis uses sources, not edited artwork |
| Representation | Result ID / frame-1 / art-1, separate Y/width override | Drawing changes do not modify recipe or source records |
| History entry | Before-state for one committed fixture operation | Acquisition, analysis, artwork, refresh and legend edits use one history |
| Job | Stable fixture ID, owner incarnation, base revision, operation and stage | Stale/stop/failure checks precede publication |
| Saved fixture | Serialized document data/revision in memory only | Reopen creates new incarnation, no pending job resumes |

These are temporary fixture structures, not a proposed replacement for Rust types, schema, command history, assets or jobs. Whole-object snapshots in JavaScript are not a scalable production implementation. Use the existing shared engine contracts.

## Walkthrough and expected observations

### IR-01 — Acquire sources as one group

Start on Acquire. The plan names three fictional source roles, valley-A scope, unknown estimates, external area transmission and no project upload/paid effect. Acquire reviewed plan represents explicit authorization of that shown fixture plan; Advance simulation completes validation and automatically publishes a complete group in one history entry. No redundant Add confirmation appears.

Deny produces no request or document mutation. Offline prevents starting acquisition; switching offline during a pending acquisition makes its simulated completion fail without an import. A Partial acquisition condition stages a subset with nothing published until Keep incomplete subset. Its snapshot IDs include a partial suffix, its coverage remains incomplete, and analysis stays blocked. Undo removes the kept subset as one operation. This is deliberately conservative and does not simulate independently sufficient partial geometry for a smaller approved region.

### IR-02 — Analyze authoritative acquired data

Analyze offers a 500 m projected-metre recipe with optional park clipping and a covers predicate. The default is park clipping; users can choose before preparation. Source IDs/versions are captured into the result. In this compact review, counts and actual geometries are not computed; detailed numeric semantics remain in #702's package.

Prepare result starts staged work. Rename the legend while it is pending: completing the old job reports stale work and cannot publish. Discard obsolete work, prepare again, advance, and Add new derived result. The manual legend name remains. The publication creates one result with a unique identity, recipe, parent source IDs and a base representation. Undo removes that result without reversing the prior legend edit.

Invalid geometry blocks preparation; it is never repaired implicitly. The Job failure condition produces a failed job without a new output. Recovery clears the job and starts from current input state rather than replaying a previously committed side effect.

### IR-03 — Refine artwork, then collaborate

Choose Refine artwork. Manual nudge changes the selected representation's Y by 10 fixture points. Its underlying source snapshot IDs and analysis recipe stay unchanged. Prepare assistant proposal creates an unapplied curve/width alternative.

While it prepares, use the toolbar's Nudge selected artwork. The old proposal becomes stale on completion and cannot apply. Discard, prepare again and advance. Apply proposal moves the current representation by −20 pt and sets its inner stroke to 2.5 pt; its casing retains the shown offset relationship. This single history entry can be undone without removing the preceding manual nudge or analysis output. Redo restores it.

The assistant is scripted and the curve is schematic. The narrower path/handle prototype under #703 remains the detailed pointer-editing review; this integrated fixture intentionally uses a numeric nudge action to test identity/history handoffs. The fixed manual label stays intact. No claim of computed label collision avoidance or better cartography is made.

### IR-04 — Refresh sources without replacing manual design

Preview source refresh stages an incoming version. Accept source update only updates the active source pointers and archives new metadata alongside old snapshots. Existing results still reference v1 and are marked stale when current sources are v2. Their last successful materialization and artwork overrides remain visible.

The review deliberately does not auto-replace the derived layer. Go to Analyze and prepare against v2. Add new derived result creates a separate result with fresh base artwork beside the older edited one. The old result retains its ID, v1 parents and manual curve; the new result references v2. Layer selection lets the user inspect either.

This conservative coexistence is a safe fallback, not a full reconciliation algorithm. Compatible automatic override transfer, feature matching, split/merge conflicts, explicit keep-local/use-incoming choices and asset cleanup still require #360/#432/#62 implementation and further UX review. No old override is copied merely because result row numbers or names match. Undoing the new result leaves the old design; undoing the source refresh restores prior active sources through ordinary history order.

### IR-05 — Save/reopen and offline inspection

Save fixture snapshot serializes current document data and revision into memory. It is explicitly **not a disk save or NSDocument persistence test**. Reopen saved snapshot constructs a fresh incarnation, restores source archive/results/recipe/representation state and excludes pending jobs. Session history resets in this fixture. This demonstrates no automatic execution resumption, not a decision about changing existing native Undo persistence.

With Offline enabled, current fixture data and representation edits remain available. Source acquisition/refresh is disabled. Inspect lineage says complete fixture coverage only for valley-A, or incomplete/absent sources; it explicitly disclaims real offline qualification. No network-denied render/export, projection resources, cache eviction or portable package is tested here.

If the local model is unavailable, assistant proposals are disabled but acquisition/analysis manual controls and manual artwork editing remain usable according to their other prerequisites. Offline and model-unavailable states are independent.

### IR-06 — Two documents and delayed cancellation

Start an acquisition in Alpine, switch to Coastal: no Alpine job, result or history appears there. Switch back to see the original job. Stop job enters Stopping, disables publication, and preserves earlier committed work. Advance simulation acknowledges cancellation without committing the pending output. No physical sleep/network task is involved; this is a manually stepped asynchronous-state demonstration.

The source/derived/proposal job captures a document incarnation and revision. Reopen replaces the incarnation and removes pending work. The fixture does not retain real callbacks or test thread races, same-UUID replacement in the native host, or a document-close commit race; those need existing native/engine lifecycle tests.

## Results of the integrated review

| Finding | What is now demonstrated | What remains |
|---|---|---|
| XW-01 handoffs | One source archive → derived recipe → representation chain | Actual schema/asset/engine round trips |
| XW-02 action timing | Authorized complete acquisition auto-publishes; proposal/result review remains explicit | Native wording and policy integration |
| XW-03 staleness | Manual revisions block old jobs, new run preserves prior edits | Dependency-aware revalidation instead of whole-document conservatism |
| XW-04 Stop | Visible Stopping then acknowledgment; no pending publication | Real worker cancellation, partial external effects and atomic races |
| XW-05 Undo | One history across all domain commits with Undo/Redo | Existing production commands, asset retention and selective compensation |
| XW-06 scope | Source/result/representation IDs and parents inspectable | Full semantic selection, frames, mixed and protected targets |
| XW-11 refresh | Old snapshots/results/design retained; new result added beside old | Compatible reconciliation, conflicts and retention policy |
| XW-07/08/10 native UI | Dirty legend text is not rewritten by unrelated renders | Compact native panels, field commit rules, focus, VoiceOver and contrast |
| XW-09 citations | This review adds IR-01…IR-06 under its own path/version | Approval records still need exact accepted revision |
| XW-12 broad product | One bounded connected cartographic journey | Full illustration/type/layout/export/migration coverage |

## Acceptance evidence and boundaries

The included jsdom test runs the connected journey, not only isolated button handlers. It asserts:

- One acquisition history entry and explicit parent source IDs.
- Stale analysis after a legend edit; rerun retains the legend.
- Manual artwork edits during proposal preparation; proposal Undo restores the latest manual baseline.
- Refresh retains archived v1 and v2 records and old edited result identity/geometry.
- A new derived result uses v2; Undo/Redo preserves the v1 design beside it.
- Saved snapshot restoration retains both results, creates a new incarnation and resumes no job.
- Offline/manual work, model unavailability, partial source blocking, delayed Stop, denial, failure, invalid geometry and two-document isolation.

All assertions passed. The scenario board was rendered and visually inspected. No browser-render screenshot, actual model, provider, geoprocessing, native input/accessibility, production persistence, performance or full repository CI is claimed. Saved fixture data disappears on page reload because it is only in memory. User-facing controls state this limitation.

## Decisions and next native handoff

Recommended refresh default is keep the previous useful result and its manual design until a compatible replacement is explicitly reviewed. When reconciliation is unavailable, add a separately identified result rather than destructive replacement or implicit override transfer. Existing #360/#432/#62 requirements remain intact; coexistence is not a waiver of those requirements.

The integrated fixture is ready for founder review of the handoffs and shared state vocabulary. The next bounded engineering-facing step is a native shell/input feasibility review on the actual app: panel routing, field drafts, document selection, Undo ownership, two-window behavior and accessibility. Only then turn accepted design deltas into narrowly scoped work under existing owners. Continue current milestone execution; future domain workflows here are not prerequisites for unrelated approved implementation.

Ownership: #51/#336/#359 for source acquisition/assets; #432/#443/#444/#445 for derived results; #366/#367/#62 for representation/history; #323/#330/#501/#508 for collaborative scope and proposals; #699/#507 for shell/input proof. This review edits only #698's design foundation material, without changing any engineering issue, milestone, production implementation or release gate.
