# Native implementation-readiness review

Date: 2026-10-15. Tracker: #698. Shell owner: #699.
Source baseline: main `b8010812e2c3680884c518378902b9b0b9d91082`.
Design reference: #705 at `22210969de10183873343c42f7314fa442f64aed`.
This review extends the integrated review in #704.


> **Superseded in part (2026-10-16).** Read this review with the
> [native adoption plan](698-native-adoption-plan.md), which wins where they differ.
> The design reference is now native concept v0.2 (board 01), not #705. The compact rule
> below is replaced by D3: the inspector collapses before the sidebar, the minimum stays
> 800×500, and a panel with an unsaved edit never collapses (#764). The utility area is the
> trailing inspector with an Assistant tab (D1). #726 and #727 are now scheduled in M3.1, with
> dependencies #759 and #764. The state-ownership, draft, focus, Undo and activity rules below
> remain in force.

## Recommendation

Start with a bounded native shell refactor that reuses existing functionality, then expose Assistant activity outside its panel. Do not start by translating the entire integrated prototype into production: its acquisition, geoprocessing and representation workflows span later milestones and capabilities that the current preview does not expose.

The founder has accepted the design direction and requested this readiness/handoff step. That supports specifying these implementation tasks; it does not establish native verification, approve every illustrated future control, change milestone sequencing, or authorize a merge/release. The two new implementation issues deliberately have no milestone and do not jump the approved queue.

The implementation handoff is:

1. [#726: native shell and shared utility area](https://github.com/johnymontana/better-cartography/issues/726).
2. [#727: persistent Assistant activity and Stop](https://github.com/johnymontana/better-cartography/issues/727), dependent on #726.

Each has tasks, exclusions, ownership, concrete native scenarios and evidence requirements. They are separate one-issue/branch/PR units. Existing #507 remains the owner of command-bar/keyboard/accessibility work. No existing engineering milestone or issue contract is amended by this review.

## What was inspected

Current AGENTS.md, M1/M2 acceptance/status records, M3.1 status, MapWindowController.swift, DocumentToolPanel.swift, MainMenu.swift, AgentChatPanel.swift, AgentChatModel.swift, AgentChatModelTests.swift and current #507/#508/#691 bodies. The tree was checked for relevant native tests.

This is a source and issue review on Linux. No running Mac app, current screenshot, actual model execution, new hostless test run or native accessibility inspection was performed. Existing acceptance evidence is evidence for its named builds, not a fresh pass on this baseline.

## Reuse and gap assessment

| Area | Current source/evidence | First implementation disposition |
|---|---|---|
| Window shell | AppKit NSSplitViewController; 1280×800 default, 800×500 minimum; frame autosave; collapsible sidebar and Chat | Retain native window/split behavior. Introduce bounded per-window panel state rather than replacing the application shell wholesale. |
| Layers and inspectors | Sidebar combines LayerListView and scrolling layer/style/raster/terrain inspector content | Separate hosting/layout while reusing the same controls and edit owners. Moving views is a draft-lifecycle risk, not merely a spacing change. |
| Canvas and attributes | Central canvas with optional bottom attribute table, minimum table thickness 160 | Preserve rendering and attribute workflow. Validate remaining height at 800×500; use scrolling/collapse, not inaccessible controls. |
| Assistant | Document-owned AgentChatModel supplied to AgentChatPanel, currently independently collapsible | Retain model identity, composer, conversation, local model identity, capability scope and all current affordances across utility switches. |
| Assistant activity | Progress/activity/Stop row inside Chat; canStop is busy && !stopping; unresolved effects are separately tracked | Reuse that state in a strip outside the utility panel. Do not invent percentage progress or a global cancellation authority. |
| Native menu routing | Layers/attributes/labels actions and explicit-document host.view routing exist | Preserve selectors and operation IDs. Add discoverable panel selection actions; defer new shortcut allocation to #507. |
| Undo and focus | DocumentToolPanel preserves active editable-text Undo even when empty; dismissed/stale editors fall back to document history | Treat text/document Undo and focus restoration as regression boundaries. Never route an empty text Undo into an unintended map edit. |
| Layout persistence | Window frame autosave is explicit; shell does not define the proposed shared utility/pinning policy | Persist only bounded presentation preferences. No jobs, drafts, selection, conversation authority or document mutations in layout settings. |
| Accessibility | #507 records actual native questions/options exposed as generic “Agent question”; source applies that container label | Preserve ownership in #507. A shell refactor is not proof that the defect is fixed. Capture actual native reading/focus behavior. |
| Tests | AgentChatModelTests cover stale/foreign events, preparation Stop, history races, generated-vs-verified output and unresolved effects; DocumentToolPanelTests and NativeAgentChatTests exist | Extend lifecycle/layout seams. Existing source tests are reusable coverage, but were not executed in this review and do not qualify a new layout. |

## First slice decisions

### Layout and visual scope

#726 implements Layers on the left, canvas/attributes in the center and a single Inspector–Assistant utility area on the right. Use native semantic styling and existing controls. The website palette is inspiration, not permission to replace native contrast, focus or accessibility conventions.

At 1280 logical points, the design's 240/680/360 allocation is a starting point; account for real dividers and insets. Keep the existing 800×500 window minimum. At compact widths, collapse Layers before compressing the canvas. A nominal canvas/utility split of 480/320 guides the compact design, but native measurements must establish usable bounds. Opening Layers temporarily replaces the utility; restoring it returns the previously selected tab and draft.

At 1728×1117, retain the same single utility in the first slice. Simultaneously pinned Inspector and Assistant is explicitly deferred. It adds hosting, focus and duplicate-edit-owner hazards without being necessary to validate the first layout. No empty Catalog tab or fictional future tools should appear.

### State ownership

Document selection and chat belong to the document; shell visibility/widths belong to the window. A panel toggle must not dirty the map or create an Undo command. Fresh windows may inherit layout preferences, but one open window's toggle must not rearrange another.

Keep stable owners for pending inspector edits. Switching tabs or changing width must preserve valid and invalid text and must not bypass pending-draft Save/close validation. If the implementation cannot safely retain a draft while hiding an editor, refuse the transition using actionable existing validation. Silent discard or implicit acceptance is not an acceptable fallback.

Preserve explicit document routing. Active-window convenience is not a replacement for the target document of a host operation or delayed callback.

### Collaborative activity

#727 is an Assistant status surface, not a general job manager. Bind it to the same AgentChatModel and call the same stop() used by Chat. Keep the actual “stopping / waiting for in-flight results” state and unresolved effect visibility. Showing details must not approve, resume, retry or deny anything.

Independent terrain preview/export/import controls remain where implemented. Stop Assistant must not imply they all stopped. #720 and #721 retain ownership of controlled terrain job publication and source-inspection Stop paths. The status strip cannot compensate for missing backend cancellation coverage.

Do not steal focus or force open Assistant on every event. Provide an explicit details affordance for questions, approvals, native input and failures, with accessible status. This lets users continue drawing while remaining aware of requests requiring attention.

## Existing owners and preserved boundaries

| Concern | Owner | Boundary for this handoff |
|---|---|---|
| Shared shell/layout and state | New #726 under #699 | First implementation slice, without pinned dual panels |
| Assistant visibility outside panel | New #727 under #699 | Presentation using existing model; depends on #726 |
| Command bar, keyboard map, VoiceOver/questions | #507 | Coordinate shared-file changes; no duplicate accessibility ticket |
| Constraints/proposals/variants | #508 | Keep its acceptance contract; do not implement a mock proposal system in the shell |
| Full native agent exposure/qualification | #691, with its existing prerequisites | Current backend preview restrictions remain; layout does not promote scope |
| Controlled terrain job dispatch and source reads | #720/#721 | Existing independent Stop/publication work, not replaced by status UI |
| Data acquisition | #701 design; M4 implementation owners | No placeholder functional Catalog in this slice |
| Geoprocessing | #702 design; M5.5 implementation owners | No invented analysis tools or fake execution |
| Precise vector editing | #703 design; M5 implementation owners | Existing editing retained; new path tools remain later scope |

The latest #507 native preflight is valuable concrete evidence: actual question and option text was hidden behind a generic accessibility name. It should remain visible in the native validation plan. Its correction is not an additional global redesign or a reason to duplicate the issue.

## Native acceptance and coding-agent handoff

Before implementation, fetch current main, read AGENTS.md and the current issue bodies, and inspect concurrent changes in MapWindowController and Chat. Use the pinned design reference plus the narrower issue requirements. Current evidence must not be inferred from stale branch screenshots.

The implementation PRs must supply a named build/source SHA and macOS version, actual steps and outcomes, screenshots at 800×500 / 1280×800 / 1728×1117 logical sizes, and remaining limitations. Required behavior includes:

1. Layer selection → valid/invalid inspector typing → utility switch/resize → return → immediate Save without Return → Undo/Redo. Test text Undo separately from document Undo and exercise Save As/close validation.
2. Unsent Chat draft → Inspector → Assistant; ongoing question/approval/native continuation → hidden panel → details. Preserve identity, text and authorization state.
3. Supported real local-model run → hide Assistant → Stop from strip → observe actual terminal/unresolved outcome. Native model evidence is distinct from mocked model tests.
4. Two documents with duplicate names/IDs where supported → independent selection/drafts/actions → close one → confirm no callback retargeting or automatic resume.
5. Keyboard traversal and VoiceOver through panels, canvas, attributes and controls; light/dark, increased contrast, reduced motion; usable scrolling at minimum size.
6. Restore invalid/out-of-range preferences and move/resize the window; recover usable bounds without changing map content or history.

Follow current exact-main CI rules and running-app requirements. Add new issue-specific evidence/changelog files rather than editing shared status files on feature branches. Hostless tests can establish deterministic routing/state regressions; they cannot establish focus order, VoiceOver speech, native layout or actual model behavior.

## Readiness conclusion

The current native structure is a viable base for the proposed first slice. It does not require a new renderer, a new assistant runtime or a new design framework. The material risks are view identity, pending drafts, focus/Undo routing and truthful activity during cancellation.

The next implementation target is #726, followed by #727, coordinated with #507. Scheduling remains subject to the existing approved milestone sequence. Pinning and later workflow surfaces should be added after this native shell is verified. The design foundation and package PRs remain independently reviewable; no merge or production acceptance is claimed here.
