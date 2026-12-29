# VEC — Precise artwork refinement

> **Studio UI · milestone 20.** Use the [Studio contract](../studio.md#drawing-board) for the replacement. This earlier reference retains its original scope and behavioral requirements.

> **Native reference (v0.3):** [native concept v0.2](../../../design/native-v0.2/README.md), boards 07–08. Adoption: M5 #63/#367/#62 per the [adoption plan](../reviews/698-native-adoption-plan.md).

Draft v0.1 · #703 · Approval pending · Implementation status: not assessed.
Engineering: M5 #365 and specific authoring/appearance children; #327/#330/#508; geographic edits separately #446/#447.

## Goal and fixture

Clarify a main trail's appearance and soften one cartographic curve while preserving source geography, manually placed labels and a legend. Use a document fixture with explicit linked geometry/artwork, stable IDs, locked layers and expected appearance values.

## Proposed flow

1. Select trail artwork directly; expose selection kind and linked source identity. Object, feature and node selection remain distinguishable.
2. Inspect stroke/casing and nodes. Multi-selection exposes mixed values; locked or unavailable edits explain their state.
3. Ask to improve clarity without changing the mapped source. Assistant proposes bounded appearance changes and a semantic change list.
4. User protects labels/legend and limits curve refinement to the selected artwork segment. Preserve these explicit constraints and show scope on canvas.
5. Preview the proposed artwork. Direct editing remains possible; relevant manual edits trigger revalidation instead of overwriting the user's work.
6. Apply through shared commands, with consistent inspector/canvas/history state. Undo the committed change using normal document semantics.

## Requirements and recovery

VEC-001: Show whether a control edits geographic data, cartographic representation or free artwork. If a linked representation cannot support the requested operation, explain conversion/loss and require an explicit supported choice.
VEC-002: Locked labels, legend and source geometry remain unchanged. The model cannot expand scope implicitly or bypass engine locks.
VEC-003: Precise widths and dimensions display units; curve handles and snapping targets have identifiable states. Defaults and drag thresholds require native testing, not extrapolation from a raster image.
VEC-004: Unrelated manual edits survive proposal acceptance. A changed affected segment makes a proposal stale; selective revert reviews conflicts with later edits.
VEC-005: Selection changes during preparation do not redirect pending edits to a different object. Canceled gestures and canceled agent runs report distinct effects.

## Input, persistence and review

Prototype keyboard selection/numeric editing and focus transfer between canvas, inspector and assistant. Provide accessible descriptions for selected objects and values; design an alternative to precision pointer dragging. Verify native pointer feel, snapping, grouped gesture Undo, text focus, Escape behavior and save/reopen. Do not invent shortcuts that conflict with current app bindings.

Acceptance: one appearance edit; multi-selection mixed values; locked layer refusal; selected-node edit; stale proposal; label preservation; undo/redo/reopen; source geometry unchanged. Link every requirement to exact M5 child before approval. This package is not a complete typography/layout/print specification.

Open decision: where to expose source-versus-artwork mode. Recommend an always-visible selection context plus explicit conversion command, not a hidden preference. Review with #699 and existing document semantics.
