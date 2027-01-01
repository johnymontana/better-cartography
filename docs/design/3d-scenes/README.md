# 3D cartographic scenes and publishing · v2

[Milestone 21](https://github.com/johnymontana/better-cartography/milestone/21) · [Execution index #1229](https://github.com/johnymontana/better-cartography/issues/1229) · [Asset handoff #1223](https://github.com/johnymontana/better-cartography/issues/1223)

This proposal of 2026-12-28 supersedes the frame-only plan. Status on 2026-12-31: the owner selected milestone 21 for implementation in full; [#1267](https://github.com/johnymontana/better-cartography/issues/1267) stays open as the owner's gate. The plan and the PDFs keep their "For decision, unscheduled" wording as a dated snapshot. A scene has durable identity without a page. A Terrain Frame references a scene view. Model, web and fabrication profiles consume the same verified scene revision. Each destination has independent fidelity and disclosure requirements.

- [Editable plan](plan.md) and [illustrated plan](plan.pdf) share section numbers. Pages 6, 8, 12, 13 and 15 show the proposed scene, drone intake, camera, visibility and proof screens.
- [Research](research.pdf) covers competing tools, data formats and the USGS experiment. Its earlier frame-only scope is historical.
- [Offline Tetons comparison and model recipe](../../../design/3d-scenes-v2/README.md) documents sources, method and limitations. Six rendered examples are available without downloading source data. The GLB and Blender scene are derived examples, excluded from source control.
- The North Bluff 480-photo case is fictional. Use a separately permissioned flight for qualification. Never commit originals, customer evidence, credentials, processing caches or generated meshes.

## Handoff against main

The two plan formats preserve the original c1c326a5 snapshot. At the planning handoff (43ad539b), [AGENTS.md](../../../AGENTS.md) places M5.2 (#1091) between M5 and M5.1. M5 sign-offs remain separate. [#420](https://github.com/johnymontana/better-cartography/issues/420) governed selection, and creating this backlog did not change sequencing; for milestone 21 the owner's direction of 2026-12-31 supersedes both. #88 is inspection research. #89 owns the portable MapLibre/PMTiles baseline. Coordinate with them without double-counting their evidence.

Use the active native shell when work begins. Coordinate [Studio UI #1218](https://github.com/johnymontana/better-cartography/issues/1218) surfaces as follows. Workbench owns sources, scenes and flights. Drawing Board owns placed frames and type. Proof Room owns review and export. Preserve the same operations, keyboard behavior, accessibility and IDs in whichever shell is then current. Do not maintain two UIs. The concepts are proposals, not screenshots of shipped features.

## Implementation contract

Read the issue’s direct dependencies, the indicated plan sections and the current repository guidance. The index tracks completion and does not block its children. A review or decision issue passes with documented evidence and disposition. Only a positive selection unlocks its implementation. Record negative results and defer the affected path. No automatic feature promotion.

- Implement one observable user action through the owning Rust domain, carto-session, typed UniFFI, CLI, local capability and native controls together. Use Command apply/revert for persistent edits. Update generated schemas, capability manifest and conformance tables (including page/art context_page_tests where relevant). Keep local inference optional. Test manual and assistant paths, locks, stale revisions and Undo.
- Share display-list rendering. Resolve scene geometry upstream. Keep SQL style evaluation, source assets, staged output and job management authoritative. Write an ADR for changes to existing contracts. Long tasks must relinquish the session lock, bound resources, reject late commits and clean up after Stop.
- Add deterministic small fixtures and tests at the changed boundary, plus real recipient tests for exchange formats. Record command lines, exact build, actual click path, screenshot alongside the concept, accessibility results and limitations in the PR. Missing fixtures, simulations and skipped GPU tests cannot establish release readiness.
- Apply section 26 to every destination. Check actual output bytes for private fields and stale dependencies. No silent omissions. Use an explicit allowlist, compatible licenses, visible fallbacks and a private build receipt. Local export never implies permission to upload or operate hardware.
