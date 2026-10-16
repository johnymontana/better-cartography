# Application shell review — v0.1

> **Superseded in part (2026-10-16):** the layout geometry in SH-01 and the compact behaviour are replaced by native concept v0.2 (board 01) and decision D3 in the [adoption plan](698-native-adoption-plan.md). The SH requirement IDs and their behaviour rules remain in force.

Status: **Draft for founder review; not approved or implemented.** Owner: #699 within #698. Date: 2026-10-15.

This package turns the website's application concepts into a proposed native workspace contract. The cartographer directs the work; the local assistant helps with bounded, inspectable actions. A quiet shell leaves the map visually dominant. System typography and native controls take priority over reproducing marketing typography.

## Review materials and baseline

- [Compact annotated layout](../../../design/shell-v0.1/compact-annotated.png): 1280 × 800 logical-point application, plus annotation footer.
- [Large annotated layout](../../../design/shell-v0.1/large-annotated.png): 1728 × 1117 application, plus footer.
- [Interactive prototype](../../../design/shell-v0.1/prototype.html): download and open locally; simulated actions only.
- [Foundation proposal, PR #704](https://github.com/johnymontana/better-cartography/pull/704): still separate and unmerged when this package was prepared.

Source audit: commit `309747ffff55a3fb44821b1ade03ee5d45ea2989`. This is a source inspection, not observation of a running native build. Illustrations are design drawings, not screenshots or geographic evidence. Full-agent proposal and catalog fixtures describe the intended future experience, not the currently shipped preview subset. The current M3 → M3.1 → M3.5 sequence is unchanged.

## Current UI and proposed change

| Source | Observed in source | Proposed direction / invariant |
|---|---|---|
| `app/Sources/Document/MapWindowController.swift` | 1280×800 default, 800×500 minimum; collapsible left sidebar; inspectors beneath layers; optional bottom attributes; optional right chat | Separate navigation from property editing; preserve minimum window and optional attributes |
| `app/Sources/Inspectors/LayerListView.swift` | Hierarchy, selection, reorder, groups, locks, visibility and scale-hidden reasons | Keep these affordances; catalog occupies the same navigation region without changing selection |
| `app/Sources/Inspectors/LayerInspectorView.swift` | Single-layer editing; opacity drag commits once; scale validation | Preserve commit semantics; mixed-selection UI is a new specification, not an existing capability claim |
| `app/Sources/Document/DocumentToolPanel.swift` | Document undo fallback with editable text field precedence; focus restoration | Never let shell navigation redirect text Undo into document Undo or retain a dismissed field editor |
| `app/Sources/Agent/AgentChatPanel.swift` | Document-bound chat, model and capability context, questions/approvals, history, interrupted-run recovery, Stop | Preserve all these states; visual simplification must not hide permission scope, incomplete effects or recovery |
| `app/Sources/App/MainMenu.swift` | Existing native menu shortcuts and model/history entry points | Keep shortcuts; add discoverable panel commands before considering new accelerators |

## SH-01: Workspace geometry and panel ownership

Use a left Explorer with Layers and Catalog, the central canvas, and a right utility region with Inspector and Assistant. At large widths the user may pin Inspector alongside Assistant. Pinning is opt-in. Selecting an object never opens or switches panels automatically. A user can keep reading a conversation while changing selection; the conversation's pending proposal retains its original scope.

| Window width | Explorer | Canvas | Pinned Inspector | Utility |
|---|---:|---:|---:|---:|
| 1280 | 240 | 680 | — | 360 |
| 1728, pinned | 240 | 828 | 300 | 360 |
| 800, utility open | collapsed | 480 | — | 320 |

Widths are proposed logical-point budgets excluding divider rounding, not fixed native control measurements. At 800×500 retain a usable canvas by collapsing Explorer and the table first. Allow utility to close too. Opening Explorer at this width replaces utility temporarily, with an explicit return action; do not squeeze three columns. Never silently discard selection or field drafts. The HTML review aid stacks panels below 700 CSS pixels for reading on a phone; this is not a mobile application design or a change to native minimum size.

Native splitters may resize panels; recommended minima Explorer 220, utility 320, pinned Inspector 280, canvas 480. Pin is unavailable if those minima cannot fit. On shrinking a pinned window, unpin into the shared utility, retain the user's preference, and restore only when space permits without stealing focus. Bottom attributes remain optional, minimum 160 high, constrained to preserve at least 240 canvas height. Do not auto-collapse an actively edited table; offer a panel choice if space cannot fit.

Toolbar contains document navigation/context, existing tools and panel toggles. Status strip exposes current activity and Stop even with Assistant hidden. Do not use the status strip as the only place for an error requiring action.

## SH-02: Selection and editing contract

| State | Inspector | Assistant context / recovery |
|---|---|---|
| No selection | Document/map properties; no misleading object fields | Scope says document; ask for a target where needed |
| One editable item | Type-specific editable fields; show source vs artwork identity | Selected object and current revision visible |
| Multiple compatible items | Mixed values displayed as “Multiple”; explicit edit affects eligible selected items only | Summarize count and protected/excluded targets before a proposal |
| Mixed types | Shared properties only, with an explanation for unavailable controls | Clarify intended targets; never silently broaden scope |
| Locked/protected | Read-only fields, reason and explicit authorized unlock route | Protection remains enforceable; selecting a locked item never unlocks it |
| Hidden/out of scale | Preserve selection, display reason and a reveal/zoom action when valid | Do not claim the item is absent; hiding is distinct from deleting |
| Missing source | Retain identity and diagnostics; relink route | Refuse dependent work, retain manual operations that remain possible |

Layer selection and artwork/feature selection are distinct concepts. Header labels must name which is active. The prototype uses a single artwork fixture and is not evidence of feature-selection implementation. Editing style does not rewrite source geography. Native fields validate units and bounds; Return commits, Escape restores the last committed value, leaving a field commits only if valid. Invalid input remains visible with an inline explanation and blocks that edit, not navigation indefinitely. Slider drag creates one undoable command. Engine Commands remain the source of truth; no business rules migrate into Swift.

## SH-03: Collaborative assistant states

| State | User-visible contract | Actions |
|---|---|---|
| Idle | Local model, capability scope, document and selection | Compose, inspect history, manage models |
| Preparing | Work description, target scope; no premature success claim | Stop; continue permitted manual editing |
| Clarification | Concrete question and why the answer matters | Answer, revise goal, cancel |
| Permission required | Exact request and effects, separate from general proposal review | Allow/Deny using existing request binding |
| Proposal ready | Before/after summary, affected objects, protected content, not yet applied | Review, apply if valid, revise, discard |
| Stale | Changed document/revision/targets are named | Disable Apply; explicitly reprepare/revalidate |
| Applying | Verified operation progress where available | Stop where supported; explain committed vs pending effects |
| Complete | Engine-verified result and named undo scope | Inspect result, undo appropriate transaction |
| Canceled | Distinguish no changes from partial committed effects | Inspect effects, undo if available; no automatic restart |
| Failed | Actionable error, known effect status; never infer rollback | Retry only with revalidation; inspect partial outcome |
| Model unavailable | Reason and model-management route | Manual work remains usable; no cloud fallback |
| Interrupted/history loading | Preserve existing explicit recovery and loading behavior | Resume explicitly after scope validation; no silent execution |

Changing selection invalidates a selection-bound proposal unless the engine explicitly proves its original immutable targets still valid and the UI keeps that original scope visible. The prototype conservatively requires revalidation. Switching documents never retargets a job or approval. Closing a busy document must follow existing lifecycle guarantees and surface pending/unknown effects; this review does not invent an automatic safe rollback. Model installation is a separate explicit management action, not inference-path downloading.

## SH-04: Focus and keyboard

Existing bindings to preserve: Cmd-N/O/W/S, Shift-Cmd-S; Cmd-I import; Shift-Cmd-E export; Cmd-Z / Shift-Cmd-Z Undo/Redo; Option-Cmd-C Copy SVG; Cmd-0 fit; Cmd-plus/minus zoom; Control-Cmd-L Layers; Option-Cmd-T attributes; Shift-Cmd-P projection. Canvas L selects Labels only in canvas context. Verify exact key equivalents in the native menu and keyboard layout before implementation.

New Inspector, Assistant, Catalog and focus-canvas commands should first be available in native menus with no new accelerators assigned. #507 owns the full shortcut collision audit. Do not install browser-style global handlers in the application.

Panel tab changes retain selection and restore the last valid control focus in the destination; first visit focuses the region heading or first relevant control. Closing a panel restores the invoking control or canvas if the invoker vanished. A completed background action announces status without stealing focus. Explicit Review moves focus to the proposal heading. Dismissal returns to its invoking action. Tab follows visible controls only; every icon-only control has a name and tooltip. Keyboard users can operate splitters or use equivalent menu sizing actions. Text fields retain their own Undo stack, including an empty text undo stack; global document Undo must not intercept. A stale field editor cannot capture commands after panel dismissal. Multiple windows always use the owning document's responder chain.

## SH-05: Components, appearance and accessibility

| Component | Required states and behavior |
|---|---|
| Panel switch / toolbar toggle | Rest, hover, pressed, selected, disabled with reason, keyboard focus; selection is not color alone |
| Layer row | Focus distinct from selected; hidden, locked, group expanded, dragging, drop-invalid; textual/accessibility reason |
| Property field | Empty, valid, mixed, invalid, read-only, editing; units and error linked to accessible label |
| Proposal card | Preparing, ready, stale, applying, partial, failed, discarded; separate primary action from permission approval |
| Status / progress | Indeterminate vs measured; cancelability stated; throttled screen-reader announcements |
| Empty region | Explain why empty; one primary next step, secondary discovery; no fake map content |
| Dialog / picker | Document owner explicit; Escape/cancel; focus trap only while modal; return focus on dismissal |

Prototype semantic palette (review values, not production AppKit colors):

| Token | Light | Dark | Increased contrast |
|---|---|---|---|
| Surface | #F4F1E9 | #202D30 | #FFFFFF |
| Raised | #FFFFFF | #2D3B3E | #FFFFFF |
| Text | #243C3F | #E5EBE6 | #152B2F |
| Secondary text | #536664 | #BACBC4 | #243C3F |
| Divider | #B4C0B9 | #788E85 | #243C3F |
| Accent | #286B72 | #92C8C7 | #145661 |
| On-accent | #FFFFFF | #16292B | #FFFFFF |

Use native semantic colors in production, preserving this calm ink/cream/teal direction where compatible. Dividers are decorative, not the sole control boundary or state cue. Audit meaningful control boundaries at 3:1 and normal text at 4.5:1, including focus and disabled explanations, before approval. System font, proposed 13–14 pt controls, 12 pt secondary labels, 16 pt region headings; support system accessibility preferences. Proposed spacing rhythm 4/8/12/16/24; small corner radii 4–6. Map palette is document content and must not change when chrome appearance changes. Reduce Motion removes nonessential transitions; operation progress remains understandable without animation. VoiceOver exposes named regions, layer hierarchy, selection count, field units, scope and action status. Web semantics are not native VoiceOver proof.

## SH-06: Persistence, permissions and recovery

Per document: selection, view extent, conversation identity/history, active job identity, proposal revision/target binding. Per window: visible panels, sizes, utility choice, table visibility and last focus. App preference: default appearance/system setting and default layout. Restore geometry clamped to the current display; don't restore an invisible window or offscreen panels. Focus restoration occurs only after views exist; never execute a restored proposal. No persisted raw field draft may overwrite newer document state without validation. The prototype holds data only in memory and resets on reload.

Catalog browsing can require network data access even though model inference is local. Clearly distinguish those operations. Preserve download/source provenance, license and permission requirements in their own workflows. No background download occurs just because Catalog opens. The catalog fixture does not perform search, fetch data or validate licenses.

## Review scenarios and evidence

1. Switch Layers → Catalog → source details → Layers → Inspector → Assistant → canvas. Selection remains intact; explicit return focus works.
2. Prepare trail opacity proposal; edit opacity manually to 85%; finish proposal. Apply is disabled as stale. Reprepare, apply 70%, Undo restores 85%.
3. Start preparing in Alpine document; switch to Coastal. No Alpine proposal appears there. Switch back and Stop: no simulated edit occurs.
4. Select protected manual labels. Mutation actions are disabled with protection visible; no implicit unlock.
5. Select unavailable-model fixture. Assistant is unavailable; manual inspector still works.
6. Load empty fixture, browse Catalog, then load sample. No network or file access; selection and canvas entry are clear.
7. Pin Inspector at large size, return to compact: pin collapses; active document survives. Toggle attributes and Explorer.
8. Review light/dark/increased contrast and keyboard traversal; check native text Undo and panel dismissal later on macOS.

Executed: DOM simulation assertions for catalog return focus, stale proposal rejection, reprepare/apply/Undo, document isolation, cancellation, protected selection, unavailable model, empty fixture, size/pin and dark theme state. Passed. Both annotated SVG renderings inspected as PNGs. No browser-render screenshot, real inference, engine dispatch, native focus, VoiceOver, performance or full repository CI claim. Failed/partial/permission/history states are specified here but not simulated in this small prototype. Native keyboard, resize, multiwindow, accessibility and actual failure/effect testing remain required before implementation acceptance.

## Handoff and review decisions

| Requirement | Owner / dependency | Acceptance evidence still required |
|---|---|---|
| SH-01 geometry/navigation | #699 design; native implementation issue after approval | 800×500, 1280×800, 1728×1117 native resize and focus proof |
| SH-02 selection/editing | #699 + existing engine command owners | Mixed/locked/source states and undo transaction tests |
| SH-03 collaboration | #508 plus current agent lifecycle owners | Revision binding, approvals, cancellation/partial outcomes, document isolation |
| SH-04 keyboard | #507 | Menu collision audit, text Undo, responder and VoiceOver proof |
| SH-05 system components | #699 | Native appearance, contrast, focus and accessibility review |
| SH-06 persistence | #699 design + document lifecycle owners | Restart/display change/closed document recovery |

All mappings refer to specification **v0.1** and are proposed coordination, not new assignments or milestone changes. The founder owns acceptance of shared utility vs always-visible panels (recommend shared with optional pin), the visual direction (recommend native controls with restrained brand palette), and scope visibility (recommend persistent compact context with expandable detail). The native implementer owns measurement and platform feasibility; product approval must be recorded before treating these as an implementation contract.

#699 stays open: founder review and native validation are outstanding. Record dated approval or requested revisions in that issue, then identify narrowly scoped implementation deltas against the then-current app. This package does not expand current preview capability or authorize bypassing existing CI/release gates.
