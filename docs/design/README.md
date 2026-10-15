# Better Cartography — Product Design & UX

Workstream established by owner direction on 2026-10-15. Tracker: [#698](https://github.com/johnymontana/better-cartography/issues/698).

## Authority and status

The owner approved this workstream and its format. The detailed recommendations in this initial package are **Draft v0.1**, not individually approved UI contracts. Marketing mockups establish visual inspiration, not delivered functionality. PLAN.md, approved ADRs and current issue contracts continue to control engineering scope. Surface conflicts explicitly; do not silently reinterpret them through a mockup.

Read [experience principles](experience-principles.md), [shell](application-shell.md), [design system](design-system.md), [collaboration](collaboration.md), and the [workflow template](workflows/TEMPLATE.md). Assets and prototype policy are in [design/README](../../design/README.md).

## Packages and implementation mapping

| Package | Design owner | Draft | Existing implementation ownership |
|---|---|---|---|
| Shell and native system | [#699](https://github.com/johnymontana/better-cartography/issues/699) | application-shell.md / design-system.md | Existing app shell; #507/#508 for agent surfaces |
| Shared collaboration | [#700](https://github.com/johnymontana/better-cartography/issues/700) | collaboration.md | #323/#330/#501/#507/#508; M3.1 #50 |
| Catalog and acquisition | [#701](https://github.com/johnymontana/better-cartography/issues/701) | [Catalog](workflows/catalog.md) | M4 #51, #335–#363; acceptance #58/#363 |
| Geoprocessing | [#702](https://github.com/johnymontana/better-cartography/issues/702) | [Geoprocessing](workflows/geoprocessing.md) | M5.5 #431/#432/#442–#445/#456/#457 |
| Precise vector editing | [#703](https://github.com/johnymontana/better-cartography/issues/703) | [Vector editing](workflows/vector-editing.md) | M5 #365 and bounded children; #327/#330/#508; geographic editing #446/#447 |

These design issues intentionally have no milestone: they form a cross-milestone track. They do not move engineering issues or create a blanket gate. Final handoffs must identify exact implementing children rather than leaving broad issue ranges.

## Review and change process

Design status: Draft → Reviewed → Approved for implementation → Superseded. A review may return a draft for revision. Separately record implementation: Not started / Partial / Implemented / Verified, with build and evidence links. A merged documentation PR is not automatic design approval or native acceptance.

Each package records revision, author, reviewer, approval date/comment, open decisions, affected engineering issues and verification scenarios. Use stable IDs (SHELL-001, COLLAB-001, CAT-001, GEO-001, VEC-001). Implementation PRs cite the exact approved revision and IDs; disagreements become explicit decision updates, not unilateral rewrites. Engineering remains in the engine command/display-list/undo contracts; prototypes do not create alternate business logic.

## First review sequence

1. Audit current native UI and map reuse/gaps. Preserve accepted behavior; no automatic wholesale redesign.
2. Review shell, density and shared collaboration states together using annotated layouts and scenario prototypes.
3. Approve those shared contracts, then refine the three workflow packages against real capability boundaries.
4. Add bounded implementation amendments only where approved designs reveal gaps; retain existing owners and milestone sequence.
5. Verify actual app behavior on named builds with human/native evidence.

Current sequence includes M3 Interactive Agent Preview → M3.1 Full Agent → M3.5 Terrain v2 → M4, then M5 → M5.5 → M6 → M7. Consult [current preview scope](../m3/671-interactive-preview-scope.md) and [full-agent status](../m3.1-status.md). Proposals and future tools in these designs must not escape preview dispatch restrictions.

## Acceptance of the foundation

This PR establishes documents, package issues and review rules. Annotated native layouts, interactive prototypes, design approval and usability findings are subsequent package outputs. Nothing here claims they have been completed. No new app behavior, milestone edits or release approval.
