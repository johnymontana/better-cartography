# GEO — Collaborative geoprocessing

> **Studio UI · milestone 20.** Use the [Studio contract](../studio.md#catalog-and-processing) for the replacement. This earlier reference retains its original scope and behavioral requirements.

> **Native reference (v0.3):** [native concept v0.2](../../../design/native-v0.2/README.md), boards 09–10. Adoption: M3.5 terrain recipes, then M5.5 #432/#443 per the [adoption plan](../reviews/698-native-adoption-plan.md).

Draft v0.1 · #702 · Approval pending · Implementation status: not assessed.
Engineering: #431/#432/#442/#443/#444/#445; parity/qualification #456/#457; proposals #330.

## Goal and fixture

Find facilities within a 500 m trail corridor inside a study boundary. Use small known trail/point/polygon fixtures with documented CRS, units and expected geometric results. Illustrative buffers in marketing assets are not calculated evidence.

## Proposed flow

1. Select trail, facility and boundary layers. Expose selected IDs, geometry types and current CRS.
2. Ask for nearby facilities. Assistant proposes working-copy projection, 500 m buffer, boundary clipping and a named spatial predicate/join.
3. User restricts scope and preserves originals. Plan visibly updates the inputs, area, units and output layers.
4. Review each operation, dependency and parameter. Explain CRS assignment versus transformation and planar versus qualified geodesic meaning; do not silently select invalid units.
5. Preview using a staged computation where supported. Label sampled/approximate previews and their limits. Review output schema, unmatched/multiple-match policy and naming.
6. Apply validated plan through shared jobs. Publish outputs atomically as the engineering contract specifies; show actual counts/results and retained provenance.

## Requirements and recovery

GEO-001: A distance parameter includes physical units and suitable coordinate semantics; refuse ambiguous/unsupported CRS with an actionable choice.
GEO-002: Invalid geometry is surfaced; repair is a separate explicit operation preserving originals. No implicit data correction.
GEO-003: Define whether clipping affects the corridor, facilities or both, the boundary predicate, join cardinality, duplicate policy and zero-match behavior before acceptance. Recommended first scenario: clip corridor to boundary, return facilities satisfying the qualified intersects predicate; review exact boundary cases with #445.
GEO-004: Manual input/source edits before Apply invalidate dependent results. Recompute/review rather than apply stale geometry.
GEO-005: Cancel/failed stages do not publish incomplete layers as successful output. Distinguish empty success from failure and partial external side effects from document effects.

## Input, persistence and review

Each plan row is keyboard navigable and exposes input/output, unit and validation state to VoiceOver. Adjusting a parameter moves focus predictably; job announcements are bounded. Store recipe/input lineage per #432; never add a second processing engine in UI or model prose.

Acceptance fixtures: correct 500 m result; angular-CRS misuse; missing transform resources; invalid geometry; overlapping buffers/duplicate matches; empty result; cancellation; changed input before Apply; successful undo/reopen. Exact owners and analytical oracles must be linked before design approval.

Open decision: plan editor location. Recommend an expandable operation list beside a shared result preview rather than burying consequential parameters in chat bubbles. Prototype compact and wide variants.
