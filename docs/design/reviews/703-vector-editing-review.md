# Precise vector editing with collaborative AI — v0.1

Design ID: VEC · Date: 2026-10-15 · Design issue: #703 under #698

Design status: **Draft for review.** Implementation status: **Interactive SVG fixture, no production changes.** Reviewer: founder. Prior feedback authorizes continuing the design work; detailed interaction decisions remain recommendations until reviewed.

## User goal and boundaries

The cartographer selects a trail representation, adjusts a bend precisely, and asks the local assistant to make the selected bend gentler and its stroke quieter. Labels, legend and source geography remain intact. The result must stay editable and usable without Illustrator; this focused workflow is one part of the complete illustration capability matrix, not proof that the full editor is finished.

This package covers representation editing and shared original-art interaction. Geographic feature correction is a separate explicit mode under #446/#447. Do not turn a visual bend adjustment into an authoritative route edit, or imply that geographic measurements change with illustration edits. It is future M5 design, not a newly enabled M3 preview feature.

## Baseline and review materials

Audited main: `309747ffff55a3fb44821b1ade03ee5d45ea2989`. Read #365, #366, #367, #63, #62, #368, #370, #65, #327, #446 and #447. Use foundation #704, shell #705 and collaboration #707; catalog #708 and processing #710 are related workflows. All remain separate review packages.

- [Interactive vector prototype](../../../design/vector-v0.1/prototype.html)
- [Annotated scenario board](../../../design/vector-v0.1/scenarios.png)
- [Instructions and test limits](../../../design/vector-v0.1/README.md)

The prototype directly edits an SVG curve using pointer, keyboard and numeric controls. It does not run the native application, production geometry commands or local inference. Its source reference is schematic artwork with no real CRS or geographic claim. The assistant is scripted; visual improvement is not model-quality evidence.

## Preconditions and fixture

One frame-local representation has fixed endpoints, a middle node, symmetric Bézier handles and a teal stroke above a cream casing. Initial node: (350,250) fixture points, outgoing handle offset (80,0), incoming offset its negative, inner stroke 4 pt, outer casing total width 8 pt. A dashed reference path, manual label and legend are fixed protected SVG elements. Browser view scaling changes display size, not the stored point values. Limits on coordinates/width in this small fixture are test boundaries, not product requirements.

Production references include document incarnation/revision, source snapshot and geometry revision, stable feature/representation/frame/path/node IDs, selected appearance-slot ID, transform chain, active constraints and effective-value origins. Names and scene-array positions are not mutation targets. For standalone artwork, source linkage is absent and original path geometry is authoritative artwork. For representation edits, source coordinates remain authoritative geography.

## VEC-01 — Selection and edit intent

| Selection | Visible context | Editing behavior |
|---|---|---|
| Nothing | Document/frame context | No fabricated property values or accidental global edit |
| Object/group | Stable object identity, frame, representation vs artwork | Transform whole object/group; drill into a specific path deliberately |
| Feature representation | Source feature, base snapshot, override state | Appearance/displacement/path edits create representation overrides |
| Subpath/segment | Parent path and bounded segment scope | Local geometry controls; highlight endpoints and affected neighboring handles |
| Node/handle | Node ID, coordinate space, mode, numeric values | Direct/numeric movement through shared commands |
| Multiple compatible targets | Count and shared/mixed fields | Explicit common-property edit to eligible targets; display Multiple for mixed values |
| Mixed protected/types | Scope and reasons for ineligibility | No silent partial edit; require narrowed scope or explicit eligible-subset intent |
| Locked/hidden | Explain protection/visibility | Read-only inspection; no implicit unlock/unhide/mutation |

Hit testing must follow inverse transforms, group isolation, clip/mask bounds and semantic artwork IDs. Overlapping objects need deterministic cycling and a hierarchy chooser. Selecting a stroke component targets its appearance slot rather than whichever render primitive was hit. Selecting a feature must not automatically edit its whole layer style. Highlighting distinguishes object selection, node selection, keyboard focus and proposed changes without color alone.

