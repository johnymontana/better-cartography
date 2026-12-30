# Consolidated design baseline — v0.4

**2026-12-30 · Studio replacement.** [Milestone 20](studio-roadmap.md) is paused by owner request. Use [Studio v1](../../design/studio-v1/README.md) and [ST-01–17](studio.md) for that milestone. Existing milestone work retains its designated references. The historical adoption decisions remain traceable below.

Date: 2026-10-15; v0.3 2026-10-16 (native concept adopted). Owner/tracker: #698. This is the entry point for the design workstream, not a replacement for PLAN.md, ADRs or engineering acceptance.

## Evidence and authority

Reviewed PLAN.md at main `b8010812e2c3680884c518378902b9b0b9d91082`, live open issues, and the five pinned package specifications in package-registry.json. PRs #704/#705/#707/#708/#710/#711 merged on 2026-10-15. The registry preserves each package's original source baseline; this consolidation does not relabel old prototype tests as tests of current main.

The founder repeatedly accepted the prototype direction, accepted the integrated review, and authorized the native readiness review and this consolidation/journey audit. Record that positive acceptance as acceptance of direction. Detailed native dimensions, shortcuts and every future control have not been independently qualified.

Use the following precedence: current explicit owner scope decisions → current issue contracts and ADRs within their authority → this consolidated design disposition → pinned package details. A conflict must be surfaced; a mockup cannot silently change capability scope, permissions or acceptance. Current live issue scope wins over an older milestone summary. This review does not revise the M3.1 execution queue.

## Decision register

| ID | Decision | Status and implementation consequence |
|---|---|---|
| DB-01 | Human-directed cartographic authorship with collaborative local inference; complete supported authoring and delivery in one app | Product baseline in PLAN §§1–3. No cloud fallback; future controls must reflect real capability availability. |
| DB-02 | Native semantic controls/typography, map-dominant workspace, Layers left and Inspector/Assistant right | Direction accepted; bounded implementation specified in #726. Marketing imagery is visual inspiration. |
| DB-03 | Shared utility at compact/regular widths; preserve existing 800×500 minimum and draft owners | First-slice contract in #726. Exact pixel allocations remain native-fit candidates, not inflexible dimensions. |
| DB-04 | Persistent document Assistant activity/Stop outside the panel | First-slice contract #727. Not a global cancel-all-jobs facility. |
| DB-05 | Precise authorized supported edits execute directly; broad subjective changes use bounded proposals; ambiguity gets a focused question | PLAN and collaboration direction. #330/#501/#508 own production proposal behavior; no new mandatory confirmation for every operation. |
| DB-06 | Source geography, representations, original artwork, labels and page objects are distinct | Product invariant; #62/#366/#446 own relevant semantics. Names, display order and viewport pixels cannot substitute for durable identity/coordinates. |
| DB-07 | Preserve newer manual edits, show stale context and actual committed/unknown effects; selection changes never retarget a pending job | Shared direction; production validation belongs to existing domain owners. Prototype value comparisons are not production conflict algorithms. |
| DB-08 | Manual work remains available without a model; downloads/network effects are separate from local inference | Product baseline; #76/#394 and model-management owners supply first-use design/implementation. |
| DB-09 | Pinned simultaneous Inspector+Assistant | Deferred from #726, retained design candidate under #699. No separate mandatory milestone introduced. |
| DB-10 | Catalog, processing and vector fixtures | Reviewed direction for later capabilities; not evidence those operations ship in the current preview. |
| DB-11 | Whole-app finishing, lifecycle and first-use surfaces | Engineering requirements exist; unified detailed screen/interaction designs are partial. Follow journey audit priorities. |
| DB-12 | Ordinary Undo, selective revert, canceled preparation and external effects use distinct language | Required shared vocabulary. Never imply Undo recalls a network request or reverses a paid transaction. |
| DB-13 | Native concept v0.2 is the design basis | Adopted 2026-10-16. Supersedes the v0.1 fixtures visually; v0.1 requirement IDs remain the behavioural contracts. Boards in `design/native-v0.2/boards`. |
| DB-14 | Sidebar workspace switcher: Layers · Catalog · Geoprocessing | Catalog and Geoprocessing take over sidebar, main area and inspector. Switching keeps the map selection. Tabs appear when their first capability ships (D4, accepted). |
| DB-15 | The assistant lives in the workspace | ⌘K composer over the canvas with a selection chip; floating preparing/question/proposal cards; activity and Stop in the toolbar; transcript in an inspector Assistant tab (D1, accepted). Same document-scoped `AgentChatModel`. |
| DB-16 | Proposals preview live on the canvas | Glow on affected artwork, change table, Before/After, Apply as one Undo step, out of date after newer manual edits. Depends on engine preview #501. |
| DB-17 | Trailing inspector with Style · Data · History | Grouped native forms; ordered appearance stack; lineage for imported and derived layers. Replaces the Inspector–Assistant utility area of #726 with the same ownership rules. |
| DB-18 | Liquid Glass only for floating surfaces (DS-GLASS) | Composer, cards, badges and zoom over document content. Sidebar and inspector use standard materials. Appearance never recolors the map. |
| DB-19 | Processing and acquisition are explicit jobs | Recipes and acquisitions show real stages, run locally or disclose the network, stage results, and add one undoable layer with recipe or provenance. Assistant summaries are written from computed values. |

