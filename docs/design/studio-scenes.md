# Studio · 3D scenes and publishing

[Milestone 21](https://github.com/johnymontana/better-cartography/milestone/21) · [Owner acceptance #1229](https://github.com/johnymontana/better-cartography/issues/1229) · [Try the prototype](../../design/studio-v1/SCENES.md) · [Interaction contract](studio.md#proposed-scene-contract) · [Routes](studio-routes.md#proposed-scene-routes)

**Design handoff v1 · 30 December 2026.** The owner endorsed the three-mode direction. The proposed SC-01–05 details still need native verification. On 2026-12-31 the owner selected milestone 21 for implementation in full; [#1267](https://github.com/johnymontana/better-cartography/issues/1267) stays open as the owner's gate and implementation proceeds while it is open. This companion to [PR #1273](https://github.com/johnymontana/better-cartography/pull/1273) uses Studio at [51a9587e](https://github.com/johnymontana/better-cartography/tree/51a9587e5b7e9fa7f2208b1fbc4e037f423fb635) and the [v2 proposal and research](https://github.com/johnymontana/better-cartography/tree/8f3384016852ce6cc0d5603afafa31930fee1d55/docs/design/3d-scenes). Recheck the live shell and issue bodies before work. [AGENTS.md](../../AGENTS.md), [PLAN.md](../../PLAN.md) and the [Studio UI schedule](studio-roadmap.md) retain their existing order for the other milestones.

> **Status 2026-12-31.** The selection covers the whole milestone, so steps 2 and 3 below no longer decide whether work starts, and "conditional on A01" further down is historical. The steps stay as the discovery still owed on #1267. The dependency register is unchanged.

## What to decide next

1. **Finish the design handoff.** Review the plan, references, rights and reproducibility in [#1223](https://github.com/johnymontana/better-cartography/issues/1223) through #1273. Review this extension alongside it. Run the [Mac study](../../design/studio-v1/SCENES.md#mac-handoff) and record the build, missing evidence and any differences from the browser in the PR.
2. **Test one paid revision.** After the handoff, use the [two-brief worksheet](../../design/studio-v1/REVISION-STUDY.md) under [#420](https://github.com/johnymontana/better-cartography/issues/420). The guide author and artist correct the same shoreline. Compare their current tools, an aligned elevation kit and the proposed scene. A01 needs an affirmative owner decision on use, limits, budget and timing. A deferral leaves implementation paused. Keep [terrain inspection #88](https://github.com/johnymontana/better-cartography/issues/88) separate.
3. **Fund a bounded test first.** If selected, build the foundation through A02. One change should update both an internal 1× model and a 2× illustration on request while preserving the camera. A02 decides whether to continue, revise or stop. Prioritize the GLB artist handoff and linked print after a positive result. Obtain separate scope decisions for survey products, web, flight processing and fabrication.
4. **Qualify each increment.** Use the [shared engineering obligations](https://github.com/johnymontana/better-cartography/blob/8f3384016852ce6cc0d5603afafa31930fee1d55/docs/design/3d-scenes/README.md#implementation-contract) and plan §§26, 29–31 throughout. Keep a separate branch and PR per issue. Capture verification, screenshots, skips and intentional deviations there. Completing an early increment leaves the full-suite acceptance open.

## First production change

**S01 · [#1269](https://github.com/johnymontana/better-cartography/issues/1269) · conditional on A01.** Start with a protected copy of the prepared Tetons project, zero pages, Layout hidden and inference off. In Workbench choose Scenes › New 3D Scene, pick prepared terrain, check extent and units, name it, Save a Copy, then reopen offline. A scene summary is enough. Rendering begins in S03.

| Boundary | Implementation and check |
| --- | --- |
| Project and storage | Extend [project.rs](../../engine/crates/carto-core/src/project.rs) with stable scene identity, source and generation, CRS, crop, style scale and revision. Allocate the next compatible schema on first durable use. Update [package I/O](../../engine/crates/carto-session/src/package_io.rs), generated [schemas](../../schemas/README.md) and fixtures. Reject invalid bounds, duplicate IDs and incompatible readers. Preserve old projects and the original on migration failure. |
| One mutation path | Implement create and rename as reversible Rust commands. Expose through carto-session, typed UniFFI, CLI and the local capability registry. Test identity across Undo, Redo and reopen, and rejection of stale or locked writes. Keep the same operation available manually. |
| Native routing | In [StudioWindow](../../app/Sources/Document/StudioWindow.swift) replace the map/layout assumption with a typed editing target per window. Handle [commands](../../app/Sources/Document/StudioCommands.swift), task return, [Ask](../../app/Sources/Agent/StudioAskSubject.swift) and [Proof Room](../../app/Sources/Document/StudioReview.swift) explicitly. A scene without a page stays a scene. Explain unavailable actions. |
| Review | Check two windows, keyboard focus, VoiceOver and missing terrain. Reopen with the same scene ID, name, units, extent and source link. Verify zero pages and unchanged 2D output. Include the CLI result and click path beside the matching study view. |

## Proposed architecture decisions

These are design choices to confirm with the implementing teams. Record contract changes in [ADRs](../adr/README.md) before adoption. The browser and WebKit fixture remain isolated from the product.

| Decide by | Proposed boundary | Failure to test |
| --- | --- | --- |
| S01 · SC-01 | Store scenes independently of pages. Windows own mode, task origin and transient camera. Frames and profiles reference stable IDs. Keep immutable source generations alive through Undo and copies. See ADRs 0003, 0009 and 0012. | Deleting a page loses its scene, or a scene shortcut edits the parked map. |
| S03–05 · SC-02 | Use a local metric origin in double precision, shared edge samples and a deterministic cell diagonal and depth rule. Resolve geometry upstream of the display list. Compare Metal against an independent CPU projection. Persist view width in metres and the physical pivot. See ADR 0002. | False bridges over voids, drift at large coordinates, or exaggerated pick heights. |
| S09–10 and P01–04 · SC-03 | Link geography by stable key, generation and geometry signature. Keep paper offsets and leaders separate from world anchors. Hold ambiguous matches for repair. See ADR 0015. | A row reorder, feature split or new triangulation moves hand lettering. |
| E01–03 · SC-04 | Fingerprint only consumed inputs. Filter private fields before derivation. Journal a bounded off-lock build from an immutable snapshot. Recheck revision, approval, destination and cancellation at atomic promotion. Keep receipts private. See ADR 0013 on revocable admission. | Stop, replacement, disk exhaustion or a crash promotes a stale result or destroys the prior delivery. |
| A02 and P06 · SC-04–05 | Solve type globally, project onto one page lattice, trim guarded tiles and measure through encoding. Keep full-resolution output independent of the preview mesh. Use ADR 0016 for P10. | A 7,200 × 10,800 plate fits in tiles but exhausts memory in the writer. Compare seams, fractional edges and two tile sizes. |

## Feasibility check

Use an editable copy of the [Tetons lakes](../../testdata/tetons/lakes.geojson). Move a visible Jenny Lake shoreline vertex (text key `gnis_id` = `01590084`) across a known control. Feed the changed geometry into both probes. Decode the GLB independently and compare the projected boundary against a held-out crop control within 0.25 output pixel. Check true scale, occlusion, unchanged camera and unrelated anchors. A changed checksum alone says nothing about the boundary.

Before measurement, agree on the named Macs, quality, peak CPU/GPU memory, temporary storage and time limits. Inject low memory, Stop during preparation and a superseding edit. Measure writer peaks and recovery, record the backend choice and revise the estimate. A02 uses internal probes. After P04 repeat with live pinned lettering. P11 requires actual recipient proofs.

## Dependency register

All 64 milestone issues were open at review. The 62 tasks below share two tracking issues. **Handoff** means [#1223](https://github.com/johnymontana/better-cartography/issues/1223), the documentation prerequisite for A01. **Index** [#1229](https://github.com/johnymontana/better-cartography/issues/1229) records owner acceptance and never blocks a child. [#89](https://github.com/johnymontana/better-cartography/issues/89) owns the external 2D web baseline. The 60 base tasks feed Q06. G04 and G05 each need separate approval and a named recipient.

Read **Needs** as direct dependencies from the issue, using milestone 21 codes throughout. A **human** task needs evidence and a positive disposition to unlock work. The table groups tasks by product, so independent rows can proceed together within the selected scope. In particular, split S04 and S07 after S03, run A02, E03 and Q01 after E02, and begin Q02 and Q03 when their inputs exist. P01 and G01 have different prerequisites. P07–09 can proceed in parallel after P06.

The right column names the nearest study control or a missing design, followed by a production check. Every row still needs the linked acceptance tests. Run the [offline checks](../../design/studio-v1/README.md#verify-the-handoff) after editing the graph.

### Select the first release

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [A01 · #1267](https://github.com/johnymontana/better-cartography/issues/1267) · human | Handoff | Select a bounded first release using two real revision briefs | Study · Time baseline corrections and review the two briefs with three practitioners. Identify who would pay for the next revision. |

### Scene foundation

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [S01 · #1269](https://github.com/johnymontana/better-cartography/issues/1269) | A01 | Save and reopen a named scene without creating a page | Workbench · New Scene and Rename are in memory. Add durable identity, missing-source recovery and offline reopen. |
| [S02 · #1271](https://github.com/johnymontana/better-cartography/issues/1271) | S01 | Inspect a verified elevation surface and its gaps | Workbench · Replace the fixed source card with measured coverage, datum, units, validity and raw heights. Reject unsupported transforms. |
| [S03 · #1275](https://github.com/johnymontana/better-cartography/issues/1275) | S02 | View a bounded terrain mesh from above and at a tilt | Viewport · Compare 90° and 25° projections against independent controls within 0.25 px. Check tile edges and voids. |
| [S04 · #1277](https://github.com/johnymontana/better-cartography/issues/1277) | S03 | Orbit, pan, pick and reset a scene using pointer or keyboard | Camera · Keep navigation transient. Add original-height picks, unknown hits and a movable pivot. Verify numeric and spoken units. |
| [S05 · #1278](https://github.com/johnymontana/better-cartography/issues/1278) | S04 | Save, recall and safely edit multiple scene views | Saved Views · Extend Save, Reset and Update to persisted IDs, rename, duplicate, locks and a complete affected-view list. |
| [S06 · #1279](https://github.com/johnymontana/better-cartography/issues/1279) | S01, S05 | Duplicate scenes and resolve their references before deletion | New design · Show copy, rebind and cancel with affected consumers. Undo must restore the entire reference graph. |
| [S07 · #1280](https://github.com/johnymontana/better-cartography/issues/1280) | S03 | Style a scene with linked terrain, water masks and relief | Layers · Replace three visibility toggles with linked and overridden recipes. Check lake registration and prevent double shading. |
| [S08 · #1281](https://github.com/johnymontana/better-cartography/issues/1281) | S04, S07 | Navigate large scenes under a bounded preview budget | Viewport · Bound tile refinement and readback. Test pressure, device loss, canceled reads and late completions on the named Macs. |
| [S09 · #1283](https://github.com/johnymontana/better-cartography/issues/1283) | S05, S07 | Bind a route, marker and area to the correct surface | New design · Bind explicit geometry and surface roles. Check a ground route, a relative and an absolute point, and a draped area. |
| [S10 · #1286](https://github.com/johnymontana/better-cartography/issues/1286) | S06, S09 | Relink changed geography without losing manual anchors | New design · Preview affected anchors and resolve a split feature. No silent reassignment by row or triangle. |

### Publishing and feasibility

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [E01 · #1297](https://github.com/johnymontana/better-cartography/issues/1297) | S05, S07, S10 | Save independent publishing profiles and inspect stale outputs | Proof Room · Persist independent settings. A page-only edit stales its proof. Editing shared water stales both consuming profiles. |
| [E02 · #1298](https://github.com/johnymontana/better-cartography/issues/1298) | E01, S08 | Cancel, retry and verify a staged scene build | Proof Room · Replace simulated Stop, retry and receipt with a staged writer. Inject disk, crash and late-commit failures. |
| [E03 · #1299](https://github.com/johnymontana/better-cartography/issues/1299) | E01, E02 | Review layer losses and restrict what leaves the project | Proof Room · Extend What carries over to per-element decisions. Block unresolved rights and scan distributed bytes. |
| [A02 · #1300](https://github.com/johnymontana/better-cartography/issues/1300) · human | E02, S09 | Prove one geometry edit can regenerate a GLB and a large proof crop | Engineering · Verify two internal outputs against independent controls on named hardware. Record limits and a proceed, revise or defer decision. |

### Artist handoff

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [G01 · #1301](https://github.com/johnymontana/better-cartography/issues/1301) | A02, E03 | Export a true-scale GLB surface without a layout | 3D model · Replace the model preview with true-scale GLB. Verify scale, axes, gaps and a 40 km ramp to 1 cm. |
| [G02 · #1302](https://github.com/johnymontana/better-cartography/issues/1302) | G01, S09 | Open a textured GLB with editable named objects in Blender | 3D model · Validate UVs, named objects and relighting offline in Blender and a second viewer. Run Khronos validation. |
| [G03 · #1303](https://github.com/johnymontana/better-cartography/issues/1303) | G02 | Deliver an artist kit with registered layers and a handoff manifest | New design · Package registered elevation, tint, masks and manifest. On a clean machine replace tint and check alignment within half a cell. |

### Linked print

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [P01 · #1311](https://github.com/johnymontana/better-cartography/issues/1311) | A02, S06 | Place a saved view in a Terrain Frame and override its camera locally | Drawing Board · Move and edit linked frames. Extend the one-frame guide to rotation, clipping, multiple frames per page and reopen. |
| [P02 · #1312](https://github.com/johnymontana/better-cartography/issues/1312) | P01, S09 | Compare camera bearings against required visible landmarks | Compare bearings · Check the four required anchors separately from lake area. Add unknown and borderline states, with explicit Apply. |
| [P03 · #1313](https://github.com/johnymontana/better-cartography/issues/1313) | P02 | See a cased route disappear correctly behind ridges | New design · Split the cased trail at depth transitions and keep dash phase. Check visible and hidden lengths against a twin ridge. |
| [P04 · #1314](https://github.com/johnymontana/better-cartography/issues/1314) | P02, S10 | Pin a lake name and keep its leader attached through revisions | New design · Pin lettering and leaders to approved anchors. Check point size at 1× and 2×, manual offsets and untouched siblings. |
| [P05 · #1315](https://github.com/johnymontana/better-cartography/issues/1315) | P03, P04, E03 | Repair blockers and distinguish a draft from a final proof | Preflight · Extend Edit this frame to exact findings, visibly marked Draft and blocked Final. A mask change revokes approval. |
| [P06 · #1316](https://github.com/johnymontana/better-cartography/issues/1316) | P05, E02 | Proof a 24 × 36 inch terrain plate at 300 ppi within a fixed budget | Engineering · Test a rotated 24 × 36 inch frame at 300 ppi across two tile sizes and the complete writer lifetime. |
| [P07 · #1317](https://github.com/johnymontana/better-cartography/issues/1317) | P06 | Export a seamless full-size PNG proof | Print & image · Independently decode the full PNG, including strip edges, profile and resolution metadata. |
| [P08 · #1318](https://github.com/johnymontana/better-cartography/issues/1318) | P06 | Export a self-contained SVG with editable vector overlays | Print & image · Reopen standalone SVG in a vector editor and a second renderer. Check vector overlays and embedded plates. |
| [P09 · #1319](https://github.com/johnymontana/better-cartography/issues/1319) | P06 | Export mixed plan and oblique frames to production PDF | Print & image · Verify mixed plan and oblique frames, boxes and searchable type in two PDF readers. Restrict geographic metadata to eligible plan content. |
| [P10 · #1320](https://github.com/johnymontana/better-cartography/issues/1320) | P09 | Produce and independently preflight a PDF/X-4 terrain page | Print & image · Check mixed inks and separations. Require independent PDF/X-4 preflight before qualification. |
| [P11 · #1321](https://github.com/johnymontana/better-cartography/issues/1321) · human | P07, P08, P10 | Qualify real publication proofs and measure revision time | Field test · Target at least 25% lower median paired revision time per brief with no quality regression. Compare all four writers. |

### Survey products

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [D01 · #1306](https://github.com/johnymontana/better-cartography/issues/1306) | S10, A02 | Import an orthomosaic, DSM and ground grid as distinct products | New design · Distinguish imagery, surface and ground products, date, rights and gaps. Check half-cell placement and offline reopen. |
| [D02 · #1307](https://github.com/johnymontana/better-cartography/issues/1307) | D01 | Inspect an imported textured cliff in OBJ or GLB format | New design · Preview a textured arch including its underside in both formats. Preserve UV seams and source orientation. |
| [D03 · #1308](https://github.com/johnymontana/better-cartography/issues/1308) | D01 | Check flight registration against withheld survey points | New design · Separate fit points from withheld checks. Display ground residuals and withhold metric status when evidence is insufficient. |
| [D04 · #1309](https://github.com/johnymontana/better-cartography/issues/1309) | D02, D03, S09 | Insert a reviewed high-detail site into regional terrain | New design · Clip the replacement footprint. Check both canopy and ground picks, seam continuity and unchanged terrain outside. |
| [D05 · #1310](https://github.com/johnymontana/better-cartography/issues/1310) | D04 | Compare two flight dates and reversibly replace a site | New design · Compare dates and adopt a new site in one of two scenes. Reopen and undo without shifting labels. |

### Interactive web

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [W01 · #1329](https://github.com/johnymontana/better-cartography/issues/1329) | A02, E03, #89 | Author a portable terrain tour and review its public content | Interactive web · Extend field selection to tour stops, bounded cameras and a public-content review. Verify #89 first. |
| [W02 · #1330](https://github.com/johnymontana/better-cartography/issues/1330) | W01 | Inspect a tiled DEM with continuous routes and safe lower zooms | Engineering · Decode adjacent and parent tiles including negative heights. Check route continuity at every zoom. |
| [W03 · #1331](https://github.com/johnymontana/better-cartography/issues/1331) | W02 | Explore a terrain tour in a self-contained MapLibre viewer | New design · Navigate the portable terrain viewer with keyboard and pointer. Check ridge occlusion and an accessible alternative. |
| [W04 · #1332](https://github.com/johnymontana/better-cartography/issues/1332) | W03, D04, G02 | Publish an interactive mesh tour that preserves an overhang | New design · Inspect the underside of a mesh arch. Test frontmost picks and a text alternative for hidden features. |
| [W05 · #1333](https://github.com/johnymontana/better-cartography/issues/1333) | W03 | Verify and update a versioned static website on a separate host | Deployment · Check two static versions below a subpath, byte ranges, caches and external requests. Upload remains separate. |
| [W06 · #1334](https://github.com/johnymontana/better-cartography/issues/1334) · human | W04, W05 | Qualify terrain and mesh viewers on desktop and mobile browsers | Field test · Test both viewers on desktop and mobile. Measure the first usable terrain view and full mesh load separately. |

### Local flight processing

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [D06 · #1322](https://github.com/johnymontana/better-cartography/issues/1322) | D05, A02 | Inventory hundreds of drone photographs without changing the originals | New design · Review 480 inputs, defect flags and exclusions. Relink by hash and verify unchanged originals. |
| [D07 · #1323](https://github.com/johnymontana/better-cartography/issues/1323) · human | D06 | Qualify one user-installed local photogrammetry worker and its limits | Engineering · Evaluate one pinned local worker, licensing, restart semantics and measured resource limits. Record support or defer. |
| [D08 · #1324](https://github.com/johnymontana/better-cartography/issues/1324) | D07, E02 | Plan a private local reconstruction and approve resource use | New design · Show selected files, byte budget and approval before local transfer. Compare the real worker with a test double. |
| [D09 · #1325](https://github.com/johnymontana/better-cartography/issues/1325) | D08, D03 | Inspect camera alignment, correct control and retry a disconnected flight | New design · Recover a disconnected flight. Show image error separately from ground checks and invalidate affected later stages. |
| [D10 · #1326](https://github.com/johnymontana/better-cartography/issues/1326) | D09, D02 | Build and inspect selected dense products from aligned photos | New design · Inspect the requested dense outputs. Verify masks, extent and units before reuse or adoption. |
| [D11 · #1327](https://github.com/johnymontana/better-cartography/issues/1327) | D10, D05 | Stop a flight job, recover after restart and adopt reviewed products | New design · Show Stop and restart by stage. Reconnect without duplicate work and reopen adopted products without the worker. |
| [D12 · #1328](https://github.com/johnymontana/better-cartography/issues/1328) · human | D11, G02 | Qualify a real 480-photo flight and a deliberately broken variant | Field test · Measure a permitted 480-photo flight and broken variant. Report every input, seam and known limit. |

### Physical relief

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [B01 · #1335](https://github.com/johnymontana/better-cartography/issues/1335) | A02, E03 | Size a physical relief and compare true and exaggerated heights | Physical relief · Extend the illustrative bed check with scale, base and cutaway. Verify the 240 × 160 mm example independently. |
| [B02 · #1336](https://github.com/johnymontana/better-cartography/issues/1336) | B01 | Inspect a watertight solid before sending a relief to a slicer | New design · Require a void policy. Verify positive volume, oriented edges and absence of self-intersections. |
| [B03 · #1337](https://github.com/johnymontana/better-cartography/issues/1337) | B02, S09 | Emboss a trail or cut a groove and review a tactile key | New design · Compare emboss and groove samples. Verify clearance and a tactile key in monochrome. |
| [B04 · #1338](https://github.com/johnymontana/better-cartography/issues/1338) | B03 | Split an oversized relief into numbered parts that fit together | New design · Number parts and preview joins on a 220 mm bed. Check assembled heights and trail continuity. |
| [B05 · #1339](https://github.com/johnymontana/better-cartography/issues/1339) | B02 | Open a dimensioned 3MF relief in two independent slicers | Physical relief · Generate 3MF in millimetres. Open in two slicers without repair and verify part dimensions. |
| [B06 · #1340](https://github.com/johnymontana/better-cartography/issues/1340) | B04, B05 | Export a multipart STL kit and compare it with 3MF | New design · Compare multipart STL and 3MF bounds within 0.1 mm. Match numbering to the assembly diagram. |
| [B07 · #1341](https://github.com/johnymontana/better-cartography/issues/1341) · human | B06 | Qualify physical fit and tactile interpretation with a printed coupon | Field test · Print and measure a coupon. Test physical fit and tactile route finding with participants. |

### Protection and qualification

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [Q01 · #1343](https://github.com/johnymontana/better-cartography/issues/1343) | S06, E02 | Open a protected project copy, recover it and hand off a static alternative | Recovery · Test protected copies and independent static handoffs offline. Older readers must refuse unknown editable content safely. |
| [Q02 · #1344](https://github.com/johnymontana/better-cartography/issues/1344) | P04, E03 | Ask the local assistant to compare views without moving pinned type | New design · A local suggestion compares views with pinned type untouched. Verify CLI parity and one Undo. |
| [Q03 · #1345](https://github.com/johnymontana/better-cartography/issues/1345) | P05, G02 | Complete a scene edit and delivery with keyboard and VoiceOver | All modes · Complete a revision by keyboard and VoiceOver at 800 × 500 and both breakpoints. Include Stop. |
| [Q04 · #1346](https://github.com/johnymontana/better-cartography/issues/1346) | G03, P10, D11, W04, W05, B06 | Rebuild four deliveries from one scene after a reflight and a shoreline edit | Integration · Rebuild model, page, web and relief from one source change. Verify selective staleness after a local edit. |
| [Q05 · #1347](https://github.com/johnymontana/better-cartography/issues/1347) | Q04 | Audit distributed bytes and recover from interrupted deliveries | Integration · Audit distributed bytes with known leaks as controls. Rehearse failed delivery and recovery. |
| [Q06 · #1348](https://github.com/johnymontana/better-cartography/issues/1348) · human | P11, D12, W06, B07, Q01, Q02, Q03, Q05 | Review the complete signed release and rehearse recovery | Owner review · Record signed builds, hardware, measured limits, reader versions, recovery and decisions by destination. |

### Optional formats

| Issue | Needs | User outcome | Studio reference and work left |
| --- | --- | --- | --- |
| [G04 · #1304](https://github.com/johnymontana/better-cartography/issues/1304) | G03 | Preview a tabletop USDZ in an approved Apple viewer (optional) | Optional · Verify a 240 mm object, orientation and viewer auto-resizing on an approved Apple device. |
| [G05 · #1305](https://github.com/johnymontana/better-cartography/issues/1305) | G02 | Hand off OBJ and MTL to a named legacy recipient (optional) | Optional · Move the bundle to a path with spaces. Verify relative resources, scale and materials in the named importer. |
