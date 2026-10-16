# Design assets and prototypes

Specifications and review status live in [docs/design](../docs/design/README.md). Store future editable visual sources and prototypes here by package/revision. Do not put production app behavior in a throwaway prototype.

## Current design basis

[native-v0.2](native-v0.2/README.md) is the owner-adopted design basis (2026-10-16): a runnable SwiftUI concept with annotated boards. It supersedes the v0.1 HTML fixtures below as the visual reference. The fixtures remain for history and their specifications keep their requirement IDs.

## Visual reference baseline (website concepts)

Owner-approved concept direction: website PR [#673](https://github.com/johnymontana/better-cartography/pull/673), pinned concept assets at commit `dc1582bafa4d575ea85726b1976025bc917bbaac`:

- [Application hero](https://github.com/johnymontana/better-cartography/blob/dc1582bafa4d575ea85726b1976025bc917bbaac/website/public/images/application-concept-1120.webp)
- [Catalog](https://github.com/johnymontana/better-cartography/blob/dc1582bafa4d575ea85726b1976025bc917bbaac/website/public/images/catalog-1600.webp)
- [Geoprocessing](https://github.com/johnymontana/better-cartography/blob/dc1582bafa4d575ea85726b1976025bc917bbaac/website/public/images/geoprocessing-1600.webp)
- [Vector editing](https://github.com/johnymontana/better-cartography/blob/dc1582bafa4d575ea85726b1976025bc917bbaac/website/public/images/vector-editing-1600.webp)

These are AI-generated concept artwork with invented geography and interface details. They are not actual screenshots, coverage data, analysis results, exact native controls or evidence of shipped capabilities. Preserve their provenance and concept labels. Use pinned references to avoid duplicating marketing binaries; create original editable specifications for app decisions.

## Prototype progression

1. Annotated static layouts linked to requirement IDs and state tables.
2. Browser-based interactive simulation for shell/navigation and conversation/plan flows; fixture data only, no fake production backend or unlabelled successful tool calls.
3. Small SwiftUI/AppKit prototypes for window/panel behavior, focus, keyboard, VoiceOver, selection handles, dragging and undo where browser fidelity is insufficient. **Reached with native-v0.2**, which covers the whole shell and the three workflows.
4. Production implementation on the existing engine and native architecture after approval, with exact build evidence.

Each prototype has a README with package/version, start commands, fixtures, scenario steps, simulated limitations, review findings and next decisions. Record sessions with permissioned files only. Do not introduce a new web framework into the native app or make model runtime choices through a prototype.
