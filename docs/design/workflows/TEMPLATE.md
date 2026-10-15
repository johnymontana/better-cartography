# Workflow title

Design ID / version / date:
Design status: Draft | Reviewed | Approved for implementation | Superseded
Implementation status: Not assessed | Not started | Partial | Implemented | Verified
Design issue / engineering owners / reviewer / approval evidence:

## User goal and boundaries
Audience, real task, success outcome, supported build scope, explicit non-goals. Distinguish current availability from target behavior.

## Preconditions and fixture
Document/source revision, data provenance/license, CRS/units, selection, constraints/locks, model/capability availability, permissions, hardware assumptions. Identify a permissioned test fixture; mock data must be labeled.

## Screen and interaction sequence
For every step: user action, visible UI, assistant contribution, shared command/job contract, expected state and next options. Include manual equivalent. Link annotated layouts and prototype revision.

## State matrix
Empty/loading/ready/selected/mixed/locked/invalid/unavailable/offline/permission-denied/queued/running/stopping/partial/failed/canceled/stale/applied. Mark inapplicable states with rationale; do not silently omit.

## Data and document effects
Affected IDs/properties, retained sources, staged versus committed output, provenance, atomicity, undo boundaries, external effects, save/reopen and conflict behavior.

## Accessibility and input
Focus order/restoration, keyboard bindings/conflicts, screen-reader semantics, pointer/drag equivalence, text scaling, contrast, reduced motion and compact layout.

## Microcopy
Exact action labels, scope/context labels, progress/outcome wording, validation and recovery guidance.

## Acceptance scenarios
Stable requirement IDs with Given/When/Then, fixture, expected observable result, engineering owner and required native evidence. Test unhappy paths and user corrections as carefully as the successful flow.

## Decisions and implementation handoff
Open question / recommended default / owner / impact / decision evidence. Map every approved requirement to existing issue or bounded gap proposal. Cite approved spec commit in implementation PR. Do not treat broad mockup approval as approval of every detailed control.