The fixture offers trail-node, protected-label, mixed and empty selection controls. It does not implement general marquee/group/segment hit testing. These remain native requirements under #367. Returning to the same selection after switching away still invalidates a pending fixture proposal; a selection change never silently retargets it.

## VEC-02 — Direct curve editing

Native edit flow: select the representation, enter node editing explicitly, select a node or segment, show Bézier handles and numeric coordinates. Corner, smooth and symmetric modes are named controls. Symmetric constrains opposite handles to equal length and opposing direction; smooth preserves tangent direction with independent lengths; corner permits independent directions. Converting modes previews the changed handles and commits one operation. Adding/deleting nodes, split/join, open/close and reverse follow #63's validated geometry commands with stable IDs.

During a drag, show a transient preview based on the pre-gesture snapshot. Pointer release commits once after revision/lock/constraint validation; Escape, pointer cancellation, lost capture, target change or invalid context restores the pre-gesture state and adds no Undo entry. Production must not hold a live document History transaction throughout a pointer gesture or asynchronous work. If an external edit invalidates the baseline, cancel safely and explain rather than overwrite it.

Numeric point/handle controls show durable frame-local or page points and units. Return/explicit commit groups the edit; invalid/nonfinite input stays visible with an inline explanation. Escape cancels an uncommitted field edit. Pointer and numeric edits must produce equivalent geometry under the same transforms. Coordinates are not viewport pixels; zoom, display scale and DPI cannot rewrite them. The prototype provides explicit Set buttons and only symmetric handles; it does not implement every field commit convention or handle mode.

## VEC-03 — Snapping, nudging and transforms

Recommend a visible snap toggle and inspectable targets (guides, grid, objects, nodes), with the current snap target and coordinate shown during a gesture. Screen-point acquisition tolerance is separate from document coordinate precision and grid spacing. Tie-breaking priorities must be deterministic and documented in #367; a provisional preference is explicit guide/node targets before inferred alignment, subject to native testing. Hidden targets are excluded by default. A locked object may be an explicitly enabled reference without becoming editable. No snap action silently edits a neighbor.

Fixture snapping rounds the middle node to a 10 pt grid; handles stay unsnapped. Arrow keys on the focused node nudge 1 pt; Shift nudges 10 pt. These are proposed initial increments, configurable and subject to the keyboard audit. No arrow handlers intercept a numeric/text editor. Holding a key should coalesce one continuous native nudge session into a coherent Undo; the fixture treats each key event as an edit and does not qualify native autorepeat grouping.

Numeric move/rotate/resize/reflect/shear must expose pivot, aspect constraint, coordinate space and whether strokes/effects scale. Recommend preserving physical stroke/effect sizes for cartographic representation displacement, with an explicit Scale appearance option; original-art scaling follows a visible user preference rather than an invisible mode difference. Transformed/nested/rotated frames require native inverse-transform tests. Snapping, keyboard and transform parameters use shared engine commands, not UI-only geometry behavior.

## VEC-04 — Appearance and typography

Select an appearance slot by stable ID and show effective value plus origin: inherited style, linked symbol style or local override. Reset removes the override to reveal the inherited value; it does not guess a default color. Distinguish frame-local versus layer-wide overrides before applying an edit.

The example trail uses two ordered strokes: cream outer casing and teal inner stroke, with round caps/joins. Production shows the full stack, visibility, units, opacity, blend and relevant dash/marker/profile parameters. Casing can be specified as total outer width or side allowance, but the label must name which. The fixture uses outer total width = inner width + 4 pt (2 pt per side); this relationship is explicit and preserved during proposal edits. It is not a general constraint solver or a claim that production supports linked-width formulas.

Page-point stroke units differ from ground units and object-scaled values. Pattern origin/scale, masks and effect bounds remain editable per #368; #64 owns effects, #370 linked symbol/style behavior. A local edit must not accidentally change all symbol instances. Editing a definition instead previews affected instances. Source-linked geometry/style overrides preserve base revision and provenance under #62.

