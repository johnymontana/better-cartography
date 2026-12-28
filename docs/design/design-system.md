# Native application design system

> **Studio UI · milestone 20.** Use the [Studio contract](studio.md#shell) for the replacement. This earlier reference retains its original scope and behavioral requirements.

> **v0.3 (2026-10-16):** components are now drawn in [native concept v0.2](../../design/native-v0.2/README.md) (boards 01–10) and are the starting point for `app/Sources/DesignSystem/` (adoption plan step 1). **DS-GLASS:** Liquid Glass only for surfaces floating over document content (composer, cards, badges, zoom); sidebar and inspector use standard materials; appearance never recolors the map. The component inventory below is the checklist each ported component must satisfy.

Draft v0.1 · #699 · Approval pending.

## Visual direction

Retain the website concepts’ restrained ink/teal, light neutral surfaces, clear grouping and generous map canvas. Use native system typography for controls and native semantic surface/text colors for readable light/dark/high-contrast modes. Editorial serif typography belongs in artwork and marketing; do not automatically apply it to dense inspectors.

Brand seeds from `brand/tokens.css`: ink #253D40, teal #287178, paper #F4F0E6, sage #A8B9A2, sand #CBB486. These are inspiration, not a qualified accessible native palette. Distinguish UI chrome from document colors; changing app appearance must not recolor the map or export.

## Token roles to qualify

Surface/window/panel/raised; text/secondary/disabled; accent/selection/focus; border/separator; warning/error/success; map-selection/handles/preview. Define semantic mappings per appearance and test contrast before acceptance. Never use sage/sand alone to signal warning or selection. Prototype spacing on a 4 pt grid while honoring native control metrics.

## Component inventory

| Family | States to specify |
|---|---|
| Toolbar action / tool mode | Default, hover, focused, pressed, selected, disabled with reason |
| Layer row | Selected, hidden, locked, missing source, busy, group, reordered |
| Inspector field | Empty, valid, mixed, invalid, read-only, unit-qualified; commit/cancel behavior |
| Numeric control | Text entry, increment, slider scrub, invalid range, undo grouping |
| Selection and handles | Object/node/feature, active handle, snapping target, locked scope |
| Assistant message | User, grounded result, clarification, proposal, refusal, failure, partial outcome |
| Context/constraint chip | Scope, origin, editable constraint, locked protection, stale context |
| Proposal | Preparing, ready, stale, revised, applied, discarded, failed; changed-object summary |
| Job | Queued, running, stopping, canceled, completed, failed, partial; known/unknown progress |
| Source card | Coverage, date, license, resolution/scale, credentials needed, offline, unavailable |

Every component spec identifies semantics, keyboard/focus, VoiceOver label/value/action, empty/error states and a native implementation owner. Reuse existing native components before adding custom ones. Avoid decorative icon-only actions without labels/tooltips/accessibility names.

## Asset and prototype rules

See [asset policy](../../design/README.md). Native icons should use suitable system symbols or original licensed vectors. Generated marketing imagery cannot establish exact icon geometry, map correctness, text, contrast or control behavior. Component sheets need real editable elements and all meaningful states.
