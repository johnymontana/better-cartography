# Better Cartography — Product Design & UX

Workstream established by owner direction on 2026-10-15. Tracker: [#698](https://github.com/johnymontana/better-cartography/issues/698).

## Authority and status

The owner approved this workstream and its format. The detailed recommendations in this initial package are **Draft v0.1**, not individually approved UI contracts. Marketing mockups establish visual inspiration, not delivered functionality. PLAN.md, approved ADRs and current issue contracts continue to control engineering scope. Surface conflicts explicitly; do not silently reinterpret them through a mockup.

Read [experience principles](experience-principles.md), [shell](application-shell.md), [design system](design-system.md), [collaboration](collaboration.md), and the [workflow template](workflows/TEMPLATE.md). Assets and prototype policy are in [design/README](../../design/README.md).

## Studio v1 · milestone 20

The [combined native design](../../design/studio-v1/README.md) is the target for a full UI replacement. [Milestone 20](https://github.com/johnymontana/better-cartography/milestone/20) is active. Follow its [production requirements](studio.md), [execution map](studio-roadmap.md), [route inventory](studio-routes.md) and [owner acceptance](https://github.com/johnymontana/better-cartography/issues/1218). The combined native study governs mode switching. The numbered boards clarify visual states. The original behavioral contracts and current engineering obligations continue.

## iOS apps · milestone 22

By owner direction of 2026-12-31, [milestone 22](https://github.com/johnymontana/better-cartography/milestone/22) adds a free universal Reader for published maps and an iPad authoring app that mirrors Studio v1. It is active and independent of the execution sequence. Start with [owner acceptance and the index #1500](https://github.com/johnymontana/better-cartography/issues/1500), [ADR 0019](../adr/0019-iphone-reader-and-ipad-authoring.md) and the [status record](../ios-status.md).

- [Design contract](ios.md): both apps. Scope, the contracts carried over from the Mac, the Reader's screens and requirements (RD), the iPad shell, routes, input, document layer, phases P0 to P4 and requirements (PD), the shared platform requirements (PL), accessibility, localization and the board list of the design package.
- [Published-map format](published-map.md): the `.bcmap` file the Reader opens and the `.bcfield` file it returns, with the publishing requirements (PM).
- [Slices and dependencies](ios-roadmap.md): the three tracks (foundation, publish and reader, iPad), their slices and gates. Issues are filed from it.

The design package `design/ios-v1` does not exist yet. It is built as its own slice, by the method of native concept v0.2 and Studio v1, and is registered in [package-registry.json](package-registry.json) by that slice; the registry has no iOS entry until then. Nothing in the contract is implemented, and the engine-on-iOS proof on branch `ios/engine-spike` is reported, not independently verified.

## Existing implementation reference · native concept v0.2

On 2026-10-16 the owner adopted the runnable SwiftUI concept in [design/native-v0.2](../../design/native-v0.2/README.md) as the basis for the product design. It supersedes the v0.1 HTML fixtures as the visual and interaction reference for the shell, assistant surfaces, catalog, geoprocessing and vector editing. The v0.1 specifications below keep their requirement IDs as behavioural contracts. M5 decision D-6 on [#68](https://github.com/johnymontana/better-cartography/issues/68) uses boards 18–23 as the M5 reference.

- **Boards:** annotated boards in [design/native-v0.2/boards](../../design/native-v0.2/boards/), each callout citing requirement IDs or issue numbers.
- [October adoption plan](reviews/698-native-adoption-plan.md) for earlier work. [AGENTS.md](../../AGENTS.md) governs execution order.
- [Consolidated baseline v0.4](baseline.md) records the scope of each reference.

The concept is a design artifact with fictional data, not production code or evidence of shipped capability.

## 3D scenes and publishing proposal

[Milestone 21 design and engineering package](3d-scenes/README.md) includes the scene, flight, layout and delivery workflows. On 2026-12-31 the owner selected milestone 21 for implementation in full (index [#1229](https://github.com/johnymontana/better-cartography/issues/1229)). The package is the proposal of 2026-12-28, not evidence of shipped capability.

## Packages and implementation mapping

| Package | Design owner | Draft | Existing implementation ownership |
|---|---|---|---|
| Shell and native system | [#699](https://github.com/johnymontana/better-cartography/issues/699) | application-shell.md / design-system.md | Existing app shell; #507/#508 for agent surfaces |
| Shared collaboration | [#700](https://github.com/johnymontana/better-cartography/issues/700) | collaboration.md | #323/#330/#501/#507/#508; M3.1 #50 |
| Catalog and acquisition | [#701](https://github.com/johnymontana/better-cartography/issues/701) | [Catalog](workflows/catalog.md) | M4 #51, #335–#363; acceptance #58/#363 |
| Geoprocessing | [#702](https://github.com/johnymontana/better-cartography/issues/702) | [Geoprocessing](workflows/geoprocessing.md) | M5.5 #431/#432/#442–#445/#456/#457 |
| Precise vector editing | [#703](https://github.com/johnymontana/better-cartography/issues/703) | [Vector editing](workflows/vector-editing.md) | M5 #365 and bounded children; #327/#330/#508; geographic editing #446/#447 |

These design issues (#699–#703) intentionally have no milestone: they form a cross-milestone track. Their implementation children do have milestones (adoption plan). They do not move engineering issues or create a blanket gate. Final handoffs must identify exact implementing children rather than leaving broad issue ranges.

## Review and change process

Design status: Draft → Reviewed → Approved for implementation → Superseded. A review may return a draft for revision. Separately record implementation: Not started / Partial / Implemented / Verified, with build and evidence links. A merged documentation PR is not automatic design approval or native acceptance.

Each package records revision, author, reviewer, approval date/comment, open decisions, affected engineering issues and verification scenarios. Use stable document-local IDs. Cite the exact path, commit and local ID; foundation seed IDs and expanded review IDs are not automatic aliases (see the cross-workflow review). Implementation PRs cite the exact approved revision and IDs; disagreements become explicit decision updates, not unilateral rewrites. Engineering remains in the engine command/display-list/undo contracts; prototypes do not create alternate business logic.

## Historical #698 review sequence

1. Audit current native UI and map reuse/gaps. Preserve accepted behavior; no automatic wholesale redesign.
2. Review shell, density and shared collaboration states together using annotated layouts and scenario prototypes.
3. Approve those shared contracts, then refine the three workflow packages against real capability boundaries.
4. Add bounded implementation amendments only where approved designs reveal gaps; retain existing owners and milestone sequence.
5. Verify actual app behavior on named builds with human/native evidence.

The current [execution sequence](../../AGENTS.md) takes precedence over these historical notes. Consult [current preview scope](../m3/671-interactive-preview-scope.md) and [full-agent status](../m3.1-status.md). Proposals and future tools in these designs must not escape preview dispatch restrictions.

## Acceptance of the foundation

The original #698 work established documents, package issues and review rules. Separate package PRs now contain annotated design drawings and interactive fixtures. They are linked below with pinned review versions. Detailed approval, native validation and production acceptance remain distinct and outstanding.


## Consolidated review and current packages

Start with the [cross-workflow consistency and gap review](reviews/698-cross-workflow-review.md). The [machine-readable package registry](package-registry.json) pins the versions inspected. The founder has accepted the prototype direction and authorized continued design work; this is not a claim that every detailed requirement or native behavior has been approved or implemented.

| Package | Review specification | Interactive fixture | PR |
|---|---|---|---|
| shell | [Review](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/docs/design/reviews/699-shell-review.md) | [Download HTML](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/design/shell-v0.1/prototype.html) | [#705](https://github.com/johnymontana/better-cartography/pull/705) |
| collaboration | [Review](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/docs/design/reviews/700-collaboration-review.md) | [Download HTML](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/design/collaboration-v0.1/prototype.html) | [#707](https://github.com/johnymontana/better-cartography/pull/707) |
| catalog | [Review](https://github.com/johnymontana/better-cartography/blob/f3851a808c9bc3c0bf28b9c0f26ec83e5e0f1683/docs/design/reviews/701-catalog-review.md) | [Download HTML](https://github.com/johnymontana/better-cartography/blob/f3851a808c9bc3c0bf28b9c0f26ec83e5e0f1683/design/catalog-v0.1/prototype.html) | [#708](https://github.com/johnymontana/better-cartography/pull/708) |
| geoprocessing | [Review](https://github.com/johnymontana/better-cartography/blob/c5e3f092f1c72daaa24f1dca0170f45317bdbf07/docs/design/reviews/702-geoprocessing-review.md) | [Download HTML](https://github.com/johnymontana/better-cartography/blob/c5e3f092f1c72daaa24f1dca0170f45317bdbf07/design/geoprocessing-v0.1/prototype.html) | [#710](https://github.com/johnymontana/better-cartography/pull/710) |
| vector | [Review](https://github.com/johnymontana/better-cartography/blob/192d3cace0a9149db01ad98629a2d405366186ce/docs/design/reviews/703-vector-editing-review.md) | [Download HTML](https://github.com/johnymontana/better-cartography/blob/192d3cace0a9149db01ad98629a2d405366186ce/design/vector-v0.1/prototype.html) | [#711](https://github.com/johnymontana/better-cartography/pull/711) |

The v0.1 packages merged on 2026-10-15 and their files are in `design/*-v0.1/`. They are superseded visually by native concept v0.2 and kept for history; the registry keeps their commit-pinned links. The integrated journey is now available below. Native focus, Undo and accessibility validation remain required. Existing engineering sequence and approval gates remain unchanged.



## Integrated review

The [integrated document review](reviews/698-integrated-review.md) connects acquisition → derived analysis → representation editing → source refresh in [one interactive fixture](../../design/integrated-v0.1/prototype.html). It uses a shared per-document history, retained source versions and explicit lineage. See the [walkthrough](../../design/integrated-v0.1/README.md) and [scenario board](../../design/integrated-v0.1/scenarios.png).

This demonstrates the handoffs and recovery rules with fictional data, including an in-memory save/reopen simulation. It does not qualify native behavior or replace the detailed package contracts. The native shell/input readiness review is now available below; existing milestone sequencing remains unchanged.


## Native implementation readiness

The [source-based native readiness review](reviews/698-native-readiness.md) compares the design with main `b8010812e2c3680884c518378902b9b0b9d91082`. It narrows the first implementation to [#726](https://github.com/johnymontana/better-cartography/issues/726) (shared Inspector/Assistant shell) followed by [#727](https://github.com/johnymontana/better-cartography/issues/727) (persistent Assistant activity/Stop). Since 2026-10-16 both are scheduled in M3.1 with dependencies #759 and #764; the [adoption plan](reviews/698-native-adoption-plan.md) supersedes this review's layout details. #507 retains keyboard/accessibility ownership, #508 proposals/constraints and #691 full-agent qualification. No native execution or app implementation is claimed by this review.

## Consolidated baseline and complete journey audit

Start with the [v0.4 consolidated baseline](baseline.md), which records accepted direction, bounded implementation decisions, deferred work and open conflicts without replacing the pinned package histories. The [complete journey audit](reviews/698-complete-journey-audit.md) maps 20 user outcomes to existing engineering owners and separates detailed design coverage from implementation evidence.

The historical #698 queue included first-use/beta experience, cartographic finishing and document/source recovery. These are bounded design packets under #698, not new milestones or duplicate engineering issues. A [formative usability study plan](research/698-usability-study.md) provides participant criteria, task prompts, evidence fields and decision rules; no sessions have been conducted by this work. Resolve the #507/#726 Escape discrepancy before command-bar implementation. Existing native and release qualification remains separate.
