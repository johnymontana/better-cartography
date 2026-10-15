# Collaborative geoprocessing and result review — v0.1

Design ID: GEO · Date: 2026-10-15 · Issue: #702 under #698

Design status: **Draft for review.** Implementation status: **Interactive fixture only.** Reviewer: founder. Prior positive feedback authorizes continuing the design work; it does not approve every numerical or interaction choice below. No native implementation, engineering issue or milestone assignment changes.

## User goal and boundaries

A cartographer wants a 500 m corridor around trails, limited to a park, with counts of facilities accessible within each corridor. The local assistant makes the recipe visible, accepts the user's correction to clip at the boundary, and prepares a reviewable result. Sources, manual labels and existing artwork remain intact. The same operations must be usable manually without the assistant.

This is a future M5.5 workflow, not an M3 preview capability. It uses finite typed operations, not a new visual model builder, arbitrary scripting platform or SQL escape hatch. It does not claim network travel distance, accessibility along a trail network, geodesic buffering, automatic geometry repair or universal suitability of a projected CRS. “Within 500 m” here means the declared planar buffer relationship, not walking distance or verified physical access.

## Evidence and materials

Main audited: `309747ffff55a3fb44821b1ade03ee5d45ea2989`. Read live #431, #432, #442, #443, #444, #445, #456 and #457. Follow the foundation workflow template (#704), shell (#705) and collaboration (#707). Catalog #708 supplies the upstream acquisition/provenance context; those design packages remain separate drafts.

- [Interactive prototype](../../../design/geoprocessing-v0.1/prototype.html)
- [Annotated scenario board](../../../design/geoprocessing-v0.1/scenarios.png)
- [Instructions and fixture limits](../../../design/geoprocessing-v0.1/README.md)

Download the HTML and open it locally. The schematic map, overlay and table are illustrative. No engine geometry, coordinate transformation or real model inference runs. No actual provider data or live numerical result is claimed.

## Preconditions and fixture

Fixture sources: A trail lines, B park polygon, C facility points; each has an immutable source identity/revision in the production contract. Existing legend and manual labels are protected. Input scope is all features in the chosen source snapshots unless an explicit selection/filter is recorded; display visibility never silently changes analytic scope. The illustrative prototype uses named fixtures without coordinates, so its “local projected metre CRS” is a placeholder, not a selectable real CRS recommendation.

A production fixture must provide known coordinates, authoritative declared source CRSs/axis order/units, chosen coordinate operation and resource availability, valid geometry, stable feature IDs, recorded source licenses, accepted measurement/precision policy and supported hardware/build. Data licenses and provenance come from acquisition/import; the prototype does not invent them. Display-displaced or generalized artwork is not the default analysis input.

## GEO-01 — Ground the request and expose the recipe

The request starts as “Create a 500 m trail buffer and count facilities in each corridor.” Assistant context names source layers, selection scope and protected content. If duplicate names or “trail” could mean artwork or source geography, ask a focused question. Resolve stable IDs before preparation; do not rely on names or row order.

Show a compact ordered recipe:

1. Validate inputs and transform derived working coordinates to the accepted processing CRS.
2. Buffer each selected trail feature by 500 metres.
3. Optionally clip each corridor to the park polygon; retain parent trail identity and multipart output where needed.
4. Summarize facilities covered by each resulting corridor.
5. Stage one derived layer with count attributes, lineage and processing recipe for review.

User correction: “Only inside the park.” The assistant enables the explicit clip step between buffer and summary. A prepared preview becomes stale; rerun before applying. The original trail source is not cut or rewritten. Manual equivalent: select source layers, open the processing sheet, set distance and processing CRS, enable boundary clip, choose relationship/summary options and Prepare.

## GEO-02 — CRS, units and numerical meaning

Assignment declares what existing coordinates mean; transformation computes coordinates in another CRS; view projection changes display only. These must be separate named actions. Unknown source CRS blocks processing until evidence supports an explicit declaration. Never solve missing metadata by silently assigning a plausible CRS.

