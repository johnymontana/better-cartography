# Application shell

> **Studio UI · milestone 20.** Use the [Studio contract](studio.md#shell) for the replacement. This earlier reference retains its original scope and behavioral requirements.

> **v0.3 (2026-10-16):** the visual and interaction reference is [native concept v0.2](../../design/native-v0.2/README.md), board 01. Sidebar workspace switcher (Layers · Catalog · Geoprocessing), canvas with ⌘K composer and floating cards, trailing inspector with Style · Data · History (plus an Assistant tab per adoption decision D1), toolbar activity with Stop. The requirements below remain in force; the region table is superseded by DB-14 to DB-17 in the [baseline](baseline.md).

Draft v0.1 · #699 · Approval: pending · Implementation: not assessed by this workstream.

## Proposed structure

| Region | Responsibility | Proposed behavior |
|---|---|---|
| Native title/toolbar | Document identity, tool selection, common view actions | Preserve standard Mac document actions and dirty state; no duplicate app-like browser chrome |
| Left sidebar | Layer hierarchy or catalog | Explicit switch between Layers and Catalog; retain query/selection when switching |
| Canvas | Geographic view and page/artwork view | Visible view mode, selection and coordinate/scale context; data/artwork edits identified |
| Right utility region | Inspector or Assistant | At compact widths use a visible mode switch rather than two permanently narrow panels |
| Job/history access | Active operations and outcomes | Persistent Stop/progress entry while work runs; details expand without blocking canvas |
| Status area | Contextual units, selection and operation feedback | Expose essential state accessibly; do not encode status through color alone |

SHELL-001: Preserve canvas selection when switching utility panels. Restore focus to the invoking control when a transient panel closes; do not steal focus for streamed tokens.

SHELL-002: Assistant is document-scoped. Its header identifies the document and visible selection/context. A selection change during preparation does not silently retarget a pending operation.

SHELL-003: Inspectors reflect selection: no selection, single, multiple compatible, mixed properties, locked and unsupported. Mixed values are explicit, never a fabricated single value. Disabled controls explain why.

SHELL-004: Provide an empty document path for opening local data and discovering available workflows; model setup is not required for manual editing.

## Density hypotheses for prototype review

At 1280×800 logical points, start with a 220–260 pt navigation sidebar, 300–360 pt utility region, and at least roughly 600 pt canvas where feasible. These are exploratory budgets, not final minimum window sizes. At larger sizes test separate assistant/inspector surfaces; never assume both must be open. Resolve constrained layouts by collapsing an optional region before shrinking controls or clipping parameters. Verify scaling and long localized labels.

Do not inherit the marketing mockups’ simultaneous three-panel density or oversized chat bubbles uncritically. Prototype text-heavy workflows, multi-selection and a long layer tree.

## Panel and document behavior to resolve

- Recommended: per-window panel visibility; preserve document view separately from global defaults. Confirm persistence boundaries against existing app behavior before implementation.
- Recommended: assistant and inspector share the compact utility region; an expanded arrangement is opt-in. Test discoverability and focus cost.
- Recommended: dedicated catalog mode in left navigation with larger detail sheet when needed; avoid catalog rows being unreadable at sidebar width.
- Toolbar shortcuts must be inventoried against existing app bindings before assigning keys.

## Native validation scenarios

Open two documents; select a feature; open inspector; open assistant; submit a bounded request; manually return to canvas; Stop; Undo; switch documents. Selection and job ownership remain correct. Test keyboard-only and VoiceOver routes, window narrowing, 200% text scaling where supported, increased contrast and reduced motion. Record actual build, hardware, OS, observed behavior and deviations. A browser prototype only establishes flow, not AppKit focus or pointer fidelity.

## Required next artifacts

Current-state UI inventory, annotated empty/populated/compact/expanded layouts, focus map, component references and shell prototype. No native shell implementation is included in this draft.
