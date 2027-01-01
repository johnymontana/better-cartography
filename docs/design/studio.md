# Studio v1 · complete Mac interface replacement

[Milestone 20](https://github.com/johnymontana/better-cartography/milestone/20) · [Execution and acceptance #1218](https://github.com/johnymontana/better-cartography/issues/1218) · [Task dependencies](studio-roadmap.md) · [Route inventory](studio-routes.md) · [Run the study](../../design/studio-v1/README.md)

**Owner direction, 2026-12-28.** Implement the full replacement in milestone 20. Work already in the execution sequence continues in its existing order. The design handoff ships no change to the application.

For the milestone 21 design study, see the [proposed scene contract](#proposed-scene-contract). ST-01 through ST-17 and the milestone 20 acceptance matrix retain their original scope.

## Adoption

**ST-01 · One application.** The delivered product is Better Cartography. Workbench, Drawing Board and Proof Room are three ways to work on the same open document. Completion requires a single interface in both Debug and Release. No separate product, opt-in pilot, Classic setting, legacy escape path or sample-powered controls. Temporary internal routing must be removed before acceptance. Keep the ability to show or hide Layout under the existing availability contract.

**ST-02 · Reference hierarchy.** Within milestone 20 use this contract for production behavior, the [combined native study](../../design/studio-v1/Studio/Sources/Studio/) for transitions and control placement, and [boards 01–19](../../design/studio-v1/README.md#board-index) for visual hierarchy and states. Native platform behavior wins over drawn chrome. Where the study omits a professional control, apply Studio hierarchy to the existing domain workflow. Use [v0.2 boards](../../design/native-v0.2/README.md) for those details and keep SH, COLLAB, CAT, GEO, VEC and IR requirements. Existing ADRs, permissions, issue contracts and engine invariants still govern. Surface a conflict before changing scope. Outside milestone 20, retain current references and acceptance criteria.

| Study shorthand | Production requirement |
| --- | --- |
| One in-memory Art value, one window and reset | Real documents, native typing and document Undo, atomic packages, versions, identity, restoration and multiple windows. No reset-sample action on live documents. |
| Three separate concept boards and a combined native selector | Keep the native selector visible or reachable. Preserve map, page, tasks and tools without making seven competing workspace tabs. |
| Eight illustrated layers, static labels, baked lighting and example red route | Drive the production engine and feature identities. On the bundled four-layer sample choose an actual editable town such as Moose. Never generate an illustrative layer by switching views. |
| Keyword responses and a timer | Real scoped local requests and verifiable actions. Keep deterministic manual editing independent of model availability. |
| Title alternatives and a washed-color simulation | Real alternative page renders and actual profile and plate controls. Label any unavailable result. |
| One sample PNG and demo shortcuts | Preserve all production export destinations, keyboard equivalents and approval boundaries. A full map, page, artwork and data export have distinct meanings. |

## Shell

**ST-03 · Ownership.** Keep `MapDocument`, the engine session, native history reconciliation, access grants, draft owners and package I/O. Preserve live inspector hosts, the native attribute table and map/page Metal views. Put mode, preferred docks, previous responder and viewport presentation on the window. Store task inputs on the relevant controller. Expose read-only selection and activity state to SwiftUI. A mode switch alone does not dirty the file, create history, start a job or send a prompt.

| Action | Destination | Return and interruption |
| --- | --- | --- |
| ⌘1 Workbench | Full editor for the active Map or Layout. Show Layers or Pages on the left, the active canvas and optional table in the center and contextual inspector at right. | Restore panel intent and last valid field. Keep the same edited subject and the latest intended viewpoint. |
| ⌘2 Drawing Board | Focus the active editor. Show its coordinate space, palette, selection tools and a small status strip. | A tool change ends or cancels the current gesture deliberately. Returning restores the previous docks. |
| ⌘3 Proof Room | Open the selected page, or enter clearly identified map review if no page is targeted. | Restore the editor and its selection. Locate takes the user to the affected object and offers a return to that finding. |
| View → Layout | Retain a distinct page-editing destination, active page and frame mode. Show Pages and the artwork tree. | Return to Map explicitly. Switching to Proof never silently creates a sheet or changes page contents. |
| Add Data, Catalog or Geoprocessing | Keep the existing full task area with its query, selection, recipe or plan. Keep the actual editing destination visible in a return action. | Preserve running job state. Leave via a deliberate return or a valid mode choice. Escape dismisses the innermost transient first. |
| Ask, review or inspect history | Present within the current task or editor, retaining its selection. | Close to the previous responder. Do not route a Layout selection through a map-only inspector. |

**ST-04 · Visual system.** Use native titlebar, traffic lights, toolbar groups, document title, menus, key equivalents and system symbols with labels. Align the mode control to the principal toolbar area. Keep activity and Stop discoverable without opening conversation history. Let the map or paper carry the color. Reserve system accent for interaction and semantic warning colors for actual conditions. Draw a swatch, line sample or type sample next to what it controls. Distinguish layer visibility, edit locks, assistant protection and manual pins with separate icons, names and descriptions.

| Primitive | Starting geometry in logical points | Observable check |
| --- | --- | --- |
| Docked editor | Start around 240 left and 310 right. Use 12–16 inset, 8 between related controls and 16 between sections. | Labels and units remain associated. Disclose secondary controls before squeezing the canvas. System splitters remain draggable. |
| Type and values | System body around 13, 15–17 for selected target, 11–12 for secondary text. Tabular numerals for changing numbers. | No cropped units, jumping columns or faux monospace prose. System text settings and localization can expand rows. |
| Tool and inspector | About 34–36 per primary tool. Provide a clear hit area around small handles. Include numeric equivalents. | Palette clears the selected bounds and rotation handle. Keyboard focus is visible over light and dark terrain. |
| Materials | Sidebar and inspector use native panel materials. Limit glass to floating tools, zoom, requests and comparison cards. | Preserve contrast over light and dark maps. Provide opaque alternatives under Reduce Transparency. Neither appearance nor selection changes exported ink. |
| Motion and feedback | Animate a change of focus or placement only when it explains the transition. Keep a stable selected object during resize. | Respect Reduce Motion. No autoplay assistance, indefinite fake percentages or stale success banners. |

These sizes guide comparison. Fit, text accessibility and the actual native controls determine the final measurements. For every primary state show **what is selected, what will change, which units apply and how to undo or leave**. Preserve distinct empty, loading, unavailable, error, cancelled, stale and successful states.

**ST-05 · Compact behavior.** Measure the outer window. Start with both requested panels at 1100 pt or wider when the task fits, sidebar and optional inspector overlay at 900–1099, and one temporary panel at a time below 900. Test 800 × 500. Convert the mode selector to a labeled menu before hiding essential actions. Reduce Catalog detail, dock the lettering bar or use proof Flip if necessary. Preserve marked text, insertion point, scroll and pending values. If a safe move is impossible, leave the field visible with a Finish or Cancel action. Never edit a second object through an overlay.

**ST-06 · Input and accessibility.** The focused field, sheet or gesture gets first refusal. Escape respects IME composition and the innermost editor, then dismisses focused Ask, a permission surface, overlays or visible comparison in order as applicable. Dismissal neither approves nor stops a request. ⌘. requests Stop. ⌘Return applies only a visible admissible comparison with no conflicting responder. ⌘Z and ⇧⌘Z follow native typing history or the named document edit. Keep canvas shortcuts out of text input. Expose names, values, roles, state, focus order, meaningful actions and a navigable alternative to canvas-only picks. Announce discrete outcomes rather than each pointer move.

## Workbench

**ST-07 · Scope before styling.** A filter controls the rows shown. A selection names particular objects. A symbol rule determines where an appearance applies. Expose all three. Keep one scope line beside the edited property and an actual count before applying. Names are descriptive. Use document identity and incarnation, revision, stable layer/feature keys, symbol and rule identity, label class, page, frame or art identity and text range where relevant. Refuse stale scope, disclose disappeared targets and never silently widen.

For the [Tetons style](../qa/tetons-fixture/rivers-style.json), the default stroke and label share a rule. Filtering the table to Snake River leaves that rule global. A replacement constant at the original width path affects the whole layer. Use engine-validated conditional width or a safe equivalent in the existing SQL/rule system for the two named reaches. Preserve other widths, scale ranges, colors and label layers. Stable-key selection is a separate choice. Never duplicate the entire symbol stack to draw the same line twice. Handle NULLs, changed schema and existing expressions.

**ST-08 · Detailed editing.** Keep advanced controls reachable from the primary property, including expressions, rule order, appearance passes and layer effects. Offer exact text/stepper entry beside visual manipulation. Run symbol previews through production rendering. Keep table paging, geographic scope, precision and units visible. Preserve the user's input on a validation error and state which field needs correction. Link classifications, legends and history by object, displaying readable names. Distinguish the brief, source lineage, command history and assistant transcript.

## Catalog and Processing

**ST-09 · Acquire and derive.** Follow CAT and GEO behavior, including project-folder inspection and provider-specific options. Use the Workbench hierarchy for results, coverage, parameters and an explicit plan. Show area, source, release, license, outbound data, estimated cost or unknowns, destination and update policy before the applicable authorization. Distinguish a networked provider operation from local-only inference. Never show secrets. Acquisition and processing must retain inputs after a rejected or cancelled request.

Use one authoritative job result for progress, warnings, preview, count, lineage and Add. A completed calculation can still be awaiting Add. A source change invalidates stale work. Explain if stopping came too late. Preserve valid overrides on refresh and show conflicts before replacing data. Check no connection, denied permissions, empty coverage, corrupt input, unsupported operation and retry. Keep unavailable capabilities visibly bounded by the current product.

## Drawing Board

**ST-10 · Direct manipulation.** Preserve the live map and page renderers. Overlay hit regions and handles in screen points, convert using the active transform and keep the right coordinate space visible. Recompute after settled frames. A drag is provisional until mouse-up, one committed gesture is one Undo, and cancellation restores the start. Offer nudge, numeric fields and a scoped reset. The panel flips or docks before covering the target. Keep pins distinct from visibility and source locks.

| Space | What the gesture changes | What stays intact |
| --- | --- | --- |
| Geographic feature | A validated vertex or path in the chosen editable layer | Original linked sources and unrelated attributes |
| Map representation | A scale-specific drawing override | Survey coordinates and geographic export |
| Placed name | The targeted feature or class placement as disclosed | Source geometry and unrelated names |
| Relief light | Current supported terrain parameters and quality choice | Elevations and derived contour data |
| Page artwork | Page-space geometry, appearance or text | Geographic layer data |
| Frame contents | The map view inside that frame | Frame bounds, sibling frames and the document map |

## Layout

**ST-11 · Professional parity.** Keep page editing available in Workbench and Drawing Board, separately from review. Respect [page and artwork coordinates](../adr/0015-page-and-artwork-coordinates.md). Retain page management, item hierarchy, frame overrides and locators, grids, legend reconciliation, units, palette tools, guides, rich text, masks, effects, styles, libraries, SVG and clipboard boundaries, linked images, profiles, generated art and Freeze. The [route table](studio-routes.md) and L01–10 identify owners. Preserve focused canvas shortcuts and named menu equivalents. Inspect useful differences such as definition versus instance, source versus frozen drawing and embedded versus linked image before committing.

## Assistance

**ST-12 · Ask in place.** One document-scoped conversation, one active request editor, optional transcript. The initial map is available for manual work without a model. ⌘K or contextual Ask binds to the current subject before the user types. Show a readable target, bounded action, changed properties, any locked or preserved items, and access to technical detail. Verified names, quantities, jobs and results come from the host or engine. If the response contradicts the target, block dependent edits and offer the relevant inspector. Keep the original wording through model setup, context exhaustion and retry. Do not promote scripted success into a production state.

**ST-13 · Proposal and recovery.** Follow [the collaboration contract](collaboration.md) for direct versus proposed changes. Keep the existing local runtime, policy checks and [revocable commit admission](../adr/0013-revocable-agent-commit-admission.md). Never grant authority from presentation state. No cloud inference or automatic model download. Keep a precise manual path for the same supported edits.

| State | Allowed behavior | Failure boundary |
| --- | --- | --- |
| Preparing or waiting for permission | Edit the draft where safe, inspect scope, answer explicitly or request Stop. | Dismissal gives no consent. A changed document requires revalidation. |
| Comparing | Show Before, After or variants, actual differences and an omitted count. | Apply requires a visible, matching, current candidate, valid responder, permissions and unlocked targets. |
| Parked | Release pan, picking and editing. Retain a discoverable Resume entry. | Disable hidden shortcuts. A retained preview alone cannot suppress editing. |
| Stale | Preserve the new work. Offer re-prepare or discard. | Re-resolve the original scope. Ask about same-property conflicts. Refuse retargeting, deleted identities and old completions. |
| Applying or stopping | Show truthful activity and the actual commit boundary. | Never double commit or claim cancellation of committed work. |
| Applied | Show receipt, affected targets, named Undo and supported selective compensation. | A later conflicting change cannot be overwritten by a stale revert. |

Investigate the previous native Debug failures in [page comparison](../../app/Tests/AgentLayoutProposalTests.swift) and [proposal refresh](../../app/Tests/AgentProposalTests.swift). Reproduce with focused tests and the full suite. Check Swift/Rust stack diagnostics and verify Release independently. The historical evidence establishes neither a root cause nor a distributed-build failure.

## Proof Room

**ST-14 · Compare.** State the reviewed document, page or map, current versus proposed treatment and target output. Capture a common immutable revision. Use the same scene, region, view transform, scale, intent and backing scale for each variant except the selected differences. Render actual detail from the display list. The existing agent overview caps its long side at 1024 px. Enlarging that overview is insufficient for typography. Use a registered single-view flip when panes would be too small or expensive. Cancel obsolete work and reject late images. Choose B without committing any A changes. A manual comparison must work offline without inference.

**ST-15 · Deliver.** Connect real profile, intent, paper, black, plates, spots and overprint controls to the production proof path. Keep simulation separate from document values. Follow [the PDF/X-4 production profile](../adr/0016-pdf-x-4-production-profile.md). Carry the reviewed preset, profile, scope, revision and warning evidence into delivery. A relevant edit invalidates approval. Locate and repair returns to the same finding. A blocked export explains why. Output only committed content, excluding handles and unaccepted drafts. Keep cancellation, atomic replacement, geographic export and visual artwork export distinct.

## Completion

**ST-16 · Evidence per change.** In the PR include commit and build, requirements and issue, fixture, exact menu and keyboard path, expected and actual results, tests run and limitations. Put the real native screenshot beside the Studio reference at comparable size, plus the v0.2 specialist board when applicable. Annotate deliberate differences. Include a failure or recovery check. Keep credentials, private paths and sensitive project data out of captures. Follow the normal review and CI rules. No per-issue evidence files.

**ST-17 · Acceptance matrix.** Run these on the same final candidate after old routes are removed. Use disposable documents and preserve prior copies.

| Test | Pass condition |
| --- | --- |
| Tetons, manual and installed local model | Select 1 of 2 matches in 24 reaches, sort and confirm identity. Choose both by name. Hand-place a real town label. Park a 0.8 → 1.2 pt preview, recolor and re-prepare. Only two strokes change. Undo restores width while keeping ink and placement. Choose title B, review, export and reopen. Verify actual file and engine values. Separately deny, stop, conflict and retry. |
| District rate map | Join data with difficult IDs and missing values. Inspect denominator and class totals, link the legend, save a copy and reopen. Compare output counts and symbols. A failed join never silently changes the project. |
| Blank hiking project | Intake local inputs, prepare terrain and contours, edit a route, add frame, profile and linked artwork, review sources and deliver. Inspect both artwork and geographic coordinates. Cancel a workflow midway and recover. |
| Native access | Test both appearances, 800 × 500, 899/900, 1099/1100, full screen, two windows, different backing scales, long and multilingual text, IME, keyboard-only and VoiceOver, contrast, reduced transparency and motion. No lost input, unreachable control or obscured subject. |
| Performance and integrity | Record named hardware, builds, cold/warm timings, p50/p95, memory peaks and cancellation latency against the same baseline. Run at least ten review/resize cycles with terrain and autosave. Pass existing performance gates. Investigate regressions, late swaps, timeouts and memory growth. No stale result may be actionable. |
| Parity and retirement | Resolve every baseline and intervening route. Validate older packages, preferences and relaunch with clean and upgraded profiles. Zero legacy-only destinations, selector conflicts, alternate shell flags or study dependencies. Verify production Debug and Release builds. |

Use `make app-test` and the appropriate targeted native tests, Rust and bridge checks, local-only guard, scene and label budgets and applicable CI workflows per [AGENTS.md](../../AGENTS.md). Mark any missing evidence as outstanding. Keep owner acceptance open until [#1218](https://github.com/johnymontana/better-cartography/issues/1218) records the candidate, result and explicit review. No automatic closure from the planning PR, a screenshot, a mock response or a release qualification in a different milestone.

## Proposed scene contract

**Milestone 21 · design handoff v1.** The [Tetons walkthrough](../../design/studio-v1/SCENES.md) demonstrates the interaction direction. Its Map and 3D Scene studies have separate in-memory histories, a fixed terrain sample and simulated scene publishing. The following requirements describe the proposed product. See [scene routes](studio-routes.md#proposed-scene-routes) for ownership and the [implementation backlog](studio-scenes.md) for dependencies and decisions.

**SC-01 · One document, three modes (ST-03, ST-07).** Put named scenes alongside Map and available Layouts in the project navigator. Keep the mode, editing target and return from a task separate in each window. A scene owns its terrain references, layers and saved views. A frame or publishing profile can refer to a scene. Creating a scene, inspecting it and reviewing a model must work with Layout hidden, zero pages and local inference off. Until a renderer or destination is available, show the scene summary and explain the limitation. Never substitute map review.

**SC-02 · Exploring and saving (ST-06, ST-08).** Orbit, pan, zoom and compare in a temporary window view without changing document history or published results. Show exact target, heading from grid north, tilt below horizontal, view width in metres and height multiplier. A new camera fits the surface facing north at 35° and 1×. The study's 2× compositions are examples. Preserve physical elevations, grid lighting and the plan view. Reset recalls the selected view. Save View creates a new identity. Update lists linked frames and profiles before committing one undoable change.

**SC-03 · Placing a view (ST-10, ST-11).** Place a scene and saved view in a Terrain Frame. Distinguish page placement, terrain contents and pinned type in the selection and inspector. Resizing preserves camera target and width. The first local camera edit leaves the page box fixed and breaks only that frame's camera link. Reset restores inheritance. Preserve sibling frames, shared view, lettering and leaders. Hold unresolved anchors for review with their previous wording and offsets.

**SC-04 · Reviewing and delivering (ST-14, ST-15).** Name the scene, applicable view or page, profile and revision. Compare the saved source with what the recipient will receive. Show retained, baked, approximated, separately packaged and omitted content. Block missing rights and unresolved required items. Reviewing losses grants no permission to write. Recheck the inputs and destination before delivery. Keep prior receipts and files on failure or Stop. A page-only camera edit invalidates its proof. A shared shoreline change invalidates every output that consumes that geometry. Rebuild only on request.

**SC-05 · Native checks still required (ST-05, ST-06, ST-16).** Run the [walkthrough](../../design/studio-v1/SCENES.md#moderator-guide) with keyboard and VoiceOver at 800 × 500 and across both panel breakpoints. Preserve typed values, units, focus, comparison and access to Stop. Open two windows, leave a camera field pending in one and change the same saved view in the other. Show the conflict and offer refresh or discard. Check that a late result cannot change selection or publish. Save a copy and reopen offline to verify scene identity and links. At output resolution inspect fine type and tile boundaries. If the requested quality exceeds the available memory or disk, explain which setting to change and require a fresh proof.