Manual labels and legend are protected in this scenario. Editing typography is a separate explicit target: distinguish source-linked label override, free point/area/path text, and text-range selection. Font, size, tracking, alignment, path offset and style origin must be inspectable; missing fonts and overset remain visible without losing text. Entering text editing gives the text editor Undo/selection ownership; a node nudge or Delete shortcut must not escape into geometry commands. No outlining or rasterization to make unsupported text appear correct. Full text authoring remains #65 and its native UI owners, not implemented by this curve fixture.

## VEC-05 — Collaborative refinement

1. User selects the middle trail node/segment and asks for a gentler bend and quieter appearance while preserving labels/legend/geography.
2. Assistant captures exact representation/frame/source revision, segment scope and constraints. A vague request spanning multiple candidates asks one focused question. A precise supported width change can execute directly per #330; this subjective geometry/style refinement is proposed first.
3. Preparation changes no live artwork or history. User may continue manual edits or Stop. Production staged preview comes from shared engine/rendering services; the prototype shows a dashed amber SVG proposal.
4. Review names node/handle movement, stroke/casing change, fixed endpoints and protected items. The fixture proposes Y −20 pt, symmetric handle Y offset −10 pt and 2.5 pt inner stroke. These are scripted illustrative changes, not proof of a gentler curve or a cartographically justified displacement.
5. Apply revalidates exact scope, revision, locks and constraints and commits geometry plus appearance as one undoable change. Discard changes nothing. Manual edits or changed selection make the proposal stale; reprepare from current state preserves the new manual baseline.

Protect endpoints and adjacent segments explicitly. Moving a shared node changes both adjacent cubic segments; the diff must disclose that scope. A request confined to one segment cannot quietly alter a neighboring segment through a shared smooth/symmetric handle. If required constraints conflict, clarify or offer a bounded alternative, not a silent switch to corner mode. The fixture's stated target is the middle bend including both adjacent segments.

The preview must show affected geometry at useful zoom, including nearby protected labels. “Preserved” means unchanged content/position/style, not a guarantee that the new line cannot collide with it. Collision/legibility warnings require actual computation or human review, never invented model certainty. Full agent proposal/constraint functionality remains dependent on #330/#508 and #327 enforcement.

## VEC-06 — Source integrity, history and recovery

Representation edits retain base source geometry revision and modified representation. Compatible refresh may retain overrides; changed source geometry with matching feature ID alone does not justify replaying old nodes. Preserve base/local/incoming versions, flag conflict and offer keep prior representation/relink/reset with preview. Frame-local edits cannot leak to another frame. True geographic correction explicitly enters the #446/#447 domain and offers a local editable fork for read-only sources; no provider write-back is implied.

Each completed pointer gesture, numeric commit and applied agent proposal is one appropriate undoable command group. Cancel creates none. Ordinary Undo follows latest history; a newer manual edit remains newer. Selective agent revert uses validated compensation and conflict review per #330, never overwrites a later value blindly. Reopening restores durable paths, appearances, source links and unresolved decisions without restarting proposals. Retain source/assets needed for Undo.

## State matrix

| State | Required presentation / next step |
|---|---|
| Empty document/selection | Create/select artwork; no false selected target |
| Loading/hit inspection | Show actual availability; never substitute stale render indices |
| Ready/node/segment selected | Mode, stable target, units, handles and protected scope visible |
| Mixed selection | Mixed values and eligible targets; no silent partial edits |
| Locked/hidden | Explain protection; inspect or explicitly change target |
| Invalid coordinates/transform | Inline validation; no partial mutation or nonfinite geometry |
| Unsupported handle/tool/capability | Truthful limit; supported manual alternative where available |
| Model unavailable | Manual editor remains usable; no cloud fallback/download |
| Offline/missing assets/fonts | Local edits work when dependencies are present; identify missing resources without substituting silently |
| Permission denied | No new file/resource effect; existing document retained |
| Gesture preview | Transient path; release commits, Escape/cancel restores |
| Agent queued/preparing | Actual phase and Stop; document stays editable |
| Stopping | Enforce engine no-future-commit rule and report actual outcome |
| Proposal ready | Before/after geometry/appearance diff, Apply/Revise/Discard |
| Stale | Disable Apply; explain changed scope and reprepare |
| Failed/partial | Geometry+appearance proposal applies atomically or not at all; report earlier independent committed operations separately |
| Canceled | No canceled gesture/proposal appears later; preserve prior edits |
| Applied | Named affected representation and command group; Undo available |
| Source-refresh conflict | Retain local work and old baseline; review incoming data explicitly |