### Studio interpretation of earlier decisions

| ID | Milestone 20 requirement | Reconciliation |
| --- | --- | --- |
| DB-20 | Studio v1 governs the replacement | Extend DB-13 for this milestone only. Retain the older behavioral requirements and specialist board details. |
| DB-21 | Three modes over one document | Refine DB-14. Keep Map and Layout as editable subjects and Catalog and Processing as tasks. |
| DB-22 | Contextual Ask and optional transcript | Extend DB-15–17. Ask stays on the active subject, the inspector remains available, and a parked proposal releases the canvas. Escape and Stop remain distinct. |
| DB-23 | Proof, parity and sole-interface cutover | Preserve DB-18–19, profile and permission semantics. Account for every route, verify native output and retire legacy UI before owner sign-off. |

## Package register and reconciliation

| Package | Reference and exact revision | Current disposition |
|---|---|---|
| Shell | #705 / 22210969de10183873343c42f7314fa442f64aed / SH-01–06 | Direction accepted; #726/#727 narrow the first slice. Pinning and Catalog are not in that slice. |
| Collaboration | #707 / 776db5a9103bcd3ba92658ca899d9c6c1b81c788 / COLLAB-001–007 | Reviewed direction; existing engineering owners retain acceptance. |
| Catalog | #708 / f3851a808c9bc3c0bf28b9c0f26ec83e5e0f1683 / CAT-01–07 | Detailed discovery/acquisition design; broader maintenance screens need refinement. |
| Processing | #710 / c5e3f092f1c72daaa24f1dca0170f45317bdbf07 / GEO-01–06 | Detailed bounded recipe workflow; real numerical and native evidence remains separate. |
| Vector | #711 / 192d3cace0a9149db01ad98629a2d405366186ce / VEC-01–06 | Detailed curve/appearance scenario; not a complete typography/layout design. |
| Integrated | #704 / design/integrated-v0.1 and reviews/698-integrated-review.md | Reviewed cross-workflow direction with simulated persistence; no native qualification. |
| Native readiness | #704 / reviews/698-native-readiness.md | Source-based handoff into #726 → #727; implementation not performed here. |
| Native concept | design/native-v0.2 · boards/ · reviews/698-native-adoption-plan.md | Existing milestone reference. D1–D6 remain recorded in the October plan. |
| Studio | [studio-v1](../../design/studio-v1/README.md) · [adoption](studio.md) | Full UI replacement target for milestone 20. |

Earlier package headers saying “not approved” record their original review state. This register records the subsequent acceptance of direction without claiming blanket detailed approval. No histories or package heads are rewritten. Cite exact path, commit and requirement ID; similar seed IDs are not aliases.

### Open decisions requiring targeted resolution

- **Native adoption decisions D1–D6 — accepted 2026-10-16** (see the [adoption plan](reviews/698-native-adoption-plan.md)): transcript in an inspector Assistant tab; Escape only dismisses, Stop is ⌘. or a Stop button; window minimum stays 800×500 with the inspector collapsing before the sidebar; workspace tabs appear when their first capability ships; no print page before #61; Liquid Glass only for floating surfaces. D2 resolves the Escape conflict below.
- **Escape behavior (resolved by D2):** #507 allows cancel or dismiss according to visible state; #726 says Escape must not become agent Stop. Recommended reconciliation: shell Escape dismisses/cancels the active editor/transient; Stop Assistant stays explicit. The command bar must define its own visible Escape behavior with #507 before implementation. This is a tracked contract conflict, not permission to silently override #507.
- **Compact layout:** measure titlebar, toolbar, table and editor content at minimum size. Never collapse an actively edited surface and lose its draft. Native-fit evidence can refine widths while preserving this invariant.
- **Shared terminology:** standardize “source,” “working copy,” “representation,” “artwork,” “page,” “frame,” “proposal,” and “actual result” in the next designs. Technical revision IDs belong in inspectable details.
- **Unavailable actions:** show a useful prerequisite/reason for relevant disabled actions; do not fill the shipping workspace with dead future controls. The exact discoverability rule needs first-use testing.
- **Progress and recovery:** #727 covers Assistant only; use a common presentation vocabulary across later job owners without inventing another job engine.

## Definition of design readiness

A bounded design is ready for coding when it names the user goal, current capability boundary, exact owners, inputs/outputs, screen sequence, state/recovery table, direct/agent equivalents, focus/keyboard/accessibility behavior, persistence/Undo semantics and testable acceptance. Open choices must have a recommendation and owner. Native evidence is required for implementation acceptance, not fabricated as a prerequisite to writing a design.

Start with [the journey audit](reviews/698-complete-journey-audit.md), then [the usability study plan](research/698-usability-study.md). The audit creates a finite planning queue; it does not require designing every future screen before #726 can proceed in the approved engineering schedule.
