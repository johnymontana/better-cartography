# Cross-workflow design review — v0.1

Date: 2026-10-15 · Tracker: #698 · Status: **Review findings and proposed normalization; not implementation approval.**

## Assessment

The five packages establish a coherent direction: a canvas-centered native editor, an optional local assistant, inspectable scope, preserved sources/manual work, and shared undoable commands. They are useful inputs to implementation planning. They are not yet a complete, validated application experience or a substitute for the existing engine/native requirements.

The founder has repeatedly responded positively and requested continuation. Record that as acceptance of the prototype direction and authorization to develop it further. Do not repeatedly ask whether design work may proceed. Detailed geometry, persistence, accessibility and state contracts still require explicit review evidence before being labeled approved; neither an open nor merged documentation PR proves implementation acceptance.

The greatest remaining gap is integration, not another isolated happy-path mockup: source snapshot → derived result → representation edit → source refresh must preserve identity, provenance, manual work and coherent Undo in one document. Full Illustrator-replacement coverage also extends well beyond this selected trail workflow.

## Review baseline and navigation

[Package registry](../package-registry.json) pins each reviewed PR head, spec and prototype. All six PRs were open and unmerged at inspection. Main audit baseline: `309747ffff55a3fb44821b1ade03ee5d45ea2989`. This review compares the authored specifications, prototype source and recorded fixture-test evidence; it does not independently qualify production implementation.