Not all states are simulated. In particular, full text/masks/groups, corner/smooth modes, multi-frame refresh, failed engine commits, resource admissions and actual model outcomes need implementation evidence. No mutation/network permission dialog is required for every local reversible illustration edit.

## Accessibility and compact layout

Canvas has a keyboard-accessible semantic object/node list with named coordinate values; it cannot rely solely on painted handles. Numeric controls provide an equivalent to every supported pointer edit. Focus ring differs from selection, snap and proposal highlighting. Escape cancels only the active interaction and returns focus predictably. Keep menu commands discoverable and defer new accelerator assignment to #507. VoiceOver announces target/mode and final committed coordinates rather than every pointer sample. Background proposal completion announces without stealing focus.

Compact windows use the shared Inspector/Assistant utility area from #699, retaining selection when switching. Stop and active edit-mode status remain available. System contrast, reduced motion, text scaling, accessibility hit areas and small-handle usability need actual native review. The browser SVG's focusable elements and DOM tests are not VoiceOver or native pointer proof.

## Acceptance mapping

| ID | Given / When / Then | Owner / evidence |
|---|---|---|
| VEC-01A | Overlapping transformed art → select object/node → stable correct target, no render-index identity | #367; native hit tests at multiple zooms/rotations |
| VEC-01B | Mixed/locked targets → edit → explicit refusal/narrowing, protected objects unchanged | #367/#327; constraint and native fixtures |
| VEC-02A | Multiple drag samples → release → one Undo restores exact baseline | #63/#367; session and native gesture tests |
| VEC-02B | Drag → Escape/capture loss/context change → no mutation/history entry | #63/#367; native cancellation/race evidence |
| VEC-02C | Pointer vs numeric handle edit → commit → equivalent geometry with correct mode constraints | #63; analytical curve and native tests |
| VEC-03A | Snap/nudge in rotated/scaled frame → commit → explicit units, stable geometry, usable focus | #366/#367; coordinate and native evidence |
| VEC-04A | Change inner stroke slot → inspect → correct casing/origin, unrelated appearance preserved | #368/#62; canvas/SVG and save/reopen |
| VEC-04B | Protected labels/text editor active → agent edit/nudge → constraints and text focus preserved | #327/#65/#507; actual native interaction |
| VEC-05A | Subjective bend request → proposal → live path unchanged until validated Apply | #330/#501/#508; real staged render and command evidence |
| VEC-05B | Manual edit/selection change during preparation → Apply old proposal → refuse and retain manual work | #323/#330/#508; revision and native scenario |
| VEC-06A | Representation edit → export GIS/refresh → source coordinates retained, incompatible nodes conflict | #62; source/representation comparison |
| VEC-06B | Request geographic correction → enter separate mode → local fork and explicit source-edit semantics | #446/#447; distinct native workflow |

## Decisions and validation

Recommended defaults: representation mode for cartographic refinement, explicit source-geography mode; stable node/appearance targeting; one Undo per gesture; source/labels/legend protected by explicit constraints; grid snapping opt-in; visible physical units and appearance scaling policy; conservative stale-proposal rejection. Founder owns detailed UX approval, domain owners geometric/coordinate feasibility, and #365 the complete product coverage matrix. The focused path demo does not close full Illustrator-replacement acceptance.

DOM/SVG checks pass for multiple-sample pointer gesture grouping, Undo/Redo, Escape, grid snapping, symmetric handles, keyboard nudges, staged proposal/apply, manual/selection staleness, lock refusal, unavailable-model manual editing and Stop; the source reference remains byte-identical. The scenario board is rendered and visually inspected. No browser screenshot, actual native app, GPU/render parity, numerical tolerance qualification, model evaluation, VoiceOver, customer review or full repository CI ran. Those remain explicit gates. #703 stays open; implementation PRs should cite the approved design revision once reviewed.
