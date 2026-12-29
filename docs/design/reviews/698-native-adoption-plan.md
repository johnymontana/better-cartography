# Native design adoption plan

> **Studio UI · milestone 20.** Use the [Studio contract](../studio.md#adoption) for the replacement. This earlier reference retains its original scope and behavioral requirements.

Date: 2026-10-16. Tracker: #698. Shell: #699. Design basis: [native concept v0.2](../../../design/native-v0.2/README.md).
Source baseline: main `7de1f21430c9141ed2ea8d0a33307551267daa58`.

## Decision and recommendation

The owner adopted the native SwiftUI concept as the basis for the product design on 2026-10-16.
It supersedes the v0.1 HTML fixtures as the visual and interaction reference. The v0.1
specifications keep their requirement IDs as behavioural contracts.

Recommendation:

1. **Adopt the design in documentation now** *(2026-10-16: Beta 0.5 no longer gates M3.1, so app work can start in M3.1)*. The beta
   ships 2026-10-29 with a fixed tester journey (`docs/beta-0.5.md`). Reworking the window shell
   two weeks before a tester build would put that journey at risk, and none of this work is in the
   Beta 0.5 milestone. Documentation-only pull requests merge without CI under the beta rules.
2. **After the beta, introduce the design in the order of the approved milestone sequence.**
   The concept's areas map almost one to one onto milestones, so adoption does not need to jump
   the queue:

   | Milestone (approved order) | Design area it delivers |
   |---|---|
   | M3.1 Full Agent | Shell, inspector, activity, composer, proposals: the assistant surfaces |
   | M4 Data acquisition | Catalog workspace and acquisition jobs |
   | M5 Illustration and layout | Vector editing, page and pasteboard |
   | M3.5 Terrain v2 | Geoprocessing workspace, introduced with terrain recipes |
   | M5.5 Production workflows | Analysis recipes and derived layers |

   *Sequence revised 2026-10-16: M3.5 now follows M5, so the Geoprocessing workspace arrives after the catalog and vector editing. Beta 0.5 no longer gates anything; app work starts in M3.1 now.*

3. **Start with one foundation slice**, a shared component library, because every later slice
   depends on it and it changes no behaviour.

## What differs between the app and the concept

Inspected: `MapWindowController.swift`, `DocumentToolPanel.swift`, `AgentChatPanel.swift`,
`AgentChatModel.swift`, `Inspectors/`, `Canvas/MapCanvasViewController.swift` and the terrain
sheets, plus the [native readiness review](698-native-readiness.md). No app build was run for
this plan.

| Area | App today | Concept | Change |
|---|---|---|---|
| Window | `NSSplitViewController`: sidebar (layer list stacked over inspectors), content (canvas over attribute table), Chat pane. `NSToolbar` with canvas tools and a Chat toggle. | Sidebar with workspace switcher and source list; canvas; trailing inspector. Toolbar with tools, activity, Add Data, Export, Inspector. | Keep the AppKit split controller. Move inspectors to a trailing `NSSplitViewItem(inspectorWithViewController:)`. Sidebar becomes layers only. |
| Inspectors | SwiftUI inspectors hosted in the sidebar | Grouped `Form` with Style · Data · History tabs | Move hosting, restyle to grouped forms, **keep the same edit owners and pending-draft handling** (readiness review risk 1). |
| Assistant | Chat pane: transcript, questions, approvals; activity and Stop inside the pane | ⌘K composer over the canvas, floating cards (preparing, question, proposal), toolbar activity | Composer and cards become the primary surface; the transcript moves to an inspector Assistant tab (decision D1). Same `AgentChatModel`; no new runtime. |
| Activity | Inside the Chat pane | Toolbar pill: preparing n of m, proposal ready, job progress, Stop | #727 as specified, rendered as the toolbar pill. |
| Proposals | Not in the native UI | Live preview on the canvas, change table, Before/After, Apply as one Undo step, stale state | Needs engine preview rendering (#501) before #330/#508. |
| Canvas | Metal map view, full bleed | Map on a print page over a pasteboard; glass overlays | Overlays via an `NSHostingView` above the Metal view. The page waits for M5 #61 (decision D5). |
| Materials | No Liquid Glass | Glass only for floating surfaces; system materials elsewhere | Design-system rule DS-GLASS (below). |
| History | `NativeDocumentHistory` behind Edit menu Undo | History tab with you / assistant / network / processing actors | Present existing history; actor attribution comes from the history record. |
| Terrain | Modal sheets: import, settings, contours, classes | Geoprocessing recipes with live preview, staged results, lineage | M3.5 slice: terrain sheets become recipes. |
| Data | Raster URL and tile-layer sheets | Catalog workspace, acquisition plan, network job, provenance | M4 slice under #52/#51/#340. |
| Vector | Label editing | Anchor tool, path bar, numeric anchors, source overlay, geometry proposals | M5 slice under #63/#367/#62. |

## Architecture rules for adoption

- **Keep the AppKit shell.** Document routing, frame autosave, draft lifecycle and close
  validation live there. Host SwiftUI inside split items, as today. Do not replace the window with
  a SwiftUI `WindowGroup`/`NavigationSplitView` the way the concept does.
- **Port components, not behaviour.** The concept's views can seed
  `app/Sources/DesignSystem/` (composer, activity pill, proposal card, callout, step card, change
  table, stat tile, layer row, dataset row, licence badge). They take view models. Logic stays in
  `carto-session` and is exposed through FFI (AGENTS.md: one behaviour, one place). The concept's
  `Planner`, `Processor` and `Analysis` are illustrations, not code to port.
- **Overlays on the canvas** use one `NSHostingView` layered over the Metal view. It passes hit
  tests through except on its controls, and it must not interfere with label editing or canvas
  first-responder handling.
- **DS-GLASS:** Liquid Glass only for surfaces that float over document content (composer,
  cards, badges, zoom). Sidebar and inspector use standard materials. Document colors never
  change with appearance.
- **No dead controls.** A workspace tab appears when its first capability ships (decision D4).

## Ordered plan

Step numbers are stable identifiers cited in issues; rows are listed in execution order. Each step is one issue, one branch and one pull request, verified in the running app. Owner
issues already exist except where marked *new*; proposed text for new issues is in the appendix.
Per the Beta 0.5 rules, this plan does not file issues: the owner files them.

| # | When | Step | Owner | Depends on |
|---|---|---|---|---|
| 0 | Now | Documentation: concept, boards, baseline v0.3, registry, this plan | #698 (this PR) | — |
| 0a | Now | Decisions D1–D6 accepted 2026-10-16; amend #726, #727, #507 and #508 bodies to cite the boards and decisions | Owner | 0 |
| 1 | M3.1 | Design-system components in `app/Sources/DesignSystem/` with previews and snapshot tests; no visible change | #759 | 0a |
| 2 | M3.1 | Shell v1: trailing inspector, layers-only sidebar, toolbar restyle, Chat transcript in an inspector Assistant tab | #726 (amended) | 1 |
| 3 | M3.1 | Toolbar activity pill and Stop | #727 | 2 |
| 4 | M3.1 | ⌘K composer over the canvas with selection chip; keyboard map; VoiceOver; Escape rule | #507 (amended) | 2 |
| 5 | M3.1 | Engine preview of unapplied changes | #501 | — |
| 6 | M3.1 | Proposal card, live preview, Before/After, stale state, protected-layer question | #330, #508 | 3, 4, 5 |
| 8 | M4 | Catalog workspace, acquisition plan in the inspector, network job in the activity pill, provenance | #52, #51, #340, #339 | 2, 3 |
| 9 | M5 | Anchor tool, path bar, numeric anchor inspector, source overlay, snapping | #63, #367, #62 | 2 |
| 10 | M5 | Page and map frame on a pasteboard | #61 | 2 |
| 7 | M3.5 (after M5) | Geoprocessing workspace with terrain recipes (import, relief, contours, classes) replacing the terrain sheets | #760 | 2 |
| 11 | M5.5 | Analysis recipes, results with charts, derived layers with lineage | #432, #431, #443, #456 | 7 |

Cross-cutting, at every step: compact window (D3), VoiceOver and keyboard (#507, then #402),
light/dark and increased contrast, reduced motion, and glass over the Metal view at frame rate.

## Owner decisions

All six recommendations were accepted by the owner on 2026-10-16.

| ID | Decision | Accepted |
|---|---|---|
| D1 | Where does the Chat transcript live once the composer and cards are primary? | An inspector **Assistant** tab next to Style · Data · History, holding the conversation, questions, approvals and history. This is the shared utility area #726 already specifies. |
| D2 | Escape (the #507 / #726 conflict) | Escape dismisses the topmost transient (card, menu, composer focus) or cancels a drag. It never stops the assistant; Stop is ⌘. and the Stop buttons. |
| D3 | Compact window | The outer native window minimum is 800×500 logical points. Inspector docks at widths ≥1100 pt; Layers docks at ≥900 pt. Below those thresholds the toolbar buttons open one temporary overlay at a time. The composer narrows with its canvas and compact cards anchor above it with bounded scrolling. An unsaved inspector edit keeps that panel docked; the unedited sidebar yields first. Escape never accepts or discards the draft. See the D3 handoff below and concept boards 11–13. #764 does not gate #726: #726 starts with these provisional constants and must measure the actual 800×500 toolbar/content-layout, attribute-table and canvas rectangles, then confirm or revise the thresholds before it ships. |
| D4 | Workspace tabs before their milestones | Hidden until the first capability ships: Geoprocessing in M3.5, Catalog in M4. |
| D5 | Page metaphor before M5 | Keep the canvas full bleed until #61; do not fake a page. |
| D6 | Glass budget | DS-GLASS as above. |

### D3 compact handoff (#764)

The concept's `--size WxH` measures the **outer NSWindow frame**, including its titlebar and
unified toolbar. These deterministic widths are in logical points: inspector collapse
`width < 1100`; sidebar collapse `width < 900`. Equality retains a requested docked panel.
The edit-preservation exception overrides that order: an inspector with pending text remains
docked even at 800 pt, and its unedited sidebar collapses first. Only explicit Commit Draft
or Discard Draft ends the concept's simulated draft; this is not production Save validation.
At most one temporary overlay opens at a time. Hiding an overlay/card preserves selection,
pending permission/proposal and text. D2 continues to reserve cancellation for Stop buttons/⌘.

Boards [11](../../../design/native-v0.2/boards/11-compact-800.jpg),
[12](../../../design/native-v0.2/boards/12-compact-900.jpg) and
[13](../../../design/native-v0.2/boards/13-compact-1100.jpg) correspond to
`--demo compact-800/compact-900/compact-1100 --size 800x500/900x500/1100x500` respectively.
`--demo compact-edit --size 800x500` exercises the retained pending inspector text.
They are scripted concept captures, distinct from the actual native measurements below.
**Owner acceptance, 2026-10-16:** the owner accepted boards 11–13 in this chat and directed:
“Accept boards; defer measurements to #726 before it ships.” Exact native 800×500 toolbar,
content-layout, attribute-table and canvas measurements therefore transfer from #764 to #726;
they are not completed or waived. #726 must record them and confirm or revise the provisional
1100/900 production thresholds before it ships. The production shell must also preserve draft
owners. This owner disposition changes the measurement's issue ownership, not its evidence.
#764 does not gate #726 and does not qualify native focus, accessibility or model behavior.

Historical #764 native measurement attempt: **UNMET at that time, 2026-10-16**. The untouched Debug/ad-hoc runtime
from source `f773c323c0b64e092ee4faaac6491cb9af5518b8`, tree
`b23a8741d1901809d14ff03db8fe4afa4240a1b0`, was checked on macOS 27.0.1 (26A434),
M3 Max/64 GiB. Its launcher SHA-256 was
`88e131111833e223237abaffd200863cbe8bcb4ed92a11234854f7d9ddbe78e9` and Debug dylib
SHA-256 was `0bbb00d4b324066b5174516bacb54904eb0add8c0e4c2265e6fd14596bf95a17`,
both verified against the frozen runtime metadata before launch. Only an owned temporary
copy of the bundled Tetons sample and a private `--agent-qa-root` were used.

The window server reported **1120×684 pt** for that sample window. A launch-only
`NSWindow Frame MapWindow` argument requested 800×500, but the observed frame stayed
1120×684. A temporary helper scoped to the exact PID, bundle/executable and sample window
checked the public ApplicationServices AXSize path; `AXIsProcessTrusted()` was false, so
it refused without prompting or changing permissions. This does not establish why the
requested size was not observed. **No toolbar, attribute-table or canvas heights at
800×500 were measured.** Neither source minimums nor concept rectangles replace them.
Consequently 1100/900 remained provisional production thresholds, pending that native check.

Manual completion when the Mac is available: open the named frozen build (or identify a
new build separately), create a private copy of its bundled Tetons sample, select Lakes,
choose View → Attribute Table (⌥⌘T), and set/verify an 800×500 outer window frame. Read
actual toolbar/content-layout, table and canvas rectangles through the native view debugger
or an already-authorized accessibility client; record those values, source/build and macOS
here. Check both panel buttons, scrolling, the narrower composer and reachable card actions
against boards 11–13 in #726's implementation, then confirm or revise the 1100/900 constants.
The owner accepted boards 11–13. This was the unmet geometry check transferred to #726,
under the owner disposition above; its completed result follows.

#### #726 native measurement and threshold disposition

**Completed, 2026-10-16.** The actual visible Debug/ad-hoc app (bundle build 5), source
`207523a94e4608884f6118764b3ca36d8b7eeddb`, app tree
`e8cebc9fc17c398b671a131fc415c50d0347b916`, ran on macOS 27.0.1 (26A434).
Only a private Tetons package and private agent-storage root were used, during an exclusive
idle-Mac reservation; no inference or permission changes were performed. Launcher SHA-256
`91e9567379a830bf8d84d7783b202ed0fd9176cc4a404e5be9586f8d54b777b5` and Debug dylib
SHA-256 `76ec686356b57e185eff18fddb699a450a52880cf85451e1812d4dcb6f41b21e` matched the
frozen runtime before launch.

In-process AppKit readback after visible layout and independent `CGWindowListCopyWindowInfo`
agreed on the **800×500 pt outer frame** (PID 29871, window 6685). The following rectangles
are actual window-coordinate logical points, written as `(x, y, width, height)`:

| Observed native surface | Rectangle |
|---|---|
| Content layout and content bounds | `(0, 0, 800, 448)` |
| Toolbar controls' actual common ancestor, observed class `NSView` | `(0, 448, 800, 52)` |
| Layers control | `(547, 456, 36, 36)` |
| Canvas tool control | `(591, 456, 108, 36)` |
| Show Assistant control | `(707.5, 456, 43.5, 36)` |
| Inspector control | `(751.5, 456, 40.5, 36)` |
| Open attribute-table **pane**, including its controls | `(0, 0, 800, 160)` |
| `NSTableView` document frame, clipped inside the pane | `(0, -76, 957, 147)` |
| Canvas | `(0, 161, 800, 287)` |

The common-ancestor rectangle is a measured native view, not an estimated union of controls.
The table's document extent is not its cell viewport; that viewport was not measured.
Both panels collapsed without drafts at 800 pt. Inspector opened as one temporary overlay;
its first typed character retained the same focused editor when the pending panel docked.
Continued typing, caret movement, local typing Undo/Redo, Assistant→Style draft retention,
invalid Save refusal, valid Save and document Undo/Redo were checked in the running app.
A separate visible window-server reading verified the wide capture at **1280×800 pt**
(PID 31792, window 6757), with Layers left and Style · Data · History · Assistant right.

**Retain 1100/900 pt thresholds and the 800×500 pt minimum** for this shell: the measured
compact canvas/table remain usable, temporary panels fit, and a pending owner remains open.
Hostless actual-controller tests cover equality at 900/1100, independent sidebar/inspector
draft owners, both pending at 800, restored widths and two-window isolation; native 900/1100
geometry was not measured. Composer/activity and later page/workspace surfaces remain with
their existing owners. These checks do not qualify real-model, VoiceOver or 16 GB behavior.

Original native PNGs, the board 01/11 comparison and SHA-256 index are retained under
`/tmp/better-cartography-round2-20261016/native-726-final/`; frozen runtime metadata is in
the adjacent `runtime-726-final/metadata.json`. The PR carries commands, results and the
click path. Its GitHub image upload channel was unavailable (signed-out browser; no connector
image-upload API), so the actual local comparison is identified rather than claimed as a
remote attachment. The earlier `336092b4` runtime/capture is retained separately as historical
evidence; it is not labeled as the corrected build.

## Process changes

- AGENTS.md and the design README point to the concept and its boards as the reference.
- Implementation pull requests cite the board and requirement IDs. Their app click path ends at a
  state that matches a concept `--demo` state, with a screenshot of the app next to the board.
- When the design changes, change the concept first in a design pull request, then regenerate
  the boards with `tools/capture.sh`.
- The concept is a ready stimulus for the formative usability study
  ([698-usability-study](../research/698-usability-study.md)). Beta 0.5 testers could try it
  alongside the beta build.

## Appendix: proposed issue text for the owner

**Design system components (under #699, after Beta 0.5).** A developer can build the native
components from the concept (composer, activity pill, proposal card, callout, step card, change
table, stat tile, layer row) as SwiftUI views in `app/Sources/DesignSystem/` that take view
models, with Xcode previews in light and dark and snapshot tests. No production view changes.
Acceptance: previews match boards 01–03; snapshot tests pass in CI.

**Geoprocessing workspace with terrain recipes (M3.5, under #702).** A tester can open the
Geoprocessing tab, choose Build Terrain Surface, adjust relief and contour parameters with a live
preview, run it locally and add the result as one undoable layer with its recipe. The import,
settings, contour and class sheets are retired or reached from the recipe. Acceptance: click path
matching board 09 with real terrain; Undo removes the layer; reopening the recipe restores its
parameters.

**Amendments.** #726: cite board 01 and decision D1; the utility area is the trailing inspector
with Style · Data · History · Assistant. #727: cite boards 01 and 03; the pill sits in the
toolbar's trailing group. #507: the command bar is the ⌘K composer of board 01 with Escape rule
D2. #508: the proposal card of boards 01 and 08.