| Package | PR | Evidence available | Material gaps |
|---|---|---|---|
| Foundation | [#704](https://github.com/johnymontana/better-cartography/pull/704) | Principles, templates, ownership and status rules | Registry/requirement naming needed normalization |
| Shell #699 | [#705](https://github.com/johnymontana/better-cartography/pull/705) | Source audit; compact/large drawings; panel and document fixture | Actual 800×500 layout, native focus, menus, text Undo and accessibility |
| Collaboration #700 | [#707](https://github.com/johnymontana/better-cartography/pull/707) | Direct/proposal/clarify paths; stale/partial/revert fixture | Async stop/races, real staging, dependency-aware revert, same-UUID replacement |
| Catalog #701 | [#708](https://github.com/johnymontana/better-cartography/pull/708) | Source/plan/job/provenance fixture; M4 owner mapping | Real metadata, geometry AOI, side-by-side comparison, refresh and offline qualification |
| Geoprocessing #702 | [#710](https://github.com/johnymontana/better-cartography/pull/710) | Recipe, clip revision, failure/empty/stale fixture | Computed geography, frozen tolerances, actual result lineage/refresh |
| Vector #703 | [#711](https://github.com/johnymontana/better-cartography/pull/711) | Editable SVG handles, gesture Undo, scripted proposal | Native hit testing/snapping; full paths/styles/text; source-refresh reconciliation |

## Findings, severity and recommended disposition

Severity here determines design follow-up order. It does not create a new global release gate or override milestone acceptance.

| Finding | Impact | Recommendation | Owner / evidence needed |
|---|---|---|---|
| XW-01 — Workflow handoffs are separate fixtures | No proof that identity, selection, lineage or undo survive crossing workflows | Build one bounded integrated fixture using one document and explicit snapshots/results/representation IDs | #698 coordination; #701–#703 design; #51/#432/#62 engineering |
| XW-02 — Action/confirmation timing differs | A coding agent could copy extra review buttons everywhere or auto-apply a subjective change | Use the action matrix below; label simulation controls as review-only | #700 shared contract, #701/#702 domain surfaces |
| XW-03 — Staleness rules are more conservative in fixtures than intended engine semantics | Unnecessary reruns or, worse, updating a revision token without validating dependent data | Standardize captured scope and explicit revalidation; never silently rebase an old proposal | #323/#330/#501/#336/#432 |
| XW-04 — Stop is synchronous in demos | UI cannot yet show stopping, in-flight effects, closed-document races or unknown external outcomes accurately | Add a delayed-operation fixture and native race scenarios; retain existing no-future-commit contract | #700/#329/#336 and domain owners |
| XW-05 — Undo is modeled independently in each prototype | Separate toy stacks could conceal integration and ownership errors | Integrated fixture must have one document history; production uses existing shared Commands only | #44/#330/#432/#367 |
| XW-06 — Selection terminology is uneven | Layer, source feature, derived feature, artwork, segment and node can be confused | Adopt the target breadcrumb and object-state vocabulary below | #699/#323/#367/#62 |
| XW-07 — Compact behavior diverges between drawing and HTML | Stacked demo panels do not prove minimum-window usability | Treat #699 native geometry as proposed contract; test compact transitions on Mac, not phone HTML | #699/#507/#52 |
| XW-08 — Numeric fields and text draft preservation are not fully simulated | Re-rendered fixtures can overwrite uncommitted field drafts; text Undo is not tested | Specify dirty-field behavior and validate native responder chain before copying interactions | #699/#507/#63 |
| XW-09 — Requirement IDs overlap or use different widths | Bare IDs can refer to different text in foundation and review docs | Use composite citations with path + exact commit + local ID; preserve existing IDs and publish mappings | #698; registry in this update |
| XW-10 — Appearance/accessibility coverage is uneven | Shell theme toggles do not prove downstream control contrast or native VoiceOver | Shared native component state sheet and a representative accessibility walkthrough | #699/#507 plus domain UI owners |
| XW-11 — Post-publication maintenance is mostly prose | Refresh/relink/offline failures could undermine the one-tool workflow | Prototype one source change through a derived result and edited representation, with keep-old/review paths | #701–#703, #360/#432/#62 |
| XW-12 — Full product coverage is larger than these five packages | A trail demo can be mistaken for complete Illustrator/QGIS replacement | Retain #365 coverage matrix and existing domain acceptance; prioritize missing user journeys rather than another full redesign | #365/#68/#391 and M5.5 #457 |

## Recommended shared action matrix

| Situation | Primary user action | Commit behavior |
|---|---|---|
| Clear supported reversible edit | Send request or direct control commit | Execute after normal scope/policy validation; no redundant proposal approval |
| Subjective/broad design change | Review proposal → Apply proposal | Stage first; commit selected validated change set coherently |
| Material ambiguity | Answer focused question | No mutation until intent and target are resolved |
| Fully disclosed acquisition with valid authorization | Acquire | May start and publish validated unchanged plan without a second routine confirmation |
| New external destination/cost/payload effect | Applicable scoped permission action | Bind authorization to exact effects; reuse only valid prior scope |
| Partial acquisition | Keep completed subset | Explicitly publish only independently valid subset, with incomplete coverage visible |
| Multi-step derived analysis prepared for review | Add derived result | Publish entire validated result atomically; not a rule forcing all analysis into approval dialogs |
| Direct pointer gesture | Release pointer | One validated command group; Escape/cancel commits nothing |
| Selective revert | Revert this agent change | New validated compensation; no blind overwrite of later manual work |

The catalog prototype's Allow → Start → Add sequence exposes boundaries for review, not a mandatory three-confirmation production flow. “Finish simulation,” fixture selectors and source-revision buttons never enter product UI. The geoprocessing workflow's explicit result review is intentional, not evidence that catalog publication and proposal acceptance should share one generic button.

## Scope, state and history vocabulary

Show a concise target breadcrumb: **Document → Layer → Source/derived feature or artwork → Frame/representation → Segment/node or appearance slot**, showing only relevant levels. Technical stable IDs, base revisions and full constraint provenance belong in expandable details. The user must always know whether a change affects source geography, a derived dataset, a representation or page artwork.

Use the following conceptual records; these are design concepts to map onto existing types, not a new competing schema or job framework:

- Context: document incarnation, source/target revisions, stable IDs, selection/filter/AOI snapshot, constraints and capability scope.
- Prepared work: immutable inputs/parameters, operation identity, output intent, dependencies, permission binding and staged resources.
- Effect record: requested, prepared, committed, failed, canceled, unknown effects with actual engine/job evidence.
- Result: source snapshot or derived recipe/lineage, representation origin, completeness/quality warnings and managed assets.

Selection changes never retarget work. Changing selection away and back is not proof that old context remains valid. Revalidation may permit unrelated edits to survive, but a newly validated staged result must reflect the current applicable context; #501's moved-base rejection remains intact. A conservative fixture rerun is not a production dependency-analysis algorithm.

Use Ready → Preparing/Queued/Running → Review or Applied, with separate Needs input, Stopping, Partial, Failed, Canceled, Stale and Unavailable states where appropriate. Do not flatten empty success into failure or partial into complete. Stop blocks future commits under the existing engine contract; already committed work and transmitted external requests remain visible. Async adapters report acknowledgment and actual atomic outcomes rather than promising rollback.

Ordinary Undo follows the latest document command. A gesture/proposal/derived-layer publication groups the appropriate edit, not an entire conversation or minutes of inference. Selective revert validates original operation dependencies without consuming later unrelated edits. Data acquisition Undo changes document references but does not recall network traffic. Source/undo retention cannot be delegated to disposable cache.

## Prototype deviations that must not become implementation rules

| Observed fixture behavior | Required production interpretation |
|---|---|
| Hard-coded provider names, dates, sizes and result counts | Fixture only; actual descriptor/job/result evidence required |
| Named projected CRS with no coordinates | Not a projection recommendation or numerical qualification |
| Separate in-memory histories and reload resets | Not document persistence or shared command implementation |
| Selection/model/test-condition switches discard pending fixture state | Not a substitute for real cancellation, resource cleanup or lifecycle policy |
| Rebuilding input fields on state render | Preserve valid dirty user input and explicit commit/cancel semantics in native controls |
| Synchronous pointer/Stop behavior | Not native latency, lost-event, race or accessibility qualification |
| SVG source reference stays fixed | Helpful illustration, not evidence of preserved GIS coordinates across save/export/refresh |
| Vector key events each create an edit | Native continuous nudge coalescing still needs a specified/tested grouping boundary |
| Light theme repeated in downstream HTML | Shared production semantic colors must cover all components and states |
| Prototype rejects any revision change | Production may revalidate compatible unrelated edits; never ignore relevant changes |

No browser-rendered screenshot or actual native walkthrough was recorded for these packages. The PNG boards are rendered drawings. Existing passing DOM tests are meaningful fixture checks but do not establish end-to-end app acceptance. This review does not re-label earlier evidence as more complete.

## One integrated review journey

Use a clearly labeled deterministic fixture before any real provider/model work. Target a future experience, respecting actual milestone availability in implementation.

| Step | User action | Required handoff and observable result |
|---|---|---|
| 1 | Open a document; choose a valley | Explicit document incarnation and AOI snapshot, unchanged selection on panel switches |
| 2 | Compare trail/facility/boundary sources | Coverage, source identity, known/unknown terms and estimates remain inspectable |
| 3 | Acquire a reviewed plan | One grouped import with pinned source snapshots, coverage and credits |
| 4 | Ask for a 500 m corridor and facilities count | Inputs refer to acquired authoritative features, not painted paths |
| 5 | Revise to clip inside the boundary | Explicit projected units and predicate; old preview invalidated |
| 6 | Rename legend while processing | Manual change survives rerun/publication; no stalled editing |
| 7 | Add derived result | Stable result IDs, recipe, lineage and one coherent Undo boundary |
| 8 | Select its representation and adjust a bend | Underlying derived geometry remains unchanged; frame-specific override recorded |
| 9 | Ask assistant to refine appearance; edit manually first | Proposal becomes stale; new proposal retains manual baseline |
| 10 | Apply proposal then Undo it | Manual bend and data result survive; only intended proposal group reverses |
| 11 | Refresh one upstream source | Keep last successful output; derived result stale; representation conflict is inspectable |
| 12 | Save/reopen; disconnect network | No automatic mutation resume; only prepared coverage/resources claim offline availability |

Add branches for missing model (manual workflow), permission denial, invalid geometry, partial acquisition, Stop during processing, locked target, a second document and same-UUID replacement. Do not simulate success for unimplemented production capabilities. A fixture can demonstrate interaction order, while actual numerical/source/native proof remains separately tracked.

## Full product gaps beyond this review

These packages do not yet describe every primary user journey. Existing engineering ownership remains authoritative:

- First run, opening/creating documents, model setup and capability discovery, including usable manual mode.
- Dense layer/group management, attributes, selection/filter behavior and persistent source/derived/artwork relationships.
- Terrain controls and retouching as part of the same workspace; current terrain acceptance remains in its existing milestones.
- General illustration creation, compound/boolean/offset operations, complete appearances, symbols, masks/effects and linked assets.
- Point/area/path text, font substitution, typography styles, multilingual editing and overset recovery.
- Pages/frames, map furniture, layout, color/proofing, attribution, preflight, print/PDF/export and migration reports.
- Save/Save As/recovery, missing dependencies, large-job resource refusal, conflict handling and keyboard/accessibility across all of the above.

These are design coverage gaps, not assertions that engineering issues are absent. Use #365's capability matrix and domain owners to decide bounded future design packages. Do not introduce a new milestone, recreate existing features as duplicate issues, or require this entire list before unrelated approved implementation can continue.

## Next work and handoff readiness

1. **Integrated fixture and shared state vocabulary:** implement the bounded journey above using one fixture document and history; distinguish scripted outcomes clearly. Owner #698 coordinates with #699–#703. Exit: one repeatable scenario plus stale/partial/stop branches, with source/derived/representation identity inspectable.
2. **Native shell/input feasibility slice:** validate panel sizing, field drafts, responder/Undo, document routing, accessibility and gesture behavior on a named Mac build. Preserve existing capabilities and exact CI policy. Exit: recorded native evidence or bounded discrepancies, not another browser claim.
3. **Refresh and persistence review:** extend the integrated journey through an upstream change, then reopen. Exit: explicit dependency/conflict displays, no discarded manual edits or automatic resumption.
4. **Approved implementation deltas:** compare accepted decisions against then-current source, attach exact spec/commit references to existing implementing owners, and create narrowly scoped children only where needed and authorized. Do not mark all packages agent-ready because their prototypes run.

Foundational source integrity, local-only inference, shared command boundaries and existing milestone acceptance remain binding now. Detailed proposed action wording/geometry and native controls remain reviewable. Positive prototype feedback is preserved without upgrading synthetic evidence to implemented/verified status.

## Requirement citation normalization

Local IDs have evolved: foundation uses SHELL-001 and zero-padded CAT/GEO/VEC identifiers; detailed shell uses SH-01; later workflows use CAT-01/GEO-01/VEC-01 with acceptance suffixes. COLLAB-001 also has broader decision-path coverage in the detailed review than the foundation's result-label sentence.

Do not rename or assume these are exact aliases. Cite **repository path + exact commit + local requirement ID/section**. The registry maps requirement families and original paths. Older foundation IDs remain seed requirements; detailed review IDs are local to their versioned document. The consolidated recommendations here use XW-01…XW-12. A future formal approval records the precise accepted text and superseded passages rather than silently letting the latest file win.

## Validation of this update

Verified current PR states/heads and source paths; compared all five specifications and prototype behavior/limitations; checked the package registry schema, unique issues/PRs and required pinned URLs. No production code, engineering issue assignments or milestone edits. This update adds review/navigation material to foundation PR #704, leaving package PRs independently reviewable. No merge, full CI, native or actual-model qualification is claimed.