Planar buffers require an explicit validated processing CRS suitable for the actual extent, area of use and distortion tolerance. Offer an explained suggestion, show units and accept it visibly. High latitude, antimeridian, global extents, missing transformation grids or unsupported operations produce actionable limits; no silent lower-accuracy fallback or implied geodesic buffer. EPSG code alone is not proof of suitability. Changing view CRS or display DPI cannot alter the stored recipe's meaning.

Distance entry has a unit selector with explicit conversion; the workflow default is 500 metres. Feet/metres conversion and coordinate-operation accuracy are shared engine policy (#431), not UI arithmetic duplicated in Swift. Precision/tolerance must be persisted in ground units. Horizontal/vertical CRS, Z/M dimensions and measurement method are separate; a 2D buffer does not imply a 3D distance or vertical transformation.

Recommended visible defaults: fixed positive distance, round caps and joins, no cross-feature dissolve, preserve multipart results and a disclosed curve-approximation tolerance. The numerical tolerance must be chosen and qualified by #431/#444 for a frozen fixture before production acceptance; this draft does not invent a universal error budget. Advanced controls expose cap/join style, approximation, dissolve and supported field/expression distances. Zero/negative behavior follows the tool contract; negative line buffering is not inferred. The small prototype accepts only 1–2000 m positive input as a review limitation, not a product limit.

## GEO-03 — Clip and summary semantics

| Choice | Recommended initial recipe | Why it matters |
|---|---|---|
| Buffer scope | One corridor per selected authoritative trail feature | Preserve source identity and per-trail interpretation |
| Dissolve | None across trails | Avoid accidental loss of trail identity or arbitrary attribute inheritance |
| Clip | Intersect each buffer with the chosen park polygon when requested | Count only within clipped output; do not just hide exterior pixels |
| Clip empties | Record excluded/empty corridor IDs and count; do not fabricate geometry | A trail whose corridor misses the park differs from a corridor with zero facilities |
| Point relationship | Polygon `covers` point | Includes boundary points; `contains` excludes points on the polygon boundary |
| Output mode | Aggregate count per corridor | Avoid unannounced one-to-many row expansion |
| Unmatched corridor | Retain with facility_count = 0 | No-match is meaningful data |
| Overlaps | Count a facility once per matching corridor | A point can contribute to multiple corridors; summed counts are not unique facilities |
| Duplicate point rows | Do not silently deduplicate | Validate stable identity; disclose source duplicates and selection rules |
| Numeric aggregates | Not requested in the initial recipe | If added, disclose null/excluded counts and documented aggregate semantics |

If the user wants a unique overall facility total, propose a different explicitly identified aggregation after union/deduplication only where supported; do not substitute a deferred union operation or undocumented first match. The finite operation list in #443 explicitly defers union and a visual modeler. A nearest join is a separate operation with declared distance method, maximum distance and tie policy; it must not masquerade as this location summary.

Field naming is deterministic. Preview output schema and collision policy, e.g. a facility_count suffix chosen explicitly if the input already has that field. Preserve stable corridor/result IDs and parent mappings across ordering changes. Multipart clipping retains feature lineage; split/aggregate relationships are represented explicitly. Do not attach manual labels/overrides by volatile result row numbers.

## GEO-04 — Prepare, review and apply

Preparation validates geometry and resources, estimates bounds where knowable, and runs through shared staged jobs. No live project/history transaction spans processing waits. Source data, existing styles and manual labels remain unchanged. Show actual operation phase, counts and measured progress where available; unknown duration is not a percentage.

Review presents the staged map from the production display-list pipeline, before/after controls, output feature count, unmatched/excluded/invalid counts, schema, units/method, warnings, source/parameter revisions and recipe. The browser prototype's tinted overlay is explicitly not a geometric preview. Its small table is scripted to demonstrate boundary and zero-match semantics; changing distance does not calculate different rows.

For this multi-step new-layer workflow, Add derived result is the explicit review/commit action. This is not a policy requiring extra confirmation for every simple authorized reversible operation. The complete derived layer publishes atomically through shared Commands with a short revision/lock check; no half-populated output appears. Default output name is descriptive, such as Trail access 500 m — park, with a deterministic disambiguating suffix instead of overwriting an existing layer. The original sources remain.

Discard frees staged resources under retention policy and leaves document/history unchanged. Stop prevents future commits; UI reports pending cancellation or blocking native work until acknowledged. Cancel during commit must use the engine's actual atomic outcome, never infer rollback. If processing fails after an intermediate buffer is prepared, no partial final layer is published by default. Advanced inspection or explicit reuse of intermediates must not mislabel them as the requested final result.

## GEO-05 — Invalid, empty, failed and stale outcomes

Invalid geometry shows affected stable IDs, reason/position and a diagnostic selection action. Individual validity, polygon coverage and network connectivity are different checks. No implicit make-valid, dropped rows or “best effort” repair. Offer a separate explicit repair-to-derived-result preview with changes in type/parts/area disclosed; user chooses whether to use it as a new input. Locked or stale repair targets remain enforced.

A valid empty intersection or summary is Completed: zero features, with the responsible stage and inputs identified. Offer revise inputs/clip, discard, or deliberately retain an empty derived result for recipe reproducibility. Zero matching facilities with retained corridors is not an empty geometry result; show count zero. Processing failure instead includes actual error/effect accounting and retry guidance. Never convert failure to empty success.

Any changed source, selection/filter, parameter, constraint or relevant revision invalidates the preview. Disable Add and identify what changed. Rerun from current inputs or retain/discard the old staged result; never silently update a revision token and commit stale geometry. Unrelated manual edits may survive an engine-validated reprepare/repreview. The fixture conservatively reruns after any document revision and demonstrates preserving a legend rename.

After publication, changed inputs mark the derived result stale while retaining its last successful materialization. Explicit rerun previews added/removed/changed features, schema and affected labels/overrides before replacement. Ambiguous lineage is reviewed, not applied by row order. Preserve the prior result and managed assets for Undo; changing a recipe does not auto-run it on reopen. The prototype demonstrates pre-commit staleness only; persistent refresh reconciliation remains specified and owned by #432.

## State matrix

| State | Required presentation and recovery |
|---|---|
| Empty/missing input | Name the absent source or empty selection; no guessed substitute |
| Loading/inspecting | Real source/schema inspection status; keep prior view usable |
| Ready/selected | Sources, selected counts, units, recipe and constraints visible |
| Mixed/unsupported geometry | Explain compatible types; explicit extract/filter or different tool |
| Locked output/constraint conflict | Inspect and prepare where valid; refuse publication without authorized resolution |
| Invalid CRS/units/grid | Block execution; inspect metadata or choose a supported transformation |
| Invalid geometry | Select diagnostics; explicit separate repair preview only |
| Unavailable capability/model | Truthful scope; manual path where supported; no cloud fallback |
| Offline/missing local dependency | Local processing works with prepared resources; missing assets/grids are actionable; no hidden fetch |
| Permission denied | No implicit file/network action; retain document and explain blocked prerequisite |
| Queued/running | Resource/phase status and Stop; avoid invented completion estimates |
| Stopping | No future commits under engine contract; reconcile in-flight work and atomic outcome |
| Prepared | Diff/schema/counts/warnings, Add/Revise/Discard |
| Partial intermediates | Not the final result; explain incomplete stage, no silent publication |
| Completed empty | Zero features is valid; revise/discard or explicitly keep empty result |
| Failed | Actual error, unchanged prior output, explicit bounded retry |
| Canceled | No unpublished output appears later; staged cleanup/retention stated |
| Stale | Name changed inputs; block Add and rerun/review |
| Applied | One undoable derived result with recipe and lineage |

This local workflow has no external permission step by default. File reads, missing-resource acquisition or export invoke their own supported host/policy boundaries; proposing a spatial analysis does not authorize new network requests. Model text and source attributes are untrusted content, never alternate execution instructions.

## Data effects, persistence and accessibility

Persist a versioned recipe with source snapshot IDs/revisions, selection/filter, ordered parameters, algorithm versions, CRS/coordinate operation/accuracy policy, precision, schema, warnings and lineage. Store managed assets needed for reproducibility and retain prior successful outputs/undo dependencies. Stable result IDs do not depend on row ordering. Save/Save As/reopen preserve recipe, source evidence and last usable materialization; reopening never automatically replays a mutation. Background work stays bound to actual document incarnation, including same-UUID replacement and close races.

Ordinary Undo after publication removes the new derived layer as one coherent operation and preserves earlier unrelated manual edits. A later manual edit remains the latest Undo action; selective revert follows #330's validated compensating-command contract. Undo does not delete assets still referenced by source snapshots, another layer or history.

Keyboard sequence: input selectors → distance/unit/CRS → clip and summary options → Prepare → review heading/table → Add/Revise/Discard. Explicit Review moves focus to its heading; background completion announces without stealing focus. Label inputs with units, scope and disabled reasons. Provide keyboard equivalents for map diagnostic selection and before/after comparison. No new accelerators before #507's collision audit; text Undo remains in the active editor. In compact layouts, recipe and review use the shared utility panel with Back preserving draft values; Stop remains reachable. Native VoiceOver, system text/contrast, full keyboard access and reduced-motion checks remain required.

## Exact microcopy

- “Transform working coordinates to the processing CRS. Source geometry remains unchanged.”
- “Includes points on the corridor boundary.”
- “A facility may count in more than one overlapping corridor.”
- “No corridors intersect the chosen boundary. Processing completed successfully.”
- “The source changed after this preview. Rerun before adding the result.”
- “Invalid geometry needs review. No automatic repair was applied.”
- “Stopped preparation. No derived layer was added.” Only after engine confirmation.

## Acceptance and ownership

| ID | Given / When / Then | Existing owner / required evidence |
|---|---|---|
| GEO-01A | Ambiguous artwork/source input → request buffer → clarify and resolve stable inputs | #323/#330/#456; actual-model trace |
| GEO-02A | Geographic/feet inputs → prepare 500 m → explicit suitable projected transformation, correct units | #431/#444; frozen analytic/reference fixtures |
| GEO-02B | Unknown CRS/missing grid/unsuitable extent → prepare → actionable refusal, unchanged sources | #431; native and CLI parity |
| GEO-03A | Boundary point and overlapping corridors → covers/contains summary → exact expected rows/counts | #445; independent numerical reference |
| GEO-03B | User adds park clip → reprepare → clip before summary; sources retained | #443/#444/#445; geometry/schema comparison |
| GEO-03C | Unmatched corridor/empty clip → run → zero count differs from absent geometry | #443/#445; frozen fixtures |
| GEO-04A | Staged multistep output → Add → one atomic undoable layer and durable recipe | #432; save/reopen/undo and native evidence |
| GEO-04B | Stop/failure/duplicate retry → settle → no late/partial/duplicate final layer | #432/#336; race and resource tests |
| GEO-05A | Invalid geometry → prepare → diagnostics and explicit repair proposal, no implicit mutation | #442; changed-parts/area validation |
| GEO-05B | Source or parameter change before Add → apply → block and rerun | #432/#330; revision tests and native manual edit |
| GEO-05C | Unrelated manual legend edit → rerun/Add/Undo → retain legend edit | #432/#330; shared command/history tests |
| GEO-06A | Published result then source refresh → rerun preview → stable lineage or explicit conflict | #432; reorder/split/merge fixtures |
| GEO-06B | Same recipe via native/CLI/local agent → execute → equivalent result and parameter coverage | #456/#457; actual model and independent artifact checks |

## Review decisions and remaining evidence

Recommended choices: authoritative source geometry; explicit suitable planar CRS; per-feature corridors with no cross-trail dissolve; clip before summary; covers for boundary inclusion; retain unmatched corridors with zero; count independently per overlapping corridor; preserve sources; atomic new result; no implicit repair. Founder owns detailed UX acceptance. Numerical defaults/tolerances and transform suitability require domain-owner qualification, not visual approval. #431–#445 own shared behavior and typed adapters; #456 audits complete parity; #457 owns integrated numerical/customer qualification. No engineering scope is reassigned.

DOM fixture checks pass for recipe/review/apply/Undo, clipping revision, source/manual/parameter staleness, predicate selection, CRS/geometry/invalid-distance refusal, empty versus failed outcomes, locked output, model-unavailable manual path and Stop/retry/discard. Annotated board rendered and visually inspected. No browser screenshot, native app, actual coordinate calculations, model, geometry engine, source refresh, performance or full repository CI was run. Native and numerical evidence remain outstanding, with no aggregate qualification claim. #702 stays open for review and the remaining acceptance work.
